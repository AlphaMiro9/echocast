//! Das Fenster: Was läuft, die paar Knöpfe dazu, und was fehlt, falls etwas fehlt.
use std::sync::{Arc, Mutex};

use cosmic::app::{Core, CosmicFlags, Settings, Task};
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit};
use cosmic::iced::futures::{Stream, stream};
use cosmic::iced::{Alignment, ContentFit, Length, Size};
use cosmic::widget::image::Handle;
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Application, ApplicationExt, Apply, Element, executor, theme};
use echocast_core::{Command, Now, Phase, Problem, Remote, Service, View};
use tokio::sync::watch;

use crate::avahi::{self, Visibility};
use crate::device::Device;
use crate::network::{self, Network, Shared};
use crate::texts::{self, Texts};
use crate::{APP_ID, mpris, picture};

const PORT: u16 = 8009;
const COVER: f32 = 184.0;
const LOGO: &[u8] = include_bytes!("../../../res/ch.swissecho.EchoCast.svg");

/// Der laufende Dienst. Er gehört nicht dem Fenster, denn er verabschiedet sich erst, wenn es zu ist.
#[derive(Clone, Default)]
pub struct Running(Arc<Mutex<Option<Service>>>);

impl Running {
    pub fn close(&self) {
        if let Some(service) = self.0.lock().ok().and_then(|mut s| s.take()) {
            service.close();
        }
    }
}

impl CosmicFlags for Running {
    type SubCommand = String;
    type Args = Vec<String>;
}

pub fn open(running: Running) -> cosmic::iced::Result {
    let limits = cosmic::iced::Limits::NONE.min_width(320.0).min_height(400.0);
    let settings = Settings::default().size(Size::new(400.0, 620.0)).size_limits(limits);
    cosmic::app::run_single_instance::<Window>(settings, running)
}

#[derive(Clone, Debug)]
pub enum Message {
    View(View),
    Visibility(Visibility),
    Picture(String, Option<Handle>),
    Send(Command),
    /// Der Finger liegt noch auf der Zeitleiste.
    Drag(f64),
    Drop,
    Share,
    Shared(Shared),
}

pub struct Window {
    core: Core,
    texts: &'static Texts,
    name: String,
    remote: Option<Remote>,
    view: View,
    visibility: Visibility,
    drag: Option<f64>,
    picture: Option<(String, Handle)>,
    blocked: bool,
    sharing: bool,
    share_failed: bool,
    logo: icon::Handle,
}

impl Application for Window {
    type Executor = executor::Default;
    type Flags = Running;
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, running: Running) -> (Self, Task<Message>) {
        let mut window = Window {
            core,
            texts: texts::system(),
            name: String::new(),
            remote: None,
            view: View::default(),
            visibility: Visibility::default(),
            drag: None,
            picture: None,
            blocked: false,
            sharing: false,
            share_failed: false,
            logo: icon::from_svg_bytes(LOGO),
        };
        let mut tasks = Vec::new();
        if let Some(id) = window.core.main_window_id() {
            tasks.push(window.set_window_title("EchoCast".into(), id));
        }
        window.set_header_title("EchoCast".into());
        match window.start(&running) {
            Ok(task) => tasks.push(task),
            Err(why) => {
                tracing::error!("{why}");
                window.view.problem = Some(Problem::Sound(why));
            }
        }
        (window, Task::batch(tasks))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::View(view) => {
                let image = view.cast.now.as_ref().map(|n| n.image.clone()).unwrap_or_default();
                let known = self.view.cast.now.as_ref().is_some_and(|n| n.image == image);
                if view.cast.now.as_ref().map(|n| n.id) != self.view.cast.now.as_ref().map(|n| n.id) {
                    self.drag = None;
                }
                self.view = view;
                if !known && !image.is_empty() {
                    return cosmic::task::future(async move {
                        let made = picture::load(image.clone()).await;
                        Message::Picture(image, made)
                    });
                }
            }
            Message::Visibility(visibility) => {
                self.visibility = visibility;
                self.look_at_firewall();
            }
            Message::Picture(url, handle) => self.picture = handle.map(|h| (url, h)),
            Message::Send(command) => {
                // Der Regler folgt dem Finger, nicht erst der Antwort.
                if let Command::Volume(level) = command {
                    (self.view.cast.volume, self.view.cast.muted) = (level, false);
                }
                self.send(command);
            }
            Message::Drag(position) => self.drag = Some(position),
            Message::Drop => {
                if let Some(position) = self.drag.take() {
                    if let Some(now) = &mut self.view.cast.now {
                        now.position = position;
                    }
                    self.send(Command::Seek(position));
                }
            }
            Message::Share => {
                if let Some(network) = self.network().cloned() {
                    (self.sharing, self.share_failed) = (true, false);
                    return cosmic::task::future(async move { Message::Shared(network::share(network).await) });
                }
            }
            Message::Shared(shared) => {
                (self.sharing, self.share_failed) = (false, shared == Shared::Failed);
                self.look_at_firewall();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let space = theme::spacing();
        let body = match &self.view.cast.now {
            Some(now) => self.playing(now),
            None => self.waiting(),
        };
        let body = container(body).padding([space.space_s, space.space_m]).center_x(Length::Fill);
        let content = container(widget::scrollable(body)).center_y(Length::Fill);
        column::with_capacity(2).push_maybe(self.firewall()).push(content).into()
    }
}

