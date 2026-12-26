//! Das Cast-Gespräch (CASTV2) als Empfänger. Nur das Gespräch: Bytes hinein, Bytes und Aufträge an den Ton hinaus. Netz,
//! Verschlüsselung und Ton liegen woanders, deshalb lässt sich hier alles ohne Handy prüfen.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::envelope::{self, Broken, Message};

/// Der Standard-Player, den jeder Chromecast mitbringt. Mehr können wir nicht starten.
const APP: &str = "CC1AD845";
const RECEIVER: &str = "receiver-0";
const CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const CONTROL: &str = "urn:x-cast:com.google.cast.receiver";
const MEDIA: &str = "urn:x-cast:com.google.cast.media";
/// So viele Gesprächspartner auf einer Leitung genügen; mehr will nur, wer uns den Speicher füllen will.
const LINKS: usize = 32;
/// Darüber und darunter versteht man nichts mehr.
const RATES: std::ops::RangeInclusive<f64> = 0.5..=3.0;
/// So lang darf eine Warteschlange werden.
const ITEMS: usize = 500;
/// So viel Beschreibung geht je Sendung an die Handys zurück; ein paar davon müssen in eine Nachricht passen.
const ABOUT: usize = 8 * 1024;
/// So viele Sekunden vor dem Ende des Schlaftimers wird der Ton leiser.
const FADE: f64 = 30.0;
/// Weiter vorne heisst «Zurück»: die vorige Sendung. Danach: diese nochmals von vorn.
const RESTART: f64 = 5.0;

/// Eine Verbindung zu einem Handy.
pub type Client = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Playing,
    Paused,
}

/// Wie es dem Ton geht. [epoch] nennt den letzten Auftrag, den er schon kannte: Älteres ist überholt.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub epoch: u64,
    pub state: SoundState,
    pub position: f64,
    pub duration: Option<f64>,
    /// Die Verbindung zum Sender ist abgerissen, der Ton versucht es erneut.
    pub retrying: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundState {
    Active(Phase),
    Ended,
    Failed,
}

/// Auftrag an den Ton.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Load {
        url: String,
        live: bool,
        position: f64,
        rate: f64,
        play: bool,
    },
    Play,
    Pause,
    Stop,
    Seek(f64),
    Rate(f64),
    Volume(f64, bool),
    /// In so vielen Sekunden bis zur Stille ausblenden; None holt den Ton zurück.
    Fade(Option<f64>),
}

/// Ein Sender, den man am Laptop ohne Handy wieder starten kann.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Station {
    pub url: String,
    pub content_type: String,
    pub title: String,
    pub subtitle: String,
    pub image: String,
}

/// Was am Laptop selbst gedrückt wird, im Fenster oder mit den Medientasten.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Start(Station),
    Next,
    Previous,
    /// Schlaftimer in Minuten; None schaltet ihn aus.
    Sleep(Option<u32>),
    Play,
    Pause,
    Stop,
    Seek(f64),
    Volume(f64),
    Mute(bool),
}

/// Was gerade läuft, für die Oberfläche.
#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    /// Wechselt mit jeder neuen Sendung.
    pub id: i64,
    pub title: String,
    pub subtitle: String,
    pub image: String,
    pub live: bool,
    pub phase: Phase,
    pub position: f64,
    pub duration: Option<f64>,
    pub rate: f64,
    pub retrying: bool,
    pub url: String,
    pub content_type: String,
    /// Gibt es in der Warteschlange etwas davor und danach?
    pub previous: bool,
    pub next: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub now: Option<Now>,
    /// Titel dessen, was sich zuletzt nicht abspielen liess.
    pub failed: Option<String>,
    pub volume: f64,
    pub muted: bool,
    /// So viele Minuten läuft es noch, dann schläft es ein.
    pub sleep: Option<u32>,
    /// Wie oft der Schlaftimer schon abgelaufen ist: So hören auch andere Tonquellen auf ihn.
    pub slept: u64,
}

struct Item {
    id: i64,
    media: Value,
    autoplay: bool,
    start: f64,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Repeat {
    #[default]
    Off,
    All,
    Single,
}

impl Repeat {
    fn read(mode: &Value) -> Option<Self> {
        match mode.as_str()? {
            "REPEAT_OFF" => Some(Repeat::Off),
            "REPEAT_ALL" | "REPEAT_ALL_AND_SHUFFLE" => Some(Repeat::All),
            "REPEAT_SINGLE" => Some(Repeat::Single),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Repeat::Off => "REPEAT_OFF",
            Repeat::All => "REPEAT_ALL",
            Repeat::Single => "REPEAT_SINGLE",
        }
    }
}

/// Eine einzelne Sendung ist eine Warteschlange mit einem Eintrag.
#[derive(Default)]
struct Queue {
    items: Vec<Item>,
    at: usize,
    repeat: Repeat,
    /// Zuletzt ging es rückwärts: Lässt sich der Eintrag nicht abspielen, kommt der davor dran.
    back: bool,
}

impl Queue {
    fn next(&self) -> Option<usize> {
        let next = self.at + 1;
        if next < self.items.len() { Some(next) } else { (self.repeat == Repeat::All && self.items.len() > 1).then_some(0) }
    }

    fn previous(&self) -> Option<usize> {
        self.at.checked_sub(1).or_else(|| (self.repeat == Repeat::All && self.items.len() > 1).then(|| self.items.len() - 1))
    }

    fn find(&self, id: &Value) -> Option<usize> {
        let id = id.as_i64()?;
        self.items.iter().position(|item| item.id == id)
    }
}

/// Wer einen Ladeauftrag gab: Handy, Absender und Nummer.
type Order = (Client, String, u64);

struct Playing {
    now: Now,
    /// Bleibt für die ganze Warteschlange gleich, sonst hielte das Handy sie beim nächsten Titel für beendet.
    id: i64,
    metadata: Value,
    /// Wer den Ladeauftrag gab, bis der erste Ton kommt: Scheitert er, erfährt es dieses Handy.
    order: Option<Order>,
}

#[derive(Default)]
struct Line {
    inbox: Vec<u8>,
    out: Vec<u8>,
    /// Angemeldete Gespräche: wer (Absender) mit wem (wir oder unser Player).
    links: BTreeSet<(String, String)>,
}

pub struct Receiver {
    lines: BTreeMap<Client, Line>,
    session: Option<String>,
    /// Macht Sitzungen auch über einen Neustart hinweg unterscheidbar.
    seed: String,
    sessions: u64,
    media: Option<Playing>,
    queue: Queue,
    /// Ladeaufträge bisher, und alles, was sonst eine Nummer braucht.
    loads: i64,
    count: i64,
    /// Verbleibende Sekunden des Schlaftimers.
    sleep: Option<f64>,
    slept: u64,
    epoch: u64,
    volume: f64,
    muted: bool,
    failed: Option<String>,
    actions: Vec<(u64, Action)>,
}

impl Receiver {
    pub fn new(seed: String) -> Self {
        Receiver {
            lines: BTreeMap::new(),
            session: None,
            seed,
            sessions: 0,
            media: None,
            queue: Queue::default(),
            loads: 0,
            count: 0,
            sleep: None,
            slept: 0,
            epoch: 0,
            volume: 1.0,
            muted: false,
            failed: None,
            actions: Vec::new(),
        }
    }

