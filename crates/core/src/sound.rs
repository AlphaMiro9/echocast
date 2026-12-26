//! Der Ton: GStreamer spielt eine Adresse ab, ein eigener Faden passt darauf auf. Reisst die Verbindung ab, holt er sie
//! selbst zurück; ein Live-Sender geht dann beim Jetzt weiter, eine Folge an derselben Stelle.
use std::time::{Duration, Instant};

use futures::StreamExt;
use gst::prelude::*;
use gstreamer as gst;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::cast::{Action, Phase, Report, SoundState};

/// Pausen vor dem nächsten Versuch in Sekunden; danach bleibt es bei der letzten.
const PAUSES: [f32; 6] = [0.5, 1.0, 2.0, 4.0, 8.0, 15.0];
/// Kam noch nie ein Ton, liegt es kaum am Funkloch: Dann erfährt es das Handy bald.
const FIRST_TRIES: usize = 3;
/// So lange suchen wir eine abgerissene Sendung, etwa während der Router neu startet.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// Kommt so lange gar nichts, ist die Verbindung tot, auch wenn es niemand gesagt hat.
const SILENCE: Duration = Duration::from_secs(20);
/// Vorrat gegen Aussetzer im WLAN.
const RESERVE: gst::ClockTime = gst::ClockTime::from_seconds(10);
/// Antippen heisst Ton: So viel Prozent davon genügen für den Anfang, der Rest füllt sich beim Hören.
const START: i32 = 15;
/// War der Vorrat einmal leer, lieber etwas länger sammeln als gleich wieder stocken.
const REFILL: i32 = 40;
const TICK: Duration = Duration::from_millis(500);

pub enum News {
    Report(Report),
    /// Der Regler im System wurde bewegt.
    Mixer(f64, bool),
}

/// Startet den Ton in einem eigenen Faden: Öffnen und Schliessen eines Senders kann stocken, das Gespräch darf es nicht.
pub fn start(news: UnboundedSender<News>) -> Result<UnboundedSender<(u64, Action)>, String> {
    gst::init().map_err(|e| e.to_string())?;
    if let Some(missing) =
        ["playbin3", "souphttpsrc", "scaletempo", "volume"].into_iter().find(|name| gst::ElementFactory::find(name).is_none())
    {
        return Err(format!("GStreamer: {missing}"));
    }
    let (tell, commands) = unbounded_channel();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("ton".into())
        .spawn(move || {
            runtime
                .block_on(Engine { news, epoch: 0, volume: 1.0, muted: false, turned: Instant::now(), fade: None, job: None }.run(commands))
        })
        .map_err(|e| e.to_string())?;
    Ok(tell)
}

struct Engine {
    news: UnboundedSender<News>,
    epoch: u64,
    volume: f64,
    muted: bool,
    /// Wann wir die Lautstärke zuletzt selbst gesetzt haben.
    turned: Instant,
    /// Der Schlaftimer blendet aus: seit wann und wie lange.
    fade: Option<(Instant, f64)>,
    job: Option<Job>,
}

/// Was spielen soll, auch wenn die Leitung gerade weg ist.
struct Job {
    url: String,
    live: bool,
    rate: f64,
    play: bool,
    position: f64,
    duration: Option<f64>,
    pipe: Option<Pipe>,
    /// Es kam schon einmal Ton.
    heard: bool,
    tries: usize,
    retry_at: Option<Instant>,
    /// Seit wann es nicht spielt, obwohl es sollte.
    broken: Option<Instant>,
    /// Stelle des letzten verfrühten Endes: Kommt es dort nochmals, ist es das wirkliche.
    cut: Option<f64>,
    /// Der Server kann nur von vorn liefern.
    fixed: bool,
}

