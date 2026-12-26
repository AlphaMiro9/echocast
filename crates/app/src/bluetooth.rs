//! Das Handy über Bluetooth: koppeln, anzeigen was läuft, anhalten. Den Ton selbst spielt das Tonsystem (PipeWire); hier
//! geht es nur um das Gespräch mit BlueZ, dem Bluetooth-Dienst von Linux.
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cosmic::iced::futures::StreamExt;
use echocast_core::{Command, Phase, Remote, View};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, sleep_until};
use zbus::fdo::{ManagedObjects, ObjectManagerProxy};
use zbus::zvariant::OwnedVariant;
use zbus::{Connection, MatchRule, MessageStream, ObjectPath, OwnedObjectPath, interface};

use crate::mpris;

/// So lange ist der Laptop für neue Handys sichtbar.
const OPEN: Duration = Duration::from_secs(180);
/// Meldungen kommen in Schüben; einmal nachsehen genügt.
const PAUSE: Duration = Duration::from_millis(150);
/// So oft versuchen wir einzuschalten: Nach der Sperre braucht der Chip oft ein paar Sekunden.
const TRIES: usize = 8;
const AGENT: &str = "/ch/swissecho/EchoCast/bluetooth";
/// Damit bietet ein Handy an, Ton zu schicken; Kopfhörer tun das nicht.
const SOURCE: &str = "0000110a-0000-1000-8000-00805f9b34fb";
/// Ton und Fernbedienung. Mehr bekommt ein frisch gekoppeltes Handy nicht ungefragt.
const AUDIO: [&str; 5] = [SOURCE, "0000110b", "0000110c", "0000110d", "0000110e"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    /// Der Laptop hat Bluetooth, auch wenn es gerade aus ist.
    pub present: bool,
    pub pairing: Pairing,
    /// Name des verbundenen Handys.
    pub phone: Option<String>,
    pub track: Option<Track>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pairing {
    #[default]
    Off,
    /// Bluetooth geht gerade an.
    Starting,
    /// Sichtbar unter diesem Namen.
    Open(String),
    /// Zeigt das Handy dieselbe Zahl? Manche Geräte haben keine.
    Question {
        phone: String,
        code: Option<String>,
    },
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Das Handy lässt sich fernsteuern.
    pub remote: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Pair,
    Cancel,
    Answer(bool),
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

// --- Was BlueZ gerade weiss

#[derive(Default)]
struct Found {
    adapter: Option<Adapter>,
    phones: Vec<Phone>,
}

struct Adapter {
    path: OwnedObjectPath,
    name: String,
    powered: bool,
    endless: bool,
}

struct Phone {
    path: OwnedObjectPath,
    name: String,
    paired: bool,
    connected: bool,
    player: Option<OwnedObjectPath>,
    track: Track,
}

type Fields = HashMap<String, OwnedVariant>;

fn get<T: TryFrom<OwnedVariant>>(fields: &Fields, key: &str) -> Option<T> {
    T::try_from(fields.get(key)?.try_clone().ok()?).ok()
}

/// Namen und Titel kommen vom Handy: eine Zeile, und nicht endlos.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

fn read(objects: &ManagedObjects) -> Found {
    let part = |path: &OwnedObjectPath, name: &str| {
        objects.get(path)?.iter().find(|(interface, _)| interface.as_str() == name).map(|(_, fields)| fields)
    };
    let mut paths: Vec<_> = objects.keys().collect();
    paths.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let adapter = paths.iter().find_map(|path| {
        let fields = part(path, "org.bluez.Adapter1")?;
        Some(Adapter {
            path: (*path).clone(),
            name: tidy(&get::<String>(fields, "Alias").unwrap_or_default()),
            powered: get(fields, "Powered").unwrap_or(false),
            endless: get(fields, "DiscoverableTimeout") == Some(0u32),
        })
    });
    let phones = paths.iter().filter_map(|path| {
        let fields = part(path, "org.bluez.Device1")?;
        let connected = get(fields, "Connected").unwrap_or(false);
        let source = get::<Vec<String>>(fields, "UUIDs").is_some_and(|all| all.iter().any(|id| id == SOURCE));
        let below = format!("{}/", path.as_str());
        let inside = |name| paths.iter().filter(|p| p.as_str().starts_with(&below)).find_map(|p| Some((*p, part(p, name)?)));
        let player = inside("org.bluez.MediaPlayer1");
        let flows = inside("org.bluez.MediaTransport1").and_then(|(_, f)| get::<String>(f, "State")).is_some_and(|s| s == "active");
        let about = player.and_then(|(_, f)| get::<Fields>(f, "Track")).unwrap_or_default();
        let text = |key| tidy(&get::<String>(&about, key).unwrap_or_default());
        let status = player.and_then(|(_, f)| get::<String>(f, "Status"));
        let playing = match status.as_deref() {
            Some("playing" | "forward-seek" | "reverse-seek") => true,
            Some("paused" | "stopped") => false,
            // Manche Apps sagen nichts über sich, senden aber Ton.
            _ => flows,
        };
        let track =
            Track { title: text("Title"), artist: text("Artist"), playing: connected && source && playing, remote: player.is_some() };
        Some(Phone {
            path: (*path).clone(),
            name: tidy(&get::<String>(fields, "Alias").unwrap_or_default()),
            paired: get(fields, "Paired").unwrap_or(false),
            connected: connected && source,
            player: player.map(|(p, _)| p.clone()),
            track,
        })
    });
    Found { adapter, phones: phones.collect() }
}

// --- Fragen beim Koppeln

struct Question {
    device: OwnedObjectPath,
    code: Option<u32>,
    answer: oneshot::Sender<bool>,
}

/// BlueZ fragt hier nach, bevor es ein neues Handy hereinlässt.
struct Agent {
    questions: mpsc::UnboundedSender<Option<Question>>,
    /// Das Handy, dem der Nutzer zugestimmt hat.
    welcome: Arc<Mutex<Option<OwnedObjectPath>>>,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

impl Agent {
    async fn ask(&self, device: ObjectPath<'_>, code: Option<u32>) -> Result<(), Refusal> {
        let (answer, wait) = oneshot::channel();
        let device = OwnedObjectPath::from(device.into_owned());
        let _ = self.questions.send(Some(Question { device: device.clone(), code, answer }));
        if wait.await != Ok(true) {
            return Err(Refusal::Rejected("abgelehnt".into()));
        }
        if let Ok(mut welcome) = self.welcome.lock() {
            *welcome = Some(device);
        }
        Ok(())
    }
}

#[interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    async fn request_confirmation(&self, device: ObjectPath<'_>, passkey: u32) -> Result<(), Refusal> {
        self.ask(device, Some(passkey)).await
    }

    async fn request_authorization(&self, device: ObjectPath<'_>) -> Result<(), Refusal> {
        self.ask(device, None).await
    }

    fn authorize_service(&self, device: ObjectPath<'_>, uuid: &str) -> Result<(), Refusal> {
        let known = self.welcome.lock().is_ok_and(|w| w.as_ref().is_some_and(|w| w.as_str() == device.as_str()));
        if known && AUDIO.iter().any(|id| uuid.starts_with(id)) { Ok(()) } else { Err(Refusal::Rejected("nur Ton".into())) }
    }

    /// Das Handy hat abgebrochen.
    fn cancel(&self) {
        let _ = self.questions.send(None);
    }
}

// --- Der Ablauf

struct Follower {
    bus: Connection,
    remote: Remote,
    tell: watch::Sender<Bluetooth>,
    found: Found,
    pairing: Pairing,
    answer: Option<oneshot::Sender<bool>>,
    welcome: Arc<Mutex<Option<OwnedObjectPath>>>,
    /// Bis dahin sind wir sichtbar oder beantworten noch Rückfragen.
    until: Option<Instant>,
    /// Das Handy, das zuletzt gespielt hat; auch in der Pause bleibt es zu sehen.
    current: Option<OwnedObjectPath>,
    awake: Option<zbus::OwnedFd>,
}

pub async fn serve(
    mut view: watch::Receiver<View>,
    remote: Remote,
    mut asks: mpsc::UnboundedReceiver<Ask>,
    tell: watch::Sender<Bluetooth>,
) {
    loop {
        if let Err(e) = follow(&mut view, &remote, &mut asks, &tell).await {
            tracing::info!("Bluetooth: {e}");
        }
        tell.send_replace(Bluetooth::default());
        sleep(Duration::from_secs(10)).await;
        if view.has_changed().is_err() {
            return;
        }
    }
}

async fn follow(
    view: &mut watch::Receiver<View>,
    remote: &Remote,
    asks: &mut mpsc::UnboundedReceiver<Ask>,
    tell: &watch::Sender<Bluetooth>,
) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    let signals = || MatchRule::builder().msg_type(zbus::message::Type::Signal);
    let rule = signals().sender("org.bluez").build()?;
    let mut news = MessageStream::for_match_rule(rule, &bus, None).await?;
    // Der Dienst startet neu oder kommt erst später.
    let rule = signals().interface("org.freedesktop.DBus").member("NameOwnerChanged").arg(0, "org.bluez").build()?;
    let mut owner = MessageStream::for_match_rule(rule, &bus, None).await?;
    let (questions, mut asked) = mpsc::unbounded_channel();
    let welcome = Arc::new(Mutex::new(None));
    bus.object_server().at(AGENT, Agent { questions, welcome: welcome.clone() }).await?;
    let mut me = Follower {
        bus,
        remote: remote.clone(),
        tell: tell.clone(),
        found: Found::default(),
        pairing: Pairing::Off,
        answer: None,
        welcome,
        until: None,
        current: None,
        awake: None,
    };
    let casting = |view: &View| view.cast.now.as_ref().is_some_and(|n| n.phase != Phase::Paused);
    let (mut cast, mut slept) = { (casting(&view.borrow()), view.borrow().cast.slept) };
    me.refresh(cast).await;
    let mut look = None;
    loop {
        tokio::select! {
            message = news.next() => match message {
                Some(_) => { look.get_or_insert_with(|| Instant::now() + PAUSE); }
                None => return Ok(()),
            },
            Some(_) = owner.next() => { look.get_or_insert_with(|| Instant::now() + PAUSE); }
            () = until(look) => {
                look = None;
                me.refresh(cast).await;
            }
            () = until(me.until) => me.close().await,
            ask = asks.recv() => match ask {
                Some(ask) => me.act(ask).await,
                None => return Ok(()),
            },
            Some(question) = asked.recv() => {
                // Das Handy ist oft so neu, dass wir seinen Namen noch nicht kennen.
                me.refresh(cast).await;
                me.question(question);
            }
            changed = view.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                let (now, times) = { let v = view.borrow_and_update(); (casting(&v), v.cast.slept) };
                // Was zuletzt startet, spielt allein; und der Schlaftimer gilt für beides.
                if (now && !cast) || times != slept {
                    me.control("Pause");
                }
                (cast, slept) = (now, times);
            }
        }
        me.publish();
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl Follower {
    async fn refresh(&mut self, cast: bool) {
        let was = self.playing().is_some_and(|p| p.track.playing);
        // Läuft der Dienst nicht, gibt es für uns kein Bluetooth.
        self.found = match self.objects().await {
            Ok(objects) => read(&objects),
            Err(e) => {
                tracing::debug!("BlueZ: {e}");
                Found::default()
            }
        };
        if let Some(phone) = self.found.phones.iter().find(|p| p.track.playing) {
            if self.playing().is_none_or(|p| !p.track.playing) {
                self.current = Some(phone.path.clone());
            }
        } else if self.playing().is_none() {
            self.current = None;
        }
        let playing = self.playing().is_some_and(|p| p.track.playing);
        if playing && !was && cast {
            self.remote.send(Command::Pause);
        }
        if !playing {
            self.awake = None;
        } else if self.awake.is_none() {
            self.awake = mpris::stay_awake().await.inspect_err(|e| tracing::info!("Wachhalten: {e}")).ok();
        }
        self.greet().await;
    }

    async fn objects(&self) -> zbus::Result<ManagedObjects> {
        let manager = ObjectManagerProxy::builder(&self.bus).destination("org.bluez").path("/").build().await?;
        Ok(manager.get_managed_objects().await?)
    }

    fn playing(&self) -> Option<&Phone> {
        self.found.phones.iter().find(|p| p.connected && Some(&p.path) == self.current.as_ref())
    }

    fn publish(&self) {
        let phone = self.playing().or_else(|| self.found.phones.iter().find(|p| p.connected));
        let state = Bluetooth {
            present: self.found.adapter.is_some(),
            pairing: self.pairing.clone(),
            phone: phone.map(|p| p.name.clone()),
            track: self.playing().map(|p| p.track.clone()),
        };
        self.tell.send_if_modified(|old| std::mem::replace(old, state.clone()) != state);
    }

    async fn act(&mut self, ask: Ask) {
        match ask {
            Ask::Pair => {
                // Das Einschalten dauert; ohne Antwort drückt man sonst anderswo weiter.
                self.pairing = Pairing::Starting;
                self.publish();
                if let Err(e) = self.open().await {
                    tracing::warn!("Bluetooth einschalten: {e}");
                    self.close().await;
                    self.pairing = Pairing::Failed;
                }
            }
            Ask::Cancel => self.close().await,
            Ask::Answer(yes) => {
                if let Some(answer) = self.answer.take() {
                    let _ = answer.send(yes);
                }
                match (yes, &self.found.adapter) {
                    (true, Some(adapter)) => self.pairing = Pairing::Open(adapter.name.clone()),
                    _ => self.close().await,
                }
            }
            Ask::Play => self.control("Play"),
            Ask::Pause => self.control("Pause"),
            Ask::Next => self.control("Next"),
            Ask::Previous => self.control("Previous"),
            Ask::Stop => {
                self.control("Pause");
                self.current = None;
            }
        }
    }

    /// Schickt dem Handy einen Tastendruck, ohne auf es zu warten.
    fn control(&self, button: &'static str) {
        let Some(phone) = self.playing().filter(|p| button != "Pause" || p.track.playing) else { return };
        let Some(player) = phone.player.clone() else { return };
        let bus = self.bus.clone();
        tokio::spawn(async move {
            if let Err(e) = bus.call_method(Some("org.bluez"), &player, Some("org.bluez.MediaPlayer1"), button, &()).await {
                tracing::info!("{button}: {e}");
            }
        });
    }

    async fn set(&self, path: &OwnedObjectPath, interface: &str, key: &str, value: zbus::zvariant::Variant<'_>) -> zbus::Result<()> {
        let body = (interface, key, value);
        self.bus.call_method(Some("org.bluez"), path, Some("org.freedesktop.DBus.Properties"), "Set", &body).await?;
        Ok(())
    }

    async fn agent(&self, method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType + Sync)) -> zbus::Result<()> {
        self.bus.call_method(Some("org.bluez"), "/org/bluez", Some("org.bluez.AgentManager1"), method, body).await?;
        Ok(())
    }

    /// Macht den Laptop für neue Handys sichtbar und schaltet dafür Bluetooth ein, falls es aus ist.
    async fn open(&mut self) -> zbus::Result<()> {
        let missing = || zbus::Error::Failure("kein Bluetooth".into());
        let (path, name, powered, endless) = {
            let adapter = self.found.adapter.as_ref().ok_or_else(missing)?;
            (adapter.path.clone(), adapter.name.clone(), adapter.powered, adapter.endless)
        };
        let adapter = "org.bluez.Adapter1";
        if !powered && self.set(&path, adapter, "Powered", true.into()).await.is_err() {
            // Gesperrt wie im Flugmodus: erst freigeben, dann einschalten.
            unblock().map_err(|e| zbus::Error::Failure(e.to_string()))?;
            for round in 1.. {
                sleep(Duration::from_millis(700)).await;
                match self.set(&path, adapter, "Powered", true.into()).await {
                    Ok(()) => break,
                    Err(e) if round == TRIES => return Err(e),
                    Err(e) => tracing::info!("Bluetooth ist noch nicht so weit: {e}"),
                }
            }
        }
        let place = ObjectPath::try_from(AGENT)?;
        // Schon angemeldet ist kein Fehler: Der Nutzer hat nur nochmals gedrückt.
        let _ = self.agent("RegisterAgent", &(&place, "DisplayYesNo")).await;
        self.agent("RequestDefaultAgent", &(&place,)).await?;
        if endless {
            self.set(&path, adapter, "DiscoverableTimeout", (OPEN.as_secs() as u32).into()).await?;
        }
        self.set(&path, adapter, "Pairable", true.into()).await?;
        self.set(&path, adapter, "Discoverable", true.into()).await?;
        self.pairing = Pairing::Open(name);
        self.until = Some(Instant::now() + OPEN);
        Ok(())
    }

    /// Wieder unsichtbar, und Rückfragen beantwortet wieder das System.
    async fn close(&mut self) {
        self.pairing = Pairing::Off;
        self.answer = None;
        if let Ok(mut welcome) = self.welcome.lock() {
            *welcome = None;
        }
        if self.until.take().is_none() {
            return;
        }
        if let Some(adapter) = &self.found.adapter {
            let _ = self.set(&adapter.path, "org.bluez.Adapter1", "Discoverable", false.into()).await;
        }
        if let Ok(place) = ObjectPath::try_from(AGENT) {
            let _ = self.agent("UnregisterAgent", &(&place,)).await;
        }
    }

    fn question(&mut self, question: Option<Question>) {
        match question {
            // Nur wer gerade koppeln will, wird gefragt; alles andere lehnt sich mit dem Wegwerfen selbst ab.
            Some(q) if matches!(self.pairing, Pairing::Open(_)) => {
                let phone = self.found.phones.iter().find(|p| p.path == q.device).map(|p| p.name.clone()).unwrap_or_default();
                self.pairing = Pairing::Question { phone, code: q.code.map(|c| format!("{:03} {:03}", c / 1000, c % 1000)) };
                self.answer = Some(q.answer);
            }
            Some(_) => {}
            None => {
                self.answer = None;
                if let (Pairing::Question { .. }, Some(adapter)) = (&self.pairing, &self.found.adapter) {
                    self.pairing = Pairing::Open(adapter.name.clone());
                }
            }
        }
    }

    /// Ist das Handy gekoppelt, darf es künftig von selbst wiederkommen.
    async fn greet(&mut self) {
        if !matches!(self.pairing, Pairing::Open(_) | Pairing::Question { .. }) {
            return;
        }
        if self.found.adapter.as_ref().is_none_or(|a| !a.powered) {
            // Jemand hat Bluetooth ausgeschaltet: Jetzt findet uns kein Handy mehr.
            self.close().await;
            self.pairing = Pairing::Failed;
            return;
        }
        if !matches!(self.pairing, Pairing::Open(_)) {
            return;
        }
        let welcome = self.welcome.lock().ok().and_then(|w| w.clone());
        let Some(phone) = self.found.phones.iter().find(|p| p.paired && Some(&p.path) == welcome.as_ref()) else {
            // Ein altbekanntes Handy hat sich verbunden, etwa weil Bluetooth nur aus war.
            if self.found.phones.iter().any(|p| p.paired && p.connected) && welcome.is_none() {
                self.close().await;
            }
            return;
        };
        let path = phone.path.clone();
        if let Err(e) = self.set(&path, "org.bluez.Device1", "Trusted", true.into()).await {
            tracing::warn!("Vertrauen: {e}");
        }
        let bus = self.bus.clone();
        tokio::spawn(async move {
            // Meist verbindet das Handy den Ton selbst; sonst stossen wir es an.
            sleep(Duration::from_secs(3)).await;
            let _ = bus.call_method(Some("org.bluez"), &path, Some("org.bluez.Device1"), "ConnectProfile", &(SOURCE,)).await;
        });
        // Noch kurz da sein, falls BlueZ wegen der Fernbedienung nachfragt.
        self.pairing = Pairing::Off;
        self.until = Some(Instant::now() + Duration::from_secs(10));
    }
}