    pub fn connect(&mut self, client: Client) {
        self.lines.insert(client, Line::default());
    }

    /// Das Handy ist weg. Was läuft, läuft weiter: Es kommt vielleicht gleich wieder.
    pub fn disconnect(&mut self, client: Client) {
        self.lines.remove(&client);
    }

    /// Was jetzt an dieses Handy geschickt werden muss.
    pub fn output(&mut self, client: Client) -> Vec<u8> {
        self.lines.get_mut(&client).map(|line| std::mem::take(&mut line.out)).unwrap_or_default()
    }

    /// Neue Aufträge an den Ton, jeder mit seiner Nummer.
    pub fn actions(&mut self) -> Vec<(u64, Action)> {
        std::mem::take(&mut self.actions)
    }

    pub fn snapshot(&self) -> Snapshot {
        let now = self.media.as_ref().map(|m| Now {
            previous: self.queue.previous().is_some(),
            next: self.queue.next().is_some(),
            ..m.now.clone()
        });
        Snapshot {
            now,
            failed: self.failed.clone(),
            volume: self.volume,
            muted: self.muted,
            sleep: self.sleep.map(|left| (left / 60.0).ceil() as u32),
            slept: self.slept,
        }
    }

    pub fn ping(&mut self, client: Client) {
        self.send(client, HEARTBEAT, RECEIVER, "*", &json!({"type": "PING"}));
    }

    /// Verarbeitet, was von einem Handy kam; Nachrichten dürfen beliebig zerstückelt sein.
    pub fn feed(&mut self, client: Client, bytes: &[u8]) -> Result<(), Broken> {
        let Some(line) = self.lines.get_mut(&client) else { return Ok(()) };
        line.inbox.extend_from_slice(bytes);
        while let Some(line) = self.lines.get_mut(&client) {
            let Some(message) = envelope::read(&mut line.inbox)? else { break };
            self.receive(client, &message);
        }
        Ok(())
    }

    fn receive(&mut self, client: Client, message: &Message) {
        // Unlesbares von einem Dienst, den wir nicht kennen, stört nicht.
        let Ok(body) = serde_json::from_str::<Value>(&message.payload) else { return };
        let kind = body["type"].as_str().unwrap_or_default();
        match message.namespace.as_str() {
            HEARTBEAT if kind == "PING" => self.send(client, HEARTBEAT, &message.to, &message.source, &json!({"type": "PONG"})),
            CONNECTION => self.link(client, message, kind),
            CONTROL => self.control(client, message, kind, &body),
            MEDIA if self.session.as_ref() == Some(&message.to) => self.player(client, message, kind, &body),
            // Diese Sitzung gibt es nicht mehr.
            MEDIA => self.send(client, CONNECTION, &message.to, &message.source, &json!({"type": "CLOSE"})),
            _ => {}
        }
    }

    fn link(&mut self, client: Client, message: &Message, kind: &str) {
        let known = message.to == RECEIVER || self.session.as_ref() == Some(&message.to);
        let Some(line) = self.lines.get_mut(&client) else { return };
        let link = (message.source.clone(), message.to.clone());
        match kind {
            "CONNECT" if known && line.links.len() < LINKS => {
                line.links.insert(link);
            }
            "CONNECT" => self.send(client, CONNECTION, &message.to, &message.source, &json!({"type": "CLOSE"})),
            "CLOSE" => {
                line.links.remove(&link);
            }
            _ => {}
        }
    }

    // --- Das Gerät: Player starten und beenden, Lautstärke

    fn control(&mut self, client: Client, message: &Message, kind: &str, body: &Value) {
        let request = body["requestId"].as_u64().unwrap_or(0);
        let from = &message.source;
        match kind {
            "GET_STATUS" => {}
            "LAUNCH" if body["appId"] == APP => {
                self.open_session();
            }
            "LAUNCH" => {
                let answer = json!({"type": "LAUNCH_ERROR", "requestId": request, "reason": "NOT_FOUND"});
                return self.send(client, CONTROL, RECEIVER, from, &answer);
            }
            "STOP" if body["sessionId"].is_null() || body["sessionId"].as_str() == self.session.as_deref() => self.end_session(),
            "SET_VOLUME" => self.set_volume(&body["volume"]),
            "GET_APP_AVAILABILITY" => {
                let known = |id: &Value| if id == APP { "APP_AVAILABLE" } else { "APP_UNAVAILABLE" };
                let list = body["appId"].as_array().into_iter().flatten();
                let availability: serde_json::Map<_, _> = list.filter_map(|id| Some((id.as_str()?.to_owned(), known(id).into()))).collect();
                let answer = json!({"responseType": "GET_APP_AVAILABILITY", "requestId": request, "availability": availability});
                return self.send(client, CONTROL, RECEIVER, from, &answer);
            }
            _ => return self.refuse(client, message, request),
        }
        let status = self.receiver_status(request);
        self.send(client, CONTROL, RECEIVER, from, &status);
        if kind != "GET_STATUS" {
            self.tell_receiver();
        }
    }

    /// Das Programm wird beendet.
    pub fn close(&mut self) {
        self.end_session();
        self.tell_receiver();
    }

    fn open_session(&mut self) {
        if self.session.is_none() {
            self.sessions += 1;
            self.session = Some(format!("{}-{}", self.seed, self.sessions));
        }
    }

    fn end_session(&mut self) {
        self.finish("CANCELLED");
        self.failed = None;
        let Some(session) = self.session.take() else { return };
        self.broadcast(CONNECTION, &session, &json!({"type": "CLOSE"}));
        for line in self.lines.values_mut() {
            line.links.retain(|(_, to)| *to != session);
        }
    }

    fn set_volume(&mut self, volume: &Value) {
        let level = volume["level"].as_f64().unwrap_or(self.volume).clamp(0.0, 1.0);
        let muted = volume["muted"].as_bool().unwrap_or(self.muted);
        if (level, muted) != (self.volume, self.muted) {
            (self.volume, self.muted) = (level, muted);
            self.act(Action::Volume(level, muted));
        }
    }

    fn receiver_status(&self, request: u64) -> Value {
        let mut status = json!({"volume": self.volume()});
        status["volume"]["controlType"] = json!("attenuation");
        status["volume"]["stepInterval"] = json!(0.05);
        // Ohne Programm fehlt die Liste nicht, sie ist leer: Sonst hielte ein Handy die alte Sitzung für lebendig.
        status["applications"] = match &self.session {
            Some(session) => json!([{
                "appId": APP,
                "displayName": "Default Media Receiver",
                "sessionId": session,
                "transportId": session,
                "statusText": self.media.as_ref().map_or("", |m| &m.now.title),
                "isIdleScreen": false,
                "namespaces": [{"name": MEDIA}],
            }]),
            None => json!([]),
        };
        json!({"type": "RECEIVER_STATUS", "requestId": request, "status": status})
    }