struct Pipe {
    playbin: gst::Element,
    /// Zum Ausblenden, getrennt von der Lautstärke: Deren Regler soll dabei stehen bleiben.
    dimmer: Option<gst::Element>,
    messages: gst::bus::BusStream,
    /// Der erste Ton liegt bereit, und kein Sprung ist unterwegs.
    ready: bool,
    /// Muss nach dem laufenden Schritt noch angesprungen werden.
    jump: bool,
    /// Füllstand, ab dem es losgehen darf; None, solange der Vorrat reicht.
    filling: Option<i32>,
    /// Hat sich der Vorrat schon einmal gemeldet?
    counts: bool,
    /// Letzter Fortschritt.
    alive: Instant,
    playing_since: Option<Instant>,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

enum Trouble {
    /// Lohnt keinen zweiten Versuch, wenn noch nie etwas zu hören war.
    Hopeless(String),
    Dropout(String),
}

impl Engine {
    async fn run(mut self, mut commands: UnboundedReceiver<(u64, Action)>) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let message = async {
                match self.job.as_mut().and_then(|j| j.pipe.as_mut()) {
                    Some(pipe) => pipe.messages.next().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                command = commands.recv() => match command {
                    Some((epoch, action)) => {
                        self.epoch = epoch;
                        self.act(action);
                    }
                    None => return,
                },
                Some(message) = message => self.hear(&message),
                _ = tick.tick() => self.tick(),
            }
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Load { url, live, position, rate, play } => {
                self.job = None;
                let job = Job {
                    url,
                    live,
                    rate,
                    play,
                    position,
                    duration: None,
                    pipe: None,
                    heard: false,
                    tries: 0,
                    retry_at: None,
                    broken: None,
                    cut: None,
                    fixed: false,
                };
                self.job = Some(job);
                self.open();
            }
            Action::Stop => self.job = None,
            Action::Play => {
                if let Some(job) = &mut self.job {
                    job.play = true;
                    if job.pipe.is_none() && job.retry_at.is_none() {
                        self.open();
                    }
                }
            }
            Action::Pause => {
                if let Some(job) = &mut self.job {
                    job.play = false;
                    if job.live {
                        // Radio lässt sich nicht anhalten: Danach geht es beim Jetzt weiter, und bis dahin fliesst nichts.
                        job.pipe = None;
                        job.retry_at = None;
                        job.broken = None;
                        job.tries = 0;
                    }
                }
            }
            Action::Seek(position) => self.jump(|job| job.position = position),
            Action::Rate(rate) => self.jump(|job| job.rate = rate),
            Action::Fade(seconds) => {
                self.fade = seconds.map(|s| (Instant::now(), s));
                self.dim();
            }
            Action::Volume(level, muted) => {
                (self.volume, self.muted) = (level, muted);
                self.turned = Instant::now();
                if let Some(pipe) = self.job.as_ref().and_then(|j| j.pipe.as_ref()) {
                    turn(&pipe.playbin, level, muted);
                }
            }
        }
        self.settle();
    }

    fn open(&mut self) {
        let Some(job) = &mut self.job else { return };
        job.retry_at = None;
        match open(job, self.volume, self.muted) {
            Ok(pipe) => job.pipe = Some(pipe),
            Err(why) => self.trouble(Trouble::Hopeless(why)),
        }
        self.turned = Instant::now();
        self.dim();
    }

    fn dim(&self) {
        let left = self.fade.map_or(1.0, |(since, length)| (1.0 - since.elapsed().as_secs_f64() / length).clamp(0.0, 1.0));
        if let Some(dimmer) = self.job.as_ref().and_then(|j| j.pipe.as_ref()).and_then(|p| p.dimmer.as_ref()) {
            dimmer.set_property("volume", left.powi(3));
        }
    }

    /// Springen und Tempo sind für GStreamer dasselbe: an einer Stelle neu ansetzen.
    fn jump(&mut self, change: impl FnOnce(&mut Job)) {
        let Some(job) = self.job.as_mut().filter(|j| !j.live && !j.fixed) else { return };
        // Beim Tempo zählt, wo wir gerade sind, nicht der letzte Takt.
        job.look();
        change(job);
        job.cut = None;
        if let Some(pipe) = &mut job.pipe {
            pipe.jump = true;
        }
    }

    fn hear(&mut self, message: &gst::Message) {
        let Some(job) = &mut self.job else { return };
        let Some(pipe) = &mut job.pipe else { return };
        use gst::MessageView;
        tracing::trace!("{:?}", message);
        match message.view() {
            MessageView::AsyncDone(_) => {
                pipe.ready = true;
                pipe.alive = Instant::now();
            }
            MessageView::Buffering(b) => {
                pipe.counts = true;
                pipe.filling = match (b.percent(), pipe.filling) {
                    (0, None) => Some(REFILL),
                    (now, Some(need)) if now < need => Some(need),
                    _ => None,
                };
                pipe.alive = Instant::now();
            }
            MessageView::ClockLost(_) => {
                // Der Tonausgang hat gewechselt, etwa auf Kopfhörer: kurz anhalten genügt, [settle] startet wieder.
                let _ = pipe.playbin.set_state(gst::State::Paused);
            }
            MessageView::Eos(_) => {
                job.look();
                let early = job.duration.is_some_and(|d| job.position < d - 10.0) && job.cut.is_none_or(|c| job.position > c + 1.0);
                if job.live || early {
                    job.cut = Some(job.position);
                    self.trouble(Trouble::Dropout("zu Ende".into()));
                } else {
                    return self.over(SoundState::Ended);
                }
            }
            MessageView::Error(e) => {
                let trouble = judge(&e.error(), e.details());
                tracing::debug!("{:?}", e.debug());
                if e.error().matches(gst::ResourceError::Seek) && !job.fixed {
                    // Besser von vorn als gar nicht.
                    (job.fixed, job.position, job.rate, job.pipe) = (true, 0.0, 1.0, None);
                    self.open();
                    return self.settle();
                }
                self.trouble(trouble);
            }
            _ => return,
        }
        self.settle();
    }

