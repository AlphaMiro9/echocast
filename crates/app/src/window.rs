//! Das Fenster: Was läuft, die paar Knöpfe dazu, und was fehlt, falls etwas fehlt.
use std::sync::{Arc, Mutex};

use cosmic::app::{Core, CosmicFlags, Settings, Task};
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit};
use cosmic::iced::futures::{Stream, stream};
use cosmic::iced::{Alignment, ContentFit, Length, Size};
use cosmic::widget::image::Handle;
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Application, ApplicationExt, Apply, Element, executor, theme};
use echocast_core::{Command, Now, Phase, Problem, Remote, Service, Station, View};
use tokio::sync::{mpsc, watch};

use crate::avahi::{self, Visibility};
use crate::bluetooth::{self, Ask, Bluetooth, Pairing, Track};
use crate::device::{self, Device};
use crate::network::{self, Firewall, Network, Shared};
use crate::texts::{self, Texts};
use crate::{APP_ID, mpris, picture};

const PORT: u16 = 8009;
const COVER: f32 = 184.0;
/// Zur Wahl für den Schlaftimer, in Minuten.
const SLEEP: [u32; 3] = [15, 30, 60];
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
    Copy(String),
    Bluetooth(Bluetooth),
    Ask(Ask),
    /// Die Auswahl für den Schlaftimer auf- oder zuklappen.
    Moon,
    Sleep(Option<u32>),
    Rename,
    Typing(String),
    Named,
    Forget(String),
}