    fn volume(&self) -> Value {
        json!({"level": self.volume, "muted": self.muted})
    }

    // --- Der Player: laden, anhalten, springen

    fn player(&mut self, client: Client, message: &Message, kind: &str, body: &Value) {
        let request = body["requestId"].as_u64().unwrap_or(0);
        match kind {
            "GET_STATUS" => {}
            "LOAD" | "QUEUE_LOAD" => return self.load(client, &message.source, request, kind, body),
            "SET_VOLUME" => {
                self.set_volume(&body["volume"]);
                self.tell_receiver();
            }
            "PLAY" | "PAUSE" | "SEEK" | "STOP" | "SET_PLAYBACK_RATE" | "QUEUE_UPDATE" | "QUEUE_INSERT" | "QUEUE_REMOVE"
            | "QUEUE_GET_ITEM_IDS" | "QUEUE_GET_ITEMS" => {
                let asked = body["mediaSessionId"].as_i64();
                let Some(media) = self.media.as_ref().filter(|m| asked.is_none_or(|id| id == m.id)) else {
                    return self.refuse(client, message, request);
                };
                let (live, playing) = (media.now.live, media.now.phase != Phase::Paused);
                match kind {
                    "PLAY" => self.play(),
                    "PAUSE" => self.pause(),
                    "SEEK" if live => return self.refuse(client, message, request),
                    "SEEK" => {
                        self.seek(body["currentTime"].as_f64().unwrap_or(media.now.position));
                        match body["resumeState"].as_str() {
                            Some("PLAYBACK_START") if !playing => self.play(),
                            Some("PLAYBACK_PAUSE") if playing => self.pause(),
                            _ => {}
                        }
                    }
                    "STOP" => self.finish("CANCELLED"),
                    "QUEUE_UPDATE" => self.update_queue(body),
                    "QUEUE_INSERT" => self.insert(body),
                    "QUEUE_REMOVE" => self.remove(&body["itemIds"]),
                    "QUEUE_GET_ITEM_IDS" => {
                        let ids: Vec<i64> = self.queue.items.iter().map(|item| item.id).collect();
                        let answer = json!({"type": "QUEUE_ITEM_IDS", "requestId": request, "itemIds": ids});
                        return self.send(client, MEDIA, &message.to, &message.source, &answer);
                    }
                    "QUEUE_GET_ITEMS" => {
                        // Mehr als ein paar auf einmal passen nicht in eine Nachricht.
                        let wanted = body["itemIds"].as_array().into_iter().flatten();
                        let items: Vec<Value> = wanted.filter_map(|id| self.queue.find(id)).take(5).map(|at| self.item(at)).collect();
                        let answer = json!({"type": "QUEUE_ITEMS", "requestId": request, "items": items});
                        return self.send(client, MEDIA, &message.to, &message.source, &answer);
                    }
                    _ => self.set_rate(body["playbackRate"].as_f64().unwrap_or(1.0)),
                }
            }
            _ => return self.refuse(client, message, request),
        }
        let status = self.media_status(request);
        self.send(client, MEDIA, &message.to, &message.source, &status);
        if kind != "GET_STATUS" {
            self.tell_media();
        }
    }

    fn load(&mut self, client: Client, from: &str, request: u64, kind: &str, body: &Value) {
        self.finish("INTERRUPTED");
        self.failed = None;
        let list = if kind == "QUEUE_LOAD" { body } else { &body["queueData"] };
        let mut items = self.items(&list["items"], ITEMS);
        if items.is_empty() {
            items = self.items(&json!([body]), 1);
        }
        let at = (list["startIndex"].as_u64().unwrap_or(0) as usize).min(items.len().saturating_sub(1));
        self.queue = Queue { items, at, repeat: Repeat::read(&list["repeatMode"]).unwrap_or_default(), back: false };
        self.loads += 1;
        let position = body["currentTime"].as_f64();
        let rate = rate(body["playbackRate"].as_f64().unwrap_or(1.0));
        if self.begin(at, position, rate, self.loads, Some((client, from.to_owned(), request))) {
            let status = self.media_status(request);
            self.send(client, MEDIA, &self.transport(), from, &status);
            self.tell_media();
            self.tell_receiver();
        }
    }

    /// Liest Einträge aus einem Auftrag und gibt jedem eine Nummer.
    fn items(&mut self, list: &Value, room: usize) -> Vec<Item> {
        let list = list.as_array().into_iter().flatten().filter(|entry| entry["media"].is_object()).take(room);
        list.map(|entry| {
            self.count += 1;
            let start = entry["startTime"].as_f64().unwrap_or(0.0);
            Item { id: self.count, media: entry["media"].clone(), autoplay: entry["autoplay"].as_bool().unwrap_or(true), start }
        })
        .collect()
    }

    /// Spielt den Eintrag [at]. Lässt er sich nicht öffnen, kommt der nächste dran; false, wenn keiner geht.
    fn begin(&mut self, mut at: usize, mut position: Option<f64>, rate: f64, id: i64, order: Option<Order>) -> bool {
        while let Some(item) = self.queue.items.get(at) {
            self.queue.at = at;
            let source = &item.media;
            let url = source["contentUrl"].as_str().or(source["contentId"].as_str()).unwrap_or_default().to_owned();
            let metadata = &source["metadata"];
            let text = |key: &str| tidy(metadata[key].as_str().unwrap_or_default());
            let title = match text("title") {
                title if title.is_empty() => host(&url).to_owned(),
                title => title,
            };
            // Nur Adressen im Netz: GStreamer öffnet sonst auch Dateien und das Mikrofon dieses Laptops.
            if !url.starts_with("http://") && !url.starts_with("https://") || url.len() > 8192 {
                self.failed = Some(title);
                position = None;
                at += 1;
                continue;
            }
            let live = source["streamType"] == "LIVE";
            let position = if live { 0.0 } else { position.unwrap_or(item.start).max(0.0) };
            let rate = if live { 1.0 } else { rate };
            let play = item.autoplay;
            self.count += 1;
            self.media = Some(Playing {
                now: Now {
                    id: self.count,
                    title,
                    subtitle: ["artist", "subtitle", "albumName"].map(text).into_iter().find(|t| !t.is_empty()).unwrap_or_default(),
                    image: metadata["images"][0]["url"].as_str().filter(|u| u.starts_with("http")).unwrap_or_default().to_owned(),
                    live,
                    phase: Phase::Loading,
                    position,
                    duration: None,
                    rate,
                    retrying: false,
                    url: url.clone(),
                    content_type: source["contentType"].as_str().unwrap_or_default().to_owned(),
                    previous: false,
                    next: false,
                },
                id,
                metadata: about(metadata),
                order,
            });
            self.act(Action::Load { url, live, position, rate, play });
            return true;
        }
        self.media = None;
        if let Some((client, from, request)) = order {
            self.load_failed(client, &from, request);
        }
        false
    }