    fn trouble(&mut self, trouble: Trouble) {
        let Some(job) = &mut self.job else { return };
        job.look();
        job.pipe = None;
        let (hopeless, why) = match trouble {
            Trouble::Hopeless(why) => (true, why),
            Trouble::Dropout(why) => (false, why),
        };
        let since = *job.broken.get_or_insert_with(Instant::now);
        let give_up = if job.heard { since.elapsed() > PATIENCE } else { hopeless || job.tries >= FIRST_TRIES };
        if give_up {
            tracing::warn!("Aufgegeben: {why}");
            return self.over(SoundState::Failed);
        }
        let pause = PAUSES[job.tries.min(PAUSES.len() - 1)];
        tracing::info!("Unterbruch ({why}), neuer Versuch in {pause} s");
        job.tries += 1;
        job.retry_at = Some(Instant::now() + Duration::from_secs_f32(pause));
    }

    fn over(&mut self, state: SoundState) {
        if let Some(job) = self.job.take() {
            self.tell(Report { epoch: self.epoch, state, position: job.position, duration: job.duration, retrying: false });
        }
    }

    fn tick(&mut self) {
        if self.fade.is_some() {
            self.dim();
        }
        let Some(job) = &mut self.job else { return };
        if job.retry_at.is_some_and(|at| at <= Instant::now()) {
            self.open();
        } else if let Some(pipe) = &mut job.pipe {
            if pipe.ready && !pipe.counts && pipe.alive.elapsed() > 2 * TICK {
                // Diese Quelle führt keinen Vorrat; darauf warten hiesse ewig warten.
                pipe.filling = None;
            }
            if job.play && pipe.playing_since.is_none() && pipe.alive.elapsed() > SILENCE {
                self.trouble(Trouble::Dropout("es kommt nichts".into()));
            } else {
                let level = pipe.playbin.property::<f64>("volume").cbrt();
                let muted = pipe.playbin.property::<bool>("mute");
                // Kurz nach dem eigenen Dreh steht dort noch der alte Wert.
                if self.turned.elapsed() > 2 * TICK && ((level - self.volume).abs() > 0.01 || muted != self.muted) {
                    (self.volume, self.muted) = (level, muted);
                    let _ = self.news.send(News::Mixer(level, muted));
                }
            }
        }
        self.settle();
    }

    /// Bringt GStreamer dorthin, wo es sein soll, und meldet den Stand.
    fn settle(&mut self) {
        let Some(job) = &mut self.job else { return };
        let mut phase = if job.play { Phase::Loading } else { Phase::Paused };
        if let Some(pipe) = &mut job.pipe {
            if pipe.ready && std::mem::take(&mut pipe.jump) {
                let at = gst::ClockTime::from_nseconds((job.position * 1e9) as u64);
                let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT;
                let done = pipe.playbin.seek(job.rate, flags, gst::SeekType::Set, at, gst::SeekType::None, gst::ClockTime::NONE);
                // Manche Server können nicht springen; dann spielt es eben von vorn.
                pipe.ready = done.is_err();
                pipe.alive = Instant::now();
            }
            let go = job.play && pipe.ready && pipe.filling.is_none();
            let (result, now, next) = pipe.playbin.state(gst::ClockTime::ZERO);
            let goal = if next == gst::State::VoidPending { now } else { next };
            let want = if go { gst::State::Playing } else { gst::State::Paused };
            // Vor dem ersten Ton ist es schon auf dem Weg zur Pause.
            if pipe.ready && goal != want {
                let _ = pipe.playbin.set_state(want);
            }
            if go && now == gst::State::Playing && result == Ok(gst::StateChangeSuccess::Success) {
                phase = Phase::Playing;
                job.heard = true;
                job.broken = None;
                // Erst wenn es eine Weile hält, gilt der Unterbruch als überstanden.
                if pipe.playing_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(10) {
                    job.tries = 0;
                }
            } else if pipe.playing_since.take().is_some() {
                pipe.alive = Instant::now();
            }
        }
        job.look();
        let report = Report {
            epoch: self.epoch,
            state: SoundState::Active(phase),
            position: job.position,
            duration: job.duration,
            retrying: job.broken.is_some(),
        };
        self.tell(report);
    }