impl Window {
    fn start(&mut self, running: &Running) -> Result<Task<Message>, String> {
        let device = Device::load()?;
        // Nur zum Entwickeln: neben einem anderen Empfänger laufen.
        let port = std::env::var("ECHOCAST_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
        let service = Service::start(&device.identity, port)?;
        let (view, remote) = (service.view(), service.remote());
        self.name = device.name.clone();
        self.remote = Some(remote.clone());
        let (wanted, want) = watch::channel(true);
        let (tell, visibility) = watch::channel(Visibility::default());
        let mut port_view = view.clone();
        service.spawn(async move {
            // Wer nicht antworten kann, soll sich auch nicht anbieten.
            loop {
                let free = !matches!(port_view.borrow_and_update().problem, Some(Problem::Port));
                wanted.send_if_modified(|old| std::mem::replace(old, free) != free);
                if port_view.changed().await.is_err() {
                    return;
                }
            }
        });
        service.spawn(avahi::announce(device.name, device.id, port, want, tell));
        service.spawn(mpris::serve(view.clone(), remote));
        if let Ok(mut place) = running.0.lock() {
            *place = Some(service);
        }
        Ok(Task::batch([
            cosmic::task::stream(changes(view)).map(|v| cosmic::Action::App(Message::View(v))),
            cosmic::task::stream(changes(visibility)).map(|v| cosmic::Action::App(Message::Visibility(v))),
        ]))
    }

    fn send(&self, command: Command) {
        if let Some(remote) = &self.remote {
            remote.send(command);
        }
    }

    fn network(&self) -> Option<&Network> {
        match &self.visibility {
            Visibility::Visible(network) | Visibility::NoAvahi(network) => Some(network),
            Visibility::Unknown | Visibility::NoNetwork => None,
        }
    }

    fn look_at_firewall(&mut self) {
        self.blocked = self.network().is_some_and(network::blocked);
    }

    /// Ein verbundenes Handy kommt offensichtlich durch; dann stört der Hinweis nur.
    fn firewall(&self) -> Option<Element<'_, Message>> {
        if !self.blocked || self.view.guests > 0 || self.view.cast.now.is_some() {
            return None;
        }
        let space = theme::spacing();
        let hint = if self.share_failed { self.texts.share_failed } else { self.texts.firewall };
        let share = button::suggested(self.texts.share).on_press_maybe((!self.sharing).then_some(Message::Share));
        let card = column::with_capacity(2).push(text::body(hint)).push(share).spacing(space.space_xs).width(Length::Fill);
        let card = container(card).padding(space.space_s).class(theme::Container::Card).max_width(420.0);
        Some(container(card).padding([space.space_xs, space.space_m, 0, space.space_m]).center_x(Length::Fill).into())
    }