/// Hebt die Sperre für alle Bluetooth-Geräte auf; dasselbe tut der Schalter in den Einstellungen.
fn unblock() -> std::io::Result<()> {
    // struct rfkill_event: Nummer (4 Bytes), Art 2 = Bluetooth, Auftrag 3 = alle ändern, gesperrt 0, fest gesperrt 0.
    std::fs::OpenOptions::new().write(true).open("/dev/rfkill")?.write_all(&[0, 0, 0, 0, 2, 3, 0, 0])
}

#[cfg(test)]
mod tests {
    use zbus::zvariant::Variant;

    use super::*;

    fn object(list: &mut ManagedObjects, path: &str, interface: &str, fields: Vec<(&str, Variant<'_>)>) {
        let fields = fields.into_iter().map(|(key, value)| (key.to_owned(), value.try_to_owned().unwrap())).collect();
        let place = OwnedObjectPath::try_from(path.to_owned()).unwrap();
        list.entry(place).or_default().insert(interface.to_owned().try_into().unwrap(), fields);
    }

    fn device(list: &mut ManagedObjects, name: &str, kind: &str) {
        let uuids = vec![kind.to_owned()];
        let fields = vec![("Alias", name.into()), ("Paired", true.into()), ("Connected", true.into()), ("UUIDs", uuids.into())];
        object(list, &format!("/org/bluez/hci0/{name}"), "org.bluez.Device1", fields);
    }

    #[test]
    fn sees_what_the_phone_plays() {
        let mut list = ManagedObjects::default();
        object(&mut list, "/org/bluez/hci0", "org.bluez.Adapter1", vec![("Alias", "pop-os".into()), ("Powered", false.into())]);
        device(&mut list, "Handy", SOURCE);
        let track = HashMap::from([("Title", Variant::from(" Lied \n eins ")), ("Artist", "Band".into())]);
        let fields = vec![("Status", "playing".into()), ("Track", track.into())];
        object(&mut list, "/org/bluez/hci0/Handy/player0", "org.bluez.MediaPlayer1", fields);
        let found = read(&list);
        assert!(found.adapter.is_some_and(|a| a.name == "pop-os" && !a.powered));
        let phone = &found.phones[0];
        assert_eq!(phone.track, Track { title: "Lied eins".into(), artist: "Band".into(), playing: true, remote: true });
        assert_eq!(phone.player.as_ref().map(|p| p.as_str()), Some("/org/bluez/hci0/Handy/player0"));
    }

    #[test]
    fn leaves_headphones_alone_and_believes_the_sound() {
        let mut list = ManagedObjects::default();
        device(&mut list, "Kopf", "0000110b-0000-1000-8000-00805f9b34fb");
        device(&mut list, "Stumm", SOURCE);
        for name in ["Kopf", "Stumm"] {
            object(&mut list, &format!("/org/bluez/hci0/{name}/fd1"), "org.bluez.MediaTransport1", vec![("State", "active".into())]);
        }
        let found = read(&list);
        // Der Kopfhörer hört uns zu, das Handy spielt, auch ohne einen Titel zu nennen.
        assert_eq!(found.phones.iter().map(|p| (p.connected, p.track.playing)).collect::<Vec<_>>(), [(false, false), (true, true)]);
    }
}