pub struct Window {
    core: Core,
    texts: &'static Texts,
    name: String,
    /// Der neue Name, solange er noch getippt wird.
    typing: Option<String>,
    field: widget::Id,
    /// Sagt dem Eintrag im WLAN, wie wir heissen.
    called: watch::Sender<String>,
    remote: Option<Remote>,
    asks: Option<mpsc::UnboundedSender<Ask>>,
    bluetooth: Bluetooth,
    stations: Vec<Station>,
    choosing: bool,
    view: View,
    visibility: Visibility,
    drag: Option<f64>,
    picture: Option<(String, Handle)>,
    firewall: Firewall,
    copied: bool,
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
            typing: None,
            field: widget::Id::unique(),
            called: watch::channel(String::new()).0,
            remote: None,
            asks: None,
            bluetooth: Bluetooth::default(),
            stations: device::stations(),
            choosing: false,
            view: View::default(),
            visibility: Visibility::default(),
            drag: None,
            picture: None,
            firewall: Firewall::Open,
            copied: false,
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
                if self.view.guests > 0 && matches!(self.firewall, Firewall::Command(_)) {
                    if let Some(network) = self.network() {
                        device::keep_reached(&network.to_string());
                    }
                    self.firewall = Firewall::Open;
                }
                self.remember();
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
            Message::Copy(command) => {
                self.copied = true;
                return cosmic::iced::clipboard::write(command);
            }
            Message::Bluetooth(state) => self.bluetooth = state,
            Message::Ask(ask) => {
                if let Some(asks) = &self.asks {
                    let _ = asks.send(ask);
                }
            }
            Message::Moon => self.choosing = !self.choosing,
            Message::Sleep(minutes) => {
                self.choosing = false;
                self.send(Command::Sleep(minutes));
            }
            Message::Rename => {
                self.typing = Some(self.name.clone());
                return Task::batch([widget::text_input::focus(self.field.clone()), widget::text_input::select_all(self.field.clone())]);
            }
            Message::Typing(text) => self.typing = Some(text),
            Message::Named => {
                if let Some(wish) = self.typing.take() {
                    self.name = device::rename(&wish);
                    self.called.send_replace(self.name.clone());
                }
            }
            Message::Forget(url) => {
                self.stations.retain(|s| s.url != url);
                device::keep_stations(&self.stations);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let space = theme::spacing();
        // Spielt das Handy über Bluetooth, zählt das mehr als eine angehaltene Sendung.
        let track = self.bluetooth.track.as_ref();
        let body = match (&self.view.cast.now, track) {
            _ if self.bluetooth.pairing != Pairing::Off => self.pairing(),
            (Some(now), Some(track)) if !track.playing => self.playing(now),
            (_, Some(track)) => self.phone(track),
            (Some(now), None) => self.playing(now),
            (None, None) => self.waiting(),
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
        self.called.send_replace(device.name);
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
        service.spawn(avahi::announce(self.called.subscribe(), device.id, port, want, tell));
        service.spawn(mpris::serve(view.clone(), remote.clone()));
        let (asks, asked) = mpsc::unbounded_channel();
        let (tell, bluetooth) = watch::channel(Bluetooth::default());
        self.asks = Some(asks);
        service.spawn(bluetooth::serve(view.clone(), remote, asked, tell));
        if let Ok(mut place) = running.0.lock() {
            *place = Some(service);
        }
        Ok(Task::batch([
            cosmic::task::stream(changes(view)).map(|v| cosmic::Action::App(Message::View(v))),
            cosmic::task::stream(changes(visibility)).map(|v| cosmic::Action::App(Message::Visibility(v))),
            cosmic::task::stream(changes(bluetooth)).map(|b| cosmic::Action::App(Message::Bluetooth(b))),
        ]))
    }

    fn send(&self, command: Command) {
        if let Some(remote) = &self.remote {
            remote.send(command);
        }
    }

    /// Merkt sich einen Sender, sobald er wirklich zu hören ist.
    fn remember(&mut self) {
        let Some(now) = self.view.cast.now.as_ref().filter(|n| n.live && n.phase == Phase::Playing) else { return };
        if self.stations.first().is_some_and(|s| s.url == now.url && s.title == now.title) {
            return;
        }
        let station = Station {
            url: now.url.clone(),
            content_type: now.content_type.clone(),
            title: now.title.clone(),
            subtitle: now.subtitle.clone(),
            image: now.image.clone(),
        };
        if device::remember(&mut self.stations, station) {
            device::keep_stations(&self.stations);
        }
    }

    fn network(&self) -> Option<&Network> {
        match &self.visibility {
            Visibility::Visible(network) | Visibility::NoAvahi(network) => Some(network),
            Visibility::Unknown | Visibility::NoNetwork => None,
        }
    }

    fn look_at_firewall(&mut self) {
        let firewall = self.network().map(|network| network::firewall(network, PORT)).unwrap_or_default();
        self.copied &= firewall == self.firewall;
        self.firewall = firewall;
    }

    /// Ein verbundenes Handy kommt offensichtlich durch; dann stört der Hinweis nur.
    fn firewall(&self) -> Option<Element<'_, Message>> {
        if self.view.guests > 0 || self.view.cast.now.is_some() {
            return None;
        }
        let (t, space) = (self.texts, theme::spacing());
        let card = column::with_capacity(3).spacing(space.space_xs).width(Length::Fill);
        let card = match &self.firewall {
            Firewall::Open => return None,
            Firewall::Button => {
                let hint = if self.share_failed { t.share_failed } else { t.firewall };
                let share = button::suggested(t.share).on_press_maybe((!self.sharing).then_some(Message::Share));
                card.push(text::body(hint)).push(share)
            }
            Firewall::Command(command) => {
                let label = if self.copied { t.copied } else { t.copy };
                let copy = button::suggested(label).on_press(Message::Copy(command.clone()));
                card.push(text::body(t.firewall_command)).push(text::monotext(command.as_str())).push(copy)
            }
        };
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
            (None, _) => match &self.bluetooth.phone {
                Some(phone) => (t.ready, t.paired.replace("{}", phone)),
                None => (t.ready, t.choose.replace("{}", &self.name)),
            },
        };
        let failed = self.view.cast.failed.as_ref().map(|title| text::body(t.failed.replace("{}", title)).center());
        // Solange etwas fehlt, lenkt der Name nur ab.
        let ready = title == t.ready;
        let sound = !matches!(self.view.problem, Some(Problem::Sound(_)));
        let recent = (sound && !self.stations.is_empty()).then(|| self.recent());
        // Mit der Liste darunter oder dem Befehl darüber wird es sonst eng.
        let logo = if recent.is_some() || matches!(self.firewall, Firewall::Command(_)) { 80 } else { 128 };
        let pair = self.bluetooth.present && self.bluetooth.phone.is_none();
        let pair = pair.then(|| {
            button::standard(t.pair).leading_icon(icon::from_name("bluetooth-symbolic").handle()).on_press(Message::Ask(Ask::Pair))
        });
        column::with_capacity(7)
            .push(icon(self.logo.clone()).size(logo))
            .push(text::title3(title).center())
            .push(text::body(help).center())
            .push_maybe(failed)
            .push_maybe(ready.then(|| self.naming()))
            .push_maybe(pair)
            .push_maybe(recent)
            .spacing(space.space_s)
            .max_width(340.0)
            .align_x(Alignment::Center)
            .into()
    }

    fn naming(&self) -> Element<'_, Message> {
        let Some(typing) = &self.typing else {
            return button::text(self.texts.rename)
                .leading_icon(icon::from_name("edit-symbolic").handle())
                .on_press(Message::Rename)
                .into();
        };
        let field = widget::text_input(self.texts.name, typing)
            .id(self.field.clone())
            .on_input(Message::Typing)
            .on_submit(|_| Message::Named)
            .width(Length::Fill);
        let done = button::suggested(self.texts.done).on_press(Message::Named);
        row::with_capacity(2).push(field).push(done).spacing(theme::spacing().space_xs).align_y(Alignment::Center).into()
    }

    /// Die letzten Sender, zum Starten ohne Handy.
    fn recent(&self) -> Element<'_, Message> {
        let space = theme::spacing();
        let one = Ellipsize::End(EllipsizeHeightLimit::Lines(1));
        let mut list = column::with_capacity(self.stations.len() + 1).spacing(space.space_xxxs).width(Length::Fill);
        // Bündig mit den Zeilen darunter.
        list = list.push(container(text::heading(self.texts.recent)).padding([0, space.space_xs]));
        for station in &self.stations {
            let title = row::with_capacity(2)
                .push(icon::from_name("media-playback-start-symbolic").size(16))
                .push(text::body(&station.title).ellipsize(one).width(Length::Fill))
                .spacing(space.space_xs)
                .align_y(Alignment::Center);
            let start = button::custom(title)
                .class(theme::Button::Text)
                .padding([space.space_xxs, space.space_xs])
                .width(Length::Fill)
                .name(&station.title)
                .on_press(Message::Send(Command::Start(station.clone())));
            let forget = button::icon(icon::from_name("window-close-symbolic"))
                .extra_small()
                .name(self.texts.forget)
                .on_press(Message::Forget(station.url.clone()));
            list = list.push(row::with_capacity(2).push(start).push(forget).align_y(Alignment::Center));
        }
        list.into()
    }

    fn pairing(&self) -> Element<'_, Message> {
        let (t, space) = (self.texts, theme::spacing());
        let ask = |label: &'static str, ask| button::text(label).on_press(Message::Ask(ask));
        let mut code = None;
        let (help, buttons) = match &self.bluetooth.pairing {
            Pairing::Question { phone, code: number } => {
                code = number.as_ref().map(|n| text::title1(n).center());
                let help = if number.is_some() { t.pair_code } else { t.pair_plain };
                let yes = button::suggested(t.yes).on_press(Message::Ask(Ask::Answer(true)));
                (help.replace("{}", phone), row::with_capacity(2).push(ask(t.no, Ask::Answer(false))).push(yes))
            }
            Pairing::Open(name) => (t.pair_help.replace("{}", name), row::with_capacity(1).push(ask(t.cancel, Ask::Cancel))),
            Pairing::Starting => (t.pair_start.to_owned(), row::with_capacity(0)),
            Pairing::Off | Pairing::Failed => (t.pair_failed.to_owned(), row::with_capacity(1).push(ask(t.done, Ask::Cancel))),
        };
        column::with_capacity(5)
            .push(icon::from_name("bluetooth-symbolic").size(64).icon())
            .push(text::title3(t.pair_title).center())
            .push(text::body(help).center())
            .push_maybe(code)
            .push(buttons.spacing(space.space_s))
            .spacing(space.space_m)
            .max_width(340.0)
            .align_x(Alignment::Center)
            .into()
    }

    /// Das Handy spielt über Bluetooth. Die Lautstärke stellt man dort ein.
    fn phone<'a>(&'a self, track: &'a Track) -> Element<'a, Message> {
        let space = theme::spacing();
        let phone = self.bluetooth.phone.as_deref().unwrap_or_default();
        let title = if track.title.is_empty() { phone } else { &track.title };
        let logo = icon(self.logo.clone()).size(COVER as u16 - 32).apply(container).center(COVER);
        let mut body = column::with_capacity(5).push(logo);
        body = body.push(names(title, &track.artist, self.texts.bluetooth.replace("{}", phone)));
        if track.remote {
            let step = |ask| Some(Message::Ask(ask));
            let main = if track.playing { Ask::Pause } else { Ask::Play };
            body =
                body.push(self.buttons(!track.playing, Message::Ask(main), step(Ask::Previous), step(Ask::Next), Message::Ask(Ask::Stop)));
            body = body.push_maybe(self.sleep());
        }
        body.spacing(space.space_s).max_width(340.0).align_x(Alignment::Center).into()
    }

    /// Die Auswahl für den Schlaftimer, oder wie lange er noch läuft.
    fn sleep(&self) -> Option<Element<'_, Message>> {
        let (t, sleep) = (self.texts, self.view.cast.sleep);
        if !self.choosing {
            return sleep.map(|left| text::caption(t.sleeping.replace("{}", &left.to_string())).into());
        }
        let mut choice = row::with_capacity(4).spacing(theme::spacing().space_xxs);
        for minutes in SLEEP {
            choice = choice.push(button::standard(t.minutes.replace("{}", &minutes.to_string())).on_press(Message::Sleep(Some(minutes))));
        }
        let off = sleep.map(|_| button::text(t.sleep_off).on_press(Message::Sleep(None)));
        Some(choice.push_maybe(off).into())
    }

    fn playing<'a>(&'a self, now: &'a Now) -> Element<'a, Message> {
        let space = theme::spacing();
        let paused = now.phase == Phase::Paused;
        let (main, step) = (if paused { Command::Play } else { Command::Pause }, Message::Send);
        let (previous, next) = (now.previous.then(|| step(Command::Previous)), now.next.then(|| step(Command::Next)));
        column::with_capacity(6)
            .push(self.cover(now))
            .push(names(&now.title, &now.subtitle, self.state(now).into()))
            .push_maybe((!now.live).then(|| self.timeline(now)))
            .push(self.buttons(paused, step(main), previous, next, step(Command::Stop)))
            .push_maybe(self.sleep())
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

    fn buttons(
        &self,
        paused: bool,
        main: Message,
        previous: Option<Message>,
        next: Option<Message>,
        stop: Message,
    ) -> Element<'_, Message> {
        let t = self.texts;
        let (name, label) = if paused { ("media-playback-start-symbolic", t.play) } else { ("media-playback-pause-symbolic", t.pause) };
        let main = button::icon(icon::from_name(name)).large().class(theme::Button::Suggested).name(label).on_press(main);
        let small = |name: &'static str, label, message| button::icon(icon::from_name(name)).medium().name(label).on_press(message);
        let previous = previous.map(|m| small("media-skip-backward-symbolic", t.previous, m));
        let next = next.map(|m| small("media-skip-forward-symbolic", t.next, m));
        let moon = small("weather-clear-night-symbolic", t.sleep, Message::Moon).selected(self.view.cast.sleep.is_some());
        let stop = small("media-playback-stop-symbolic", t.stop, stop);
        let gap = theme::spacing().space_s;
        // Gleich breite Seiten: So steht der grosse Knopf genau in der Mitte.
        let left = row::with_capacity(2).push(moon).push_maybe(previous).spacing(gap);
        let right = row::with_capacity(2).push_maybe(next).push(stop).spacing(gap);
        row::with_capacity(3)
            .push(container(left).width(Length::Fill).align_x(Alignment::End))
            .push(main)
            .push(container(right).width(Length::Fill).align_x(Alignment::Start))
            .spacing(gap)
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

/// Titel, wer spricht oder singt, und in welchem Zustand das ist.
fn names<'a>(title: &'a str, subtitle: &'a str, state: String) -> Element<'a, Message> {
    let lines = |n| Ellipsize::End(EllipsizeHeightLimit::Lines(n));
    let subtitle = (!subtitle.is_empty()).then(|| text::body(subtitle).center().ellipsize(lines(1)));
    column::with_capacity(3)
        .push(text::title4(title).center().ellipsize(lines(2)))
        .push_maybe(subtitle)
        .push(text::caption(state).center())
        .spacing(theme::spacing().space_xxxs)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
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