    /// Wechselt innerhalb der Warteschlange.
    fn go(&mut self, at: usize, position: Option<f64>) {
        let Some(media) = self.media.take() else { return };
        self.failed = None;
        self.queue.back = at < self.queue.at;
        if let Some(item) = self.queue.items.get_mut(at) {
            // Wer weiterschaltet, will etwas hören.
            item.autoplay = true;
        }
        if !self.begin(at, position, media.now.rate, media.id, media.order.clone()) {
            // Der Auftrag ist schon beantwortet; jetzt noch allen sagen, dass Schluss ist.
            self.media = Some(Playing { order: None, ..media });
            self.finish("ERROR");
        }
        self.tell_receiver();
    }

    fn update_queue(&mut self, body: &Value) {
        if let Some(repeat) = Repeat::read(&body["repeatMode"]) {
            self.queue.repeat = repeat;
        }
        let position = body["currentTime"].as_f64();
        if let Some(at) = self.queue.find(&body["currentItemId"]) {
            self.go(at, position);
        } else if let Some(step) = body["jump"].as_i64().filter(|step| *step != 0) {
            let at = self.queue.at as i64 + step;
            let size = self.queue.items.len() as i64;
            let inside = (0..size).contains(&at) || self.queue.repeat == Repeat::All;
            if inside && size > 0 {
                self.go(at.rem_euclid(size) as usize, position);
            }
        }
    }

    fn insert(&mut self, body: &Value) {
        let new = self.items(&body["items"], ITEMS.saturating_sub(self.queue.items.len()));
        let queue = &mut self.queue;
        let place = queue.find(&body["insertBefore"]).unwrap_or(queue.items.len());
        if place <= queue.at {
            queue.at += new.len();
        }
        queue.items.splice(place..place, new);
    }

    fn remove(&mut self, ids: &Value) {
        let gone = |item: &Item| ids.as_array().is_some_and(|ids| ids.iter().any(|id| id.as_i64() == Some(item.id)));
        let queue = &mut self.queue;
        let current = queue.items.get(queue.at).is_some_and(gone);
        let before = queue.items.iter().take(queue.at).filter(|item| gone(item)).count();
        queue.items.retain(|item| !gone(item));
        queue.at -= before;
        if current {
            match queue.at {
                at if at < queue.items.len() => self.go(at, None),
                _ => self.finish("CANCELLED"),
            }
        }
    }

    fn item(&self, at: usize) -> Value {
        let item = &self.queue.items[at];
        let (id, media) = (&item.media["contentId"], &item.media);
        json!({
            "itemId": item.id,
            "orderId": at,
            "autoplay": item.autoplay,
            "startTime": item.start,
            "media": {
                "contentId": id,
                "contentType": media["contentType"],
                "streamType": media["streamType"],
                "metadata": about(&media["metadata"]),
            },
        })
    }

    fn load_failed(&mut self, client: Client, to: &str, request: u64) {
        self.send(client, MEDIA, &self.transport(), to, &json!({"type": "LOAD_FAILED", "requestId": request}));
    }