    /// Nichts läuft: sagen, wie es geht, oder was dafür fehlt.
    fn waiting(&self) -> Element<'_, Message> {
        let (t, space) = (self.texts, theme::spacing());
        let (title, help) = match (&self.view.problem, &self.visibility) {
            (Some(Problem::Port), _) => (t.port, t.port_help.to_owned()),
            (Some(Problem::Sound(_)), _) => (t.no_sound, t.no_sound_help.to_owned()),
            // Wer verbunden ist, braucht keine Hilfe beim Finden.
            _ if self.view.guests > 0 => (t.ready, t.connected.to_owned()),
            (None, Visibility::NoNetwork) => (t.no_network, t.no_network_help.to_owned()),
            (None, Visibility::NoAvahi(_)) => (t.no_avahi, t.no_avahi_help.to_owned()),
            (None, _) => (t.ready, t.choose.replace("{}", &self.name)),
        };
        let failed = self.view.cast.failed.as_ref().map(|title| text::body(t.failed.replace("{}", title)).center());
        column::with_capacity(4)
            .push(icon(self.logo.clone()).size(128))
            .push(text::title3(title).center())
            .push(text::body(help).center())
            .push_maybe(failed)
            .spacing(space.space_s)
            .max_width(340.0)
            .align_x(Alignment::Center)
            .into()
    }

    fn playing<'a>(&'a self, now: &'a Now) -> Element<'a, Message> {
        let space = theme::spacing();
        let two = Ellipsize::End(EllipsizeHeightLimit::Lines(2));
        let mut names = column::with_capacity(3).spacing(space.space_xxxs).align_x(Alignment::Center).width(Length::Fill);
        names = names.push(text::title4(&now.title).center().ellipsize(two));
        if !now.subtitle.is_empty() {
            names = names.push(text::body(&now.subtitle).center().ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1))));
        }
        names = names.push(text::caption(self.state(now)).center());
        column::with_capacity(5)
            .push(self.cover(now))
            .push(names)
            .push_maybe((!now.live).then(|| self.timeline(now)))
            .push(self.buttons(now))
            .push(self.volume())
            .spacing(space.space_s)
            .max_width(340.0)
            .align_x(Alignment::Center)
            .into()
    }

    fn state(&self, now: &Now) -> &'static str {
        match now.phase {
            Phase::Paused => self.texts.paused,
            _ if now.retrying => self.texts.retrying,
            Phase::Loading => self.texts.loading,
            Phase::Playing if now.live => self.texts.live,
            // Die laufende Zeitleiste sagt schon alles; die Zeile bleibt, damit nichts springt.
            Phase::Playing => " ",
        }
    }

    fn cover(&self, now: &Now) -> Element<'_, Message> {
        let picture = self.picture.as_ref().filter(|(url, _)| *url == now.image);
        match picture {
            Some((_, handle)) => {
                let radius = theme::active().cosmic().corner_radii.radius_m;
                widget::image(handle.clone()).content_fit(ContentFit::Contain).border_radius(radius).width(COVER).height(COVER).into()
            }
            None => icon(self.logo.clone()).size(COVER as u16 - 32).apply(container).center(COVER).into(),
        }
    }

    fn timeline(&self, now: &Now) -> Element<'_, Message> {
        let length = now.duration.unwrap_or(0.0);
        let at = self.drag.unwrap_or(now.position).min(length);
        let slider = widget::slider(0.0..=length.max(1.0), at, Message::Drag).on_release(Message::Drop).step(1.0).name(self.texts.position);
        let times = row::with_capacity(3)
            .push(text::caption(clock(at)))
            .push(widget::space::horizontal())
            .push(text::caption(now.duration.map(clock).unwrap_or_default()))
            .padding([0, theme::spacing().space_xxs]);
        column::with_capacity(2).push(slider).push(times).spacing(theme::spacing().space_xxs).into()
    }

    fn buttons(&self, now: &Now) -> Element<'_, Message> {
        let (name, label, command) = match now.phase {
            Phase::Paused => ("media-playback-start-symbolic", self.texts.play, Command::Play),
            _ => ("media-playback-pause-symbolic", self.texts.pause, Command::Pause),
        };
        let main = button::icon(icon::from_name(name)).large().class(theme::Button::Suggested).name(label).on_press(Message::Send(command));
        let stop = button::icon(icon::from_name("media-playback-stop-symbolic"))
            .medium()
            .name(self.texts.stop)
            .on_press(Message::Send(Command::Stop));
        // Gleich breite Seiten: So steht der grosse Knopf genau in der Mitte.
        let side = |inside: Element<'static, Message>, to| container(inside).width(Length::Fill).align_x(to);
        row::with_capacity(3)
            .push(side(widget::space::horizontal().width(0).into(), Alignment::End))
            .push(main)
            .push(side(stop.into(), Alignment::Start))
            .spacing(theme::spacing().space_s)
            .align_y(Alignment::Center)
            .into()
    }

    fn volume(&self) -> Element<'_, Message> {
        let cast = &self.view.cast;
        let (name, label) = match cast.volume {
            _ if cast.muted => ("audio-volume-muted-symbolic", self.texts.unmute),
            v if v < 0.34 => ("audio-volume-low-symbolic", self.texts.mute),
            v if v < 0.67 => ("audio-volume-medium-symbolic", self.texts.mute),
            _ => ("audio-volume-high-symbolic", self.texts.mute),
        };
        let mute = button::icon(icon::from_name(name)).name(label).on_press(Message::Send(Command::Mute(!cast.muted)));
        let level = if cast.muted { 0.0 } else { cast.volume };
        let slider = widget::slider(0.0..=1.0, level, |level| Message::Send(Command::Volume(level))).step(0.01).name(self.texts.volume);
        row::with_capacity(2).push(mute).push(slider).spacing(theme::spacing().space_xxs).align_y(Alignment::Center).into()
    }
}

fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// Der jetzige Stand und danach jeder neue.
fn changes<T: Clone + Send + Sync + 'static>(source: watch::Receiver<T>) -> impl Stream<Item = T> + Send + 'static {
    stream::unfold((source, true), |(mut source, first)| async move {
        if !first {
            source.changed().await.ok()?;
        }
        let value = source.borrow_and_update().clone();
        Some((value, (source, false)))
    })
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn writes_times_as_people_read_them() {
        assert_eq!([clock(0.0), clock(65.9), clock(3725.0), clock(-1.0)], ["0:00", "1:05", "1:02:05", "0:00"]);
    }
}