    fn tell(&self, report: Report) {
        let _ = self.news.send(News::Report(report));
    }
}

impl Job {
    /// Liest Stelle und Länge ab, sofern gerade kein Sprung unterwegs ist.
    fn look(&mut self) {
        let Some(pipe) = self.pipe.as_ref().filter(|p| p.ready && !p.jump) else { return };
        if self.live {
            return;
        }
        if let Some(at) = pipe.playbin.query_position::<gst::ClockTime>() {
            self.position = at.nseconds() as f64 / 1e9;
        }
        if let Some(length) = pipe.playbin.query_duration::<gst::ClockTime>() {
            let length = length.nseconds() as f64 / 1e9;
            // Ohne genaue Angabe schätzt GStreamer die Länge und bessert laufend nach.
            if self.duration.is_none_or(|d| (d - length).abs() > 1.0) {
                self.duration = Some(length);
            }
        }
    }
}

fn open(job: &Job, volume: f64, muted: bool) -> Result<Pipe, String> {
    let text = |e: gst::glib::BoolError| e.to_string();
    let playbin = gst::ElementFactory::make("playbin3").property("uri", &job.url).build().map_err(text)?;
    playbin.set_property_from_str("flags", "audio+soft-volume+buffering");
    playbin.set_property("buffer-duration", RESERVE.nseconds() as i64);
    // Mit PipeWire oder PulseAudio bekommt die Lautstärke einen eigenen Regler im System.
    let sink = gst::ElementFactory::make("pulsesink").property("client-name", "EchoCast").build();
    if let Ok(sink) = sink {
        let about =
            gst::Structure::builder("props").field("media.role", "music").field("application.icon_name", "ch.swissecho.EchoCast").build();
        sink.set_property("stream-properties", about);
        playbin.set_property("audio-sink", sink);
    }
    // scaletempo hält beim schnelleren Hören die Tonhöhe.
    let chain =
        if job.live { "audioconvert ! volume name=dimmer" } else { "audioconvert ! scaletempo ! audioconvert ! volume name=dimmer" };
    let filter = gst::parse::bin_from_description(chain, true).map_err(|e| e.to_string())?;
    let dimmer = filter.by_name("dimmer");
    playbin.set_property("audio-filter", filter);
    playbin.connect("source-setup", false, |values| {
        let source = values[1].get::<gst::Element>().ok()?;
        if source.has_property("user-agent") {
            source.set_property("user-agent", concat!("EchoCast/", env!("CARGO_PKG_VERSION")));
            source.set_property_from_str("timeout", "10");
        }
        None
    });
    turn(&playbin, volume, muted);
    let messages = playbin.bus().ok_or("kein Bus")?.stream();
    let change = playbin.set_state(gst::State::Paused).map_err(|e| e.to_string());
    let pipe = Pipe {
        playbin,
        dimmer,
        messages,
        ready: change == Ok(gst::StateChangeSuccess::NoPreroll),
        jump: !job.fixed && (job.position > 0.0 || job.rate != 1.0),
        filling: Some(START),
        counts: false,
        alive: Instant::now(),
        playing_since: None,
    };
    // Auch wenn der Start scheitert: Warum, steht in der Fehlermeldung, die gleich folgt.
    Ok(pipe)
}

/// Unsere Regler sind wie die des Systems nach Gehör abgestuft, GStreamer rechnet mit der Spannung.
fn turn(playbin: &gst::Element, level: f64, muted: bool) {
    playbin.set_property("volume", level.powi(3));
    playbin.set_property("mute", muted);
}

fn judge(error: &gst::glib::Error, details: Option<&gst::StructureRef>) -> Trouble {
    let http = details.and_then(|d| d.get::<u32>("http-status-code").ok());
    let refused = http.is_some_and(|code| (400..500).contains(&code) && code != 408 && code != 429);
    // Falsches Format oder fehlender Decoder; bricht mitten im Strom etwas ab, war schon Ton da.
    let unreadable = error.matches(gst::StreamError::CodecNotFound)
        || error.matches(gst::StreamError::TypeNotFound)
        || error.matches(gst::StreamError::WrongType)
        || error.matches(gst::CoreError::MissingPlugin);
    if refused || unreadable { Trouble::Hopeless(error.to_string()) } else { Trouble::Dropout(error.to_string()) }
}