    /// Beendet, was läuft, und sagt allen, warum.
    fn finish(&mut self, reason: &str) {
        let Some(media) = self.media.take() else { return };
        self.queue = Queue::default();
        // Nach dem Ende hat der Ton schon selbst aufgehört, ein weiterer Auftrag schadet aber nicht.
        self.act(Action::Stop);
        let status = json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [{
            "mediaSessionId": media.id,
            "playerState": "IDLE",
            "idleReason": reason,
            "currentTime": media.now.position,
            "playbackRate": media.now.rate,
            "supportedMediaCommands": 0,
            "volume": self.volume(),
        }]});
        self.broadcast(MEDIA, &self.transport(), &status);
        if let Some((client, from, request)) = media.order {
            match reason {
                "ERROR" => self.load_failed(client, &from, request),
                _ => self.send(client, MEDIA, &self.transport(), &from, &json!({"type": "LOAD_CANCELLED", "requestId": request})),
            }
        }
    }

    fn play(&mut self) {
        if let Some(media) = &mut self.media {
            // Ob es wirklich schon spielt, meldet gleich der Ton.
            media.now.phase = Phase::Loading;
            self.act(Action::Play);
        }
    }

    fn pause(&mut self) {
        if let Some(media) = &mut self.media {
            media.now.phase = Phase::Paused;
            self.act(Action::Pause);
        }
    }

    fn seek(&mut self, position: f64) {
        if let Some(media) = self.media.as_mut().filter(|m| !m.now.live) {
            let position = position.clamp(0.0, media.now.duration.unwrap_or(f64::MAX));
            media.now.position = position;
            self.act(Action::Seek(position));
        }
    }

    fn set_rate(&mut self, wish: f64) {
        if let Some(media) = self.media.as_mut().filter(|m| !m.now.live) {
            media.now.rate = rate(wish);
            let rate = media.now.rate;
            self.act(Action::Rate(rate));
        }
    }

    fn media_status(&self, request: u64) -> Value {
        let Some(Playing { now, id, metadata, .. }) = &self.media else {
            return json!({"type": "MEDIA_STATUS", "requestId": request, "status": []});
        };
        // Pause 1, Springen 2, Lautstärke 4, Stumm 8, Weiter 64, Zurück 128, Tempo 8192.
        let mut commands = if now.live { 1 | 4 | 8 } else { 1 | 2 | 4 | 8 | 8192 };
        let queue = &self.queue;
        commands |= if queue.next().is_some() { 64 } else { 0 } | if queue.previous().is_some() { 128 } else { 0 };
        let mut status = json!({
            "mediaSessionId": id,
            "playerState": match now.phase {
                Phase::Loading => "BUFFERING",
                Phase::Playing => "PLAYING",
                Phase::Paused => "PAUSED",
            },
            "currentTime": now.position,
            "playbackRate": now.rate,
            "supportedMediaCommands": commands,
            "volume": self.volume(),
            "media": {
                "contentId": now.url,
                "contentUrl": now.url,
                "contentType": now.content_type,
                "streamType": if now.live { "LIVE" } else { "BUFFERED" },
                "metadata": metadata,
                "duration": now.duration,
            },
        });
        if let Some(item) = queue.items.get(queue.at) {
            status["currentItemId"] = json!(item.id);
            status["repeatMode"] = json!(queue.repeat.name());
            // Nur die Nachbarn; den Rest holt sich, wer ihn braucht.
            let near = queue.at.saturating_sub(1)..(queue.at + 2).min(queue.items.len());
            status["items"] = near.map(|at| self.item(at)).collect();
        }
        json!({"type": "MEDIA_STATUS", "requestId": request, "status": [status]})
    }

    // --- Vom Laptop: Tasten im Fenster und Neuigkeiten vom Ton

    pub fn command(&mut self, command: Command) {
        let volume = matches!(command, Command::Volume(_) | Command::Mute(_));
        match command {
            Command::Start(station) => self.start(&station),
            Command::Next => {
                if let Some(at) = self.queue.next() {
                    self.go(at, None);
                }
            }
            Command::Previous => {
                let begun = self.media.as_ref().is_some_and(|m| !m.now.live && m.now.position > RESTART);
                match self.queue.previous() {
                    Some(at) if !begun => self.go(at, None),
                    _ => self.seek(0.0),
                }
            }
            Command::Sleep(minutes) => self.set_sleep(minutes),
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::Stop => {
                self.failed = None;
                self.finish("CANCELLED");
            }
            Command::Seek(position) => self.seek(position),
            Command::Volume(level) => self.set_volume(&json!({"level": level, "muted": false})),
            Command::Mute(muted) => self.set_volume(&json!({"muted": muted})),
        }
        if volume { self.tell_receiver() } else { self.tell_media() }
    }

    /// Ein Sender von vorhin, ohne Handy. Eine Sitzung gibt es trotzdem: So kann ein Handy dazukommen und übernehmen.
    fn start(&mut self, station: &Station) {
        self.finish("INTERRUPTED");
        self.failed = None;
        self.open_session();
        let images = if station.image.is_empty() { json!([]) } else { json!([{"url": station.image}]) };
        let media = json!({
            "contentId": station.url,
            "contentType": station.content_type,
            "streamType": "LIVE",
            "metadata": {"metadataType": 0, "title": station.title, "subtitle": station.subtitle, "images": images},
        });
        self.queue = Queue { items: self.items(&json!([{ "media": media }]), 1), ..Queue::default() };
        self.loads += 1;
        self.begin(0, None, 1.0, self.loads, None);
        self.tell_receiver();
    }

    // --- Schlaftimer

    fn set_sleep(&mut self, minutes: Option<u32>) {
        if self.sleep.is_some_and(|left| left <= FADE) {
            self.act(Action::Fade(None));
        }
        self.sleep = minutes.map(|m| f64::from(m) * 60.0);
    }

    pub fn sleeping(&self) -> bool {
        self.sleep.is_some()
    }

    /// So viele Sekunden sind vergangen.
    pub fn pass(&mut self, seconds: f64) {
        let Some(before) = self.sleep else { return };
        let left = before - seconds;
        if left > 0.0 {
            self.sleep = Some(left);
            if left <= FADE && before > FADE {
                self.act(Action::Fade(Some(left)));
            }
            return;
        }
        self.sleep = None;
        self.slept += 1;
        // Pause statt Stopp: Eine Folge geht morgen an derselben Stelle weiter.
        if self.media.as_ref().is_some_and(|m| m.now.phase != Phase::Paused) {
            self.pause();
            self.tell_media();
        }
        self.act(Action::Fade(None));
    }

    /// Jemand hat am Lautstärkeregler des Systems gedreht.
    pub fn mixer(&mut self, level: f64, muted: bool) {
        (self.volume, self.muted) = (level.clamp(0.0, 1.0), muted);
        self.tell_receiver();
    }

    pub fn report(&mut self, report: &Report) {
        // Der Ton wusste noch nichts vom letzten Auftrag: überholt.
        if report.epoch != self.epoch {
            return;
        }
        let Some(media) = &mut self.media else { return };
        let phase = match report.state {
            SoundState::Active(phase) => phase,
            SoundState::Ended => {
                let next = if self.queue.repeat == Repeat::Single { Some(self.queue.at) } else { self.queue.next() };
                return match next {
                    Some(at) => {
                        self.go(at, None);
                        self.tell_media();
                    }
                    None => self.finish("FINISHED"),
                };
            }
            SoundState::Failed => {
                let title = media.now.title.clone();
                // Nur vorwärts: Im Kreis herum liefe es ewig, wenn gar nichts geht.
                let back = self.queue.at.checked_sub(1).filter(|_| self.queue.back);
                let next = back.unwrap_or(self.queue.at + 1);
                if next < self.queue.items.len() {
                    self.go(next, None);
                    self.tell_media();
                } else {
                    self.finish("ERROR");
                }
                self.failed = Some(title);
                return;
            }
        };
        let before = (media.now.phase, media.now.duration.map(f64::round));
        media.now.phase = phase;
        media.now.position = report.position;
        media.now.duration = report.duration;
        media.now.retrying = report.retrying;
        if phase != Phase::Loading {
            media.order = None;
        }
        // Die Stelle allein rechnet das Handy selbst weiter.
        if before != (phase, report.duration.map(f64::round)) {
            self.tell_media();
        }
    }

    // --- Verschicken

    fn act(&mut self, action: Action) {
        self.epoch += 1;
        self.actions.push((self.epoch, action));
    }

    fn transport(&self) -> String {
        self.session.clone().unwrap_or_default()
    }

    fn refuse(&mut self, client: Client, message: &Message, request: u64) {
        let answer = json!({"type": "INVALID_REQUEST", "requestId": request, "reason": "INVALID_COMMAND"});
        self.send(client, &message.namespace, &message.to, &message.source, &answer);
    }

    fn tell_receiver(&mut self) {
        let status = self.receiver_status(0);
        self.broadcast(CONTROL, RECEIVER, &status);
    }

    fn tell_media(&mut self) {
        if self.media.is_some() {
            let status = self.media_status(0);
            self.broadcast(MEDIA, &self.transport(), &status);
        }
    }

    /// An alle, die sich bei [from] angemeldet haben.
    fn broadcast(&mut self, namespace: &str, from: &str, body: &Value) {
        let all: Vec<Client> = self.lines.iter().filter(|(_, l)| l.links.iter().any(|(_, to)| to == from)).map(|(id, _)| *id).collect();
        for client in all {
            self.send(client, namespace, from, "*", body);
        }
    }

    fn send(&mut self, client: Client, namespace: &str, source: &str, to: &str, body: &Value) {
        if let Some(line) = self.lines.get_mut(&client) {
            let message = Message { source: source.into(), to: to.into(), namespace: namespace.into(), payload: body.to_string() };
            envelope::write(&mut line.out, &message);
        }
    }
}

fn rate(wish: f64) -> f64 {
    wish.clamp(*RATES.start(), *RATES.end())
}

/// Die Beschreibung geht an alle Handys zurück und muss dort in eine Nachricht passen.
fn about(metadata: &Value) -> Value {
    if metadata.to_string().len() < ABOUT { metadata.clone() } else { json!({}) }
}

/// Titel stammen von irgendwoher: eine Zeile, und nicht endlos.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

fn host(url: &str) -> &str {
    url.split("//").nth(1).and_then(|rest| rest.split(['/', ':', '?']).next()).unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Client = 1;
    const B: Client = 2;

    struct Heard {
        namespace: String,
        from: String,
        to: String,
        body: Value,
    }

    fn receiver() -> Receiver {
        let mut r = Receiver::new("s".into());
        r.connect(A);
        r
    }

    fn say(r: &mut Receiver, client: Client, namespace: &str, to: &str, body: Value) {
        let mut bytes = Vec::new();
        let message = Message { source: "sender-0".into(), to: to.into(), namespace: namespace.into(), payload: body.to_string() };
        envelope::write(&mut bytes, &message);
        r.feed(client, &bytes).unwrap();
    }

    fn heard(r: &mut Receiver, client: Client) -> Vec<Heard> {
        let mut out = r.output(client);
        std::iter::from_fn(|| envelope::read(&mut out).unwrap())
            .map(|m| Heard { namespace: m.namespace, from: m.source, to: m.to, body: serde_json::from_str(&m.payload).unwrap() })
            .collect()
    }

    fn acts(r: &mut Receiver) -> Vec<Action> {
        r.actions().into_iter().map(|(_, action)| action).collect()
    }

    /// Anmelden und Player starten, wie es SwissEcho tut; gibt die Sitzung zurück.
    fn launch(r: &mut Receiver, client: Client) -> String {
        say(r, client, CONNECTION, RECEIVER, json!({"type": "CONNECT"}));
        say(r, client, CONTROL, RECEIVER, json!({"type": "LAUNCH", "appId": APP, "requestId": 1}));
        let answer = heard(r, client);
        assert_eq!((answer[0].to.as_str(), &answer[0].body["requestId"]), ("sender-0", &json!(1)));
        let session = answer[0].body["status"]["applications"][0]["transportId"].as_str().unwrap().to_owned();
        say(r, client, CONNECTION, &session, json!({"type": "CONNECT"}));
        session
    }

    fn load(r: &mut Receiver, client: Client, session: &str, request: u64, live: bool) {
        let body = json!({"type": "LOAD", "requestId": request, "sessionId": session, "autoplay": true, "currentTime": 90.5, "playbackRate": 1.5, "media": {
            "contentId": "https://a.ch/b.mp3", "contentType": "audio/mpeg", "streamType": if live { "LIVE" } else { "BUFFERED" },
            "metadata": {"metadataType": 3, "title": " Echo \n der Zeit ", "artist": "SRF", "images": [{"url": "https://a.ch/b.jpg"}]},
        }});
        say(r, client, MEDIA, session, body);
    }

    fn report(r: &mut Receiver, state: SoundState, position: f64) {
        let epoch = r.epoch;
        r.report(&Report { epoch, state, position, duration: Some(1800.0), retrying: false });
    }

    const PLAYING: SoundState = SoundState::Active(Phase::Playing);

    #[test]
    fn plays_a_station() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, true);
        assert_eq!(acts(&mut r), [Action::Load { url: "https://a.ch/b.mp3".into(), live: true, position: 0.0, rate: 1.0, play: true }]);
        // Die Antwort auf den Auftrag kommt sofort, sonst weiss das Handy nicht, was es anhalten könnte.
        let answer = &heard(&mut r, A)[0];
        assert_eq!((answer.namespace.as_str(), answer.from.as_str(), &answer.body["requestId"]), (MEDIA, session.as_str(), &json!(7)));
        assert_eq!(answer.body["status"][0]["playerState"], "BUFFERING");
        report(&mut r, PLAYING, 0.0);
        let news = &heard(&mut r, A)[0];
        assert_eq!((news.to.as_str(), &news.body["status"][0]["playerState"]), ("*", &json!("PLAYING")));
        let now = r.snapshot().now.unwrap();
        assert_eq!((now.title.as_str(), now.subtitle.as_str(), now.live, now.phase), ("Echo der Zeit", "SRF", true, Phase::Playing));
    }

    #[test]
    fn starts_an_episode_in_the_middle_and_jumps() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, false);
        assert!(matches!(acts(&mut r)[0], Action::Load { live: false, position: 90.5, rate: 1.5, .. }));
        report(&mut r, PLAYING, 91.0);
        heard(&mut r, A);
        say(&mut r, A, MEDIA, &session, json!({"type": "SEEK", "requestId": 8, "mediaSessionId": 1, "currentTime": 600}));
        let answer = &heard(&mut r, A)[0].body;
        assert_eq!((&answer["requestId"], &answer["status"][0]["currentTime"]), (&json!(8), &json!(600.0)));
        assert_eq!(answer["status"][0]["media"]["duration"], 1800.0);
        // Was der Ton noch von vor dem Sprung meldet, zählt nicht mehr.
        r.report(&Report { epoch: r.epoch - 1, state: PLAYING, position: 92.0, duration: None, retrying: false });
        assert_eq!(r.snapshot().now.unwrap().position, 600.0);
        say(&mut r, A, MEDIA, &session, json!({"type": "SET_PLAYBACK_RATE", "requestId": 9, "mediaSessionId": 1, "playbackRate": 9}));
        say(&mut r, A, MEDIA, &session, json!({"type": "SEEK", "requestId": 9, "mediaSessionId": 1, "currentTime": 99999}));
        assert_eq!(acts(&mut r), [Action::Seek(600.0), Action::Rate(3.0), Action::Seek(1800.0)]);
        report(&mut r, SoundState::Ended, 1800.0);
        let last = heard(&mut r, A).pop().unwrap().body;
        assert_eq!((&last["status"][0]["playerState"], &last["status"][0]["idleReason"]), (&json!("IDLE"), &json!("FINISHED")));
        assert_eq!(r.snapshot().now, None);
    }

    #[test]
    fn pauses_from_the_phone_and_from_the_laptop() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, true);
        report(&mut r, PLAYING, 0.0);
        acts(&mut r);
        heard(&mut r, A);
        say(&mut r, A, MEDIA, &session, json!({"type": "PAUSE", "requestId": 8, "mediaSessionId": 1}));
        assert_eq!(heard(&mut r, A)[0].body["status"][0]["playerState"], "PAUSED");
        r.command(Command::Play);
        assert_eq!(heard(&mut r, A)[0].body["status"][0]["playerState"], "BUFFERING");
        r.command(Command::Stop);
        assert_eq!(heard(&mut r, A)[0].body["status"][0]["idleReason"], "CANCELLED");
        assert_eq!(acts(&mut r), [Action::Pause, Action::Play, Action::Stop]);
        // Die Sitzung bleibt: Das Handy kann gleich wieder etwas schicken.
        load(&mut r, A, &session, 9, true);
        assert_eq!(acts(&mut r).len(), 1);
    }

    #[test]
    fn changes_the_station() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, true);
        report(&mut r, PLAYING, 0.0);
        let old = r.epoch;
        heard(&mut r, A);
        load(&mut r, A, &session, 8, true);
        let messages = heard(&mut r, A);
        assert_eq!(
            (&messages[0].body["status"][0]["mediaSessionId"], &messages[0].body["status"][0]["idleReason"]),
            (&json!(1), &json!("INTERRUPTED"))
        );
        assert_eq!((&messages[1].body["requestId"], &messages[1].body["status"][0]["mediaSessionId"]), (&json!(8), &json!(2)));
        // Der alte Sender meldet noch einen Fehler: Der neue bleibt davon unberührt.
        r.report(&Report { epoch: old, state: SoundState::Failed, position: 0.0, duration: None, retrying: false });
        assert!(r.snapshot().now.is_some());
        // Ein Befehl an den alten Sender trifft nicht den neuen.
        acts(&mut r);
        say(&mut r, A, MEDIA, &session, json!({"type": "PAUSE", "requestId": 9, "mediaSessionId": 1}));
        assert_eq!(heard(&mut r, A)[0].body["type"], "INVALID_REQUEST");
        assert!(acts(&mut r).is_empty());
    }

    #[test]
    fn says_when_something_cannot_be_played() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, true);
        heard(&mut r, A);
        report(&mut r, SoundState::Failed, 0.0);
        let messages = heard(&mut r, A);
        assert_eq!(messages[0].body["status"][0]["idleReason"], "ERROR");
        assert_eq!((&messages[1].body["type"], &messages[1].body["requestId"]), (&json!("LOAD_FAILED"), &json!(7)));
        assert_eq!(r.snapshot().failed.as_deref(), Some("Echo der Zeit"));
    }

    #[test]
    fn never_opens_files_or_the_microphone() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        for url in ["file:///etc/passwd", "pulsesrc://", "", "/etc/passwd"] {
            say(&mut r, A, MEDIA, &session, json!({"type": "LOAD", "requestId": 7, "media": {"contentId": url, "streamType": "LIVE"}}));
            assert_eq!(heard(&mut r, A).pop().unwrap().body["type"], "LOAD_FAILED");
            assert!(acts(&mut r).is_empty());
        }
    }

    #[test]
    fn keeps_playing_when_the_phone_drops_out_and_comes_back() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, true);
        report(&mut r, PLAYING, 0.0);
        r.disconnect(A);
        acts(&mut r);
        r.connect(B);
        say(&mut r, B, CONNECTION, RECEIVER, json!({"type": "CONNECT"}));
        say(&mut r, B, CONTROL, RECEIVER, json!({"type": "GET_STATUS", "requestId": 1}));
        assert_eq!(heard(&mut r, B)[0].body["status"]["applications"][0]["sessionId"], json!(session));
        say(&mut r, B, CONNECTION, &session, json!({"type": "CONNECT"}));
        say(&mut r, B, MEDIA, &session, json!({"type": "GET_STATUS", "requestId": 2}));
        assert_eq!(heard(&mut r, B)[0].body["status"][0]["playerState"], "PLAYING");
        assert!(acts(&mut r).is_empty());
    }

    #[test]
    fn tells_every_phone() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        r.connect(B);
        assert_eq!(launch(&mut r, B), session);
        heard(&mut r, A);
        load(&mut r, A, &session, 7, true);
        assert_eq!(heard(&mut r, B)[0].body["status"][0]["mediaSessionId"], 1);
        say(&mut r, B, CONTROL, RECEIVER, json!({"type": "SET_VOLUME", "requestId": 3, "volume": {"level": 0.3}}));
        assert_eq!(heard(&mut r, A).pop().unwrap().body["status"]["volume"]["level"], 0.3);
        assert_eq!(acts(&mut r).pop(), Some(Action::Volume(0.3, false)));
        // Beendet eines den Player, erfahren es beide.
        say(&mut r, B, CONTROL, RECEIVER, json!({"type": "STOP", "requestId": 4, "sessionId": session}));
        let messages = heard(&mut r, A);
        assert!(messages.iter().any(|m| m.namespace == CONNECTION && m.from == session && m.body["type"] == "CLOSE"));
        assert_eq!(messages.last().unwrap().body["status"]["applications"], json!([]));
        assert_eq!(acts(&mut r), [Action::Stop]);
        // Wer die alte Sitzung noch anspricht, hört, dass es sie nicht mehr gibt.
        say(&mut r, A, MEDIA, &session, json!({"type": "GET_STATUS", "requestId": 5}));
        assert_eq!(heard(&mut r, A)[0].body["type"], "CLOSE");
        assert_ne!(launch(&mut r, A), session);
    }

    fn queue(r: &mut Receiver, session: &str, names: &[&str]) {
        let items: Vec<Value> = names
            .iter()
            .map(|n| json!({"media": {"contentId": format!("https://a.ch/{n}.mp3"), "streamType": "BUFFERED", "metadata": {"title": n}}}))
            .collect();
        say(
            r,
            A,
            MEDIA,
            session,
            json!({"type": "QUEUE_LOAD", "requestId": 7, "items": items, "startIndex": 0, "repeatMode": "REPEAT_OFF"}),
        );
    }

    fn playing(r: &Receiver) -> (String, bool, bool) {
        let now = r.snapshot().now.unwrap();
        (now.title, now.previous, now.next)
    }

    #[test]
    fn plays_a_queue_in_order() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        queue(&mut r, &session, &["a", "b", "c"]);
        let status = heard(&mut r, A)[0].body["status"][0].clone();
        assert_eq!((&status["items"].as_array().unwrap().len(), &status["supportedMediaCommands"]), (&2, &json!(15 | 64 | 8192)));
        assert_eq!(playing(&r), ("a".into(), false, true));
        report(&mut r, PLAYING, 1.0);
        heard(&mut r, A);
        report(&mut r, SoundState::Ended, 1800.0);
        // Dieselbe Nummer und kein IDLE dazwischen: Sonst räumt das Handy alles weg.
        let messages = heard(&mut r, A);
        let news = messages.iter().filter(|m| m.namespace == MEDIA).map(|m| &m.body["status"][0]).collect::<Vec<_>>();
        assert!(news.iter().all(|s| s["mediaSessionId"] == status["mediaSessionId"] && s["playerState"] == "BUFFERING"));
        assert_eq!(playing(&r), ("b".into(), true, true));
        r.command(Command::Next);
        assert_eq!(playing(&r), ("c".into(), true, false));
        r.command(Command::Next);
        assert_eq!(playing(&r).0, "c");
        report(&mut r, PLAYING, 60.0);
        acts(&mut r);
        r.command(Command::Previous);
        assert_eq!((playing(&r).0.as_str(), acts(&mut r)), ("c", vec![Action::Seek(0.0)]));
        r.command(Command::Previous);
        assert_eq!(playing(&r).0, "b");
        say(&mut r, A, MEDIA, &session, json!({"type": "QUEUE_UPDATE", "requestId": 8, "jump": 1}));
        assert_eq!(playing(&r).0, "c");
        report(&mut r, SoundState::Ended, 1800.0);
        assert_eq!(r.snapshot().now, None);
    }

    #[test]
    fn changes_a_queue_while_it_plays() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        queue(&mut r, &session, &["a", "b"]);
        heard(&mut r, A);
        let ask = |r: &mut Receiver, body: Value| {
            say(r, A, MEDIA, &session, body);
            heard(r, A)[0].body.clone()
        };
        let ids = |r: &mut Receiver| ask(r, json!({"type": "QUEUE_GET_ITEM_IDS", "requestId": 9}))["itemIds"].as_array().unwrap().clone();
        let old = ids(&mut r);
        let new = json!([{"media": {"contentId": "https://a.ch/x.mp3", "metadata": {"title": "x"}}}]);
        ask(&mut r, json!({"type": "QUEUE_INSERT", "requestId": 9, "items": new, "insertBefore": old[0]}));
        assert_eq!((playing(&r), ids(&mut r).len()), (("a".into(), true, true), 3));
        // Was gerade läuft, fällt weg: Das nächste rückt nach.
        ask(&mut r, json!({"type": "QUEUE_REMOVE", "requestId": 9, "itemIds": [old[0]]}));
        assert_eq!(playing(&r), ("b".into(), true, false));
        ask(&mut r, json!({"type": "QUEUE_UPDATE", "requestId": 9, "repeatMode": "REPEAT_ALL"}));
        r.command(Command::Next);
        assert_eq!(playing(&r).0, "x");
        heard(&mut r, A);
        let items = ask(&mut r, json!({"type": "QUEUE_GET_ITEMS", "requestId": 9, "itemIds": [old[1]]}));
        assert_eq!(items["items"][0]["media"]["metadata"]["title"], "b");
        let rest = ids(&mut r);
        ask(&mut r, json!({"type": "QUEUE_REMOVE", "requestId": 9, "itemIds": rest}));
        assert_eq!(r.snapshot().now, None);
    }

    #[test]
    fn skips_what_cannot_be_played() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        queue(&mut r, &session, &["a", "b"]);
        r.command(Command::Sleep(None));
        say(&mut r, A, MEDIA, &session, json!({"type": "QUEUE_UPDATE", "requestId": 9, "repeatMode": "REPEAT_ALL"}));
        heard(&mut r, A);
        report(&mut r, SoundState::Failed, 0.0);
        assert_eq!(playing(&r).0, "b");
        r.command(Command::Previous);
        report(&mut r, SoundState::Failed, 0.0);
        assert_eq!(playing(&r).0, "b");
        // Geht gar nichts, ist nach einer Runde Schluss, und das Handy erfährt es.
        report(&mut r, SoundState::Failed, 0.0);
        assert_eq!((r.snapshot().now, r.snapshot().failed.as_deref()), (None, Some("b")));
        assert_eq!(heard(&mut r, A).pop().unwrap().body["type"], "LOAD_FAILED");
        let items = json!([{"media": {"contentId": "file:///etc/passwd"}}, {"media": {"contentId": "https://a.ch/b.mp3"}}]);
        acts(&mut r);
        say(&mut r, A, MEDIA, &session, json!({"type": "QUEUE_LOAD", "requestId": 7, "items": items}));
        assert!(matches!(&acts(&mut r)[..], [Action::Load { url, .. }] if url == "https://a.ch/b.mp3"));
    }

    #[test]
    fn skips_backwards_too() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        queue(&mut r, &session, &["a", "kaputt", "c"]);
        r.command(Command::Next);
        report(&mut r, SoundState::Failed, 0.0);
        assert_eq!(playing(&r).0, "c");
        r.command(Command::Previous);
        report(&mut r, SoundState::Failed, 0.0);
        assert_eq!(playing(&r).0, "a");
    }

    #[test]
    fn falls_asleep_gently() {
        let mut r = receiver();
        let session = launch(&mut r, A);
        load(&mut r, A, &session, 7, false);
        report(&mut r, PLAYING, 100.0);
        acts(&mut r);
        r.command(Command::Sleep(Some(15)));
        r.pass(1.0);
        assert_eq!((r.snapshot().sleep, acts(&mut r)), (Some(15), vec![]));
        r.pass(870.0);
        assert_eq!(acts(&mut r), [Action::Fade(Some(29.0))]);
        // Doch noch wach: Der Ton kommt zurück.
        r.command(Command::Sleep(Some(1)));
        assert_eq!(acts(&mut r), [Action::Fade(None)]);
        heard(&mut r, A);
        r.pass(60.0);
        assert_eq!(acts(&mut r), [Action::Pause, Action::Fade(None)]);
        assert_eq!(heard(&mut r, A)[0].body["status"][0]["playerState"], "PAUSED");
        let after = r.snapshot();
        assert_eq!((after.sleep, after.slept, after.now.unwrap().position), (None, 1, 100.0));
    }

    #[test]
    fn starts_a_station_without_a_phone() {
        let mut r = receiver();
        let station = Station { url: "https://a.ch/srf".into(), title: "SRF 1".into(), ..Station::default() };
        r.command(Command::Start(station));
        assert!(matches!(&acts(&mut r)[..], [Action::Load { live: true, play: true, .. }]));
        assert_eq!(r.snapshot().now.unwrap().title, "SRF 1");
        // Ein Handy, das jetzt dazukommt, findet die laufende Sitzung.
        say(&mut r, A, CONTROL, RECEIVER, json!({"type": "GET_STATUS", "requestId": 1}));
        assert_eq!(heard(&mut r, A).pop().unwrap().body["status"]["applications"][0]["statusText"], "SRF 1");
    }

    #[test]
    fn answers_heartbeats_and_refuses_the_unknown() {
        let mut r = receiver();
        say(&mut r, A, HEARTBEAT, RECEIVER, json!({"type": "PING"}));
        assert_eq!(heard(&mut r, A)[0].body["type"], "PONG");
        say(&mut r, A, CONTROL, RECEIVER, json!({"type": "LAUNCH", "requestId": 2, "appId": "YouTube"}));
        assert_eq!(heard(&mut r, A)[0].body["type"], "LAUNCH_ERROR");
        say(&mut r, A, CONTROL, RECEIVER, json!({"type": "TANZEN", "requestId": 3}));
        assert_eq!(heard(&mut r, A)[0].body["type"], "INVALID_REQUEST");
        assert_eq!(r.feed(A, b"GET / HTTP/1.1\r\n\r\n"), Err(Broken));
    }

    #[test]
    fn follows_the_mixer_of_the_system() {
        let mut r = receiver();
        launch(&mut r, A);
        r.mixer(0.2, true);
        assert_eq!(heard(&mut r, A)[0].body["status"]["volume"]["level"], 0.2);
        // Wer am Regler zieht, will etwas hören.
        r.command(Command::Volume(0.6));
        assert_eq!(acts(&mut r), [Action::Volume(0.6, false)]);
    }
}
