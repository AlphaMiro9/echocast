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
    Load { url: String, live: bool, position: f64, rate: f64, play: bool },
    Play,
    Pause,
    Stop,
    Seek(f64),
    Rate(f64),
    Volume(f64, bool),
}

/// Was am Laptop selbst gedrückt wird, im Fenster oder mit den Medientasten.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub now: Option<Now>,
    /// Titel dessen, was sich zuletzt nicht abspielen liess.
    pub failed: Option<String>,
    pub volume: f64,
    pub muted: bool,
}

struct Playing {
    now: Now,
    url: String,
    content_type: Value,
    metadata: Value,
    /// Wer den Ladeauftrag gab, bis der erste Ton kommt: Scheitert er, erfährt es dieses Handy.
    order: Option<(Client, String, u64)>,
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
    count: i64,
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
            count: 0,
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
        Snapshot { now: self.media.as_ref().map(|m| m.now.clone()), failed: self.failed.clone(), volume: self.volume, muted: self.muted }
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
                if self.session.is_none() {
                    self.sessions += 1;
                    self.session = Some(format!("{}-{}", self.seed, self.sessions));
                }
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
            "LOAD" => return self.load(client, &message.source, request, body),
            "SET_VOLUME" => {
                self.set_volume(&body["volume"]);
                self.tell_receiver();
            }
            "PLAY" | "PAUSE" | "SEEK" | "STOP" | "SET_PLAYBACK_RATE" => {
                let asked = body["mediaSessionId"].as_i64();
                let Some(media) = self.media.as_ref().filter(|m| asked.is_none_or(|id| id == m.now.id)) else {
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

    fn load(&mut self, client: Client, from: &str, request: u64, body: &Value) {
        let source = &body["media"];
        let url = source["contentUrl"].as_str().or(source["contentId"].as_str()).unwrap_or_default().to_owned();
        self.finish("INTERRUPTED");
        self.failed = None;
        let metadata = &source["metadata"];
        let text = |key: &str| tidy(metadata[key].as_str().unwrap_or_default());
        let title = match text("title") {
            title if title.is_empty() => host(&url).to_owned(),
            title => title,
        };
        // Nur Adressen im Netz: GStreamer öffnet sonst auch Dateien und das Mikrofon dieses Laptops.
        if !url.starts_with("http://") && !url.starts_with("https://") || url.len() > 8192 {
            self.failed = Some(title);
            return self.load_failed(client, from, request);
        }
        let live = source["streamType"] == "LIVE";
        let position = if live { 0.0 } else { body["currentTime"].as_f64().unwrap_or(0.0).max(0.0) };
        let rate = if live { 1.0 } else { rate(body["playbackRate"].as_f64().unwrap_or(1.0)) };
        let play = body["autoplay"].as_bool().unwrap_or(true);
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
            },
            url: url.clone(),
            content_type: source["contentType"].clone(),
            // Geht an alle Handys zurück und muss dort in eine Nachricht passen.
            metadata: if metadata.to_string().len() < 16 * 1024 { metadata.clone() } else { json!({}) },
            order: Some((client, from.to_owned(), request)),
        });
        self.act(Action::Load { url, live, position, rate, play });
        let status = self.media_status(request);
        self.send(client, MEDIA, &self.transport(), from, &status);
        self.tell_media();
        self.tell_receiver();
    }

    fn load_failed(&mut self, client: Client, to: &str, request: u64) {
        self.send(client, MEDIA, &self.transport(), to, &json!({"type": "LOAD_FAILED", "requestId": request}));
    }

    /// Beendet, was läuft, und sagt allen, warum.
    fn finish(&mut self, reason: &str) {
        let Some(media) = self.media.take() else { return };
        // Nach dem Ende hat der Ton schon selbst aufgehört, ein weiterer Auftrag schadet aber nicht.
        self.act(Action::Stop);
        let status = json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [{
            "mediaSessionId": media.now.id,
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
        let list = match &self.media {
            None => json!([]),
            Some(Playing { now, url, content_type, metadata, .. }) => json!([{
                "mediaSessionId": now.id,
                "playerState": match now.phase {
                    Phase::Loading => "BUFFERING",
                    Phase::Playing => "PLAYING",
                    Phase::Paused => "PAUSED",
                },
                "currentTime": now.position,
                "playbackRate": now.rate,
                // Pause 1, Springen 2, Lautstärke 4, Stumm 8, Tempo 8192.
                "supportedMediaCommands": if now.live { 1 | 4 | 8 } else { 1 | 2 | 4 | 8 | 8192 },
                "volume": self.volume(),
                "media": {
                    "contentId": url,
                    "contentUrl": url,
                    "contentType": content_type,
                    "streamType": if now.live { "LIVE" } else { "BUFFERED" },
                    "metadata": metadata,
                    "duration": now.duration,
                },
            }]),
        };
        json!({"type": "MEDIA_STATUS", "requestId": request, "status": list})
    }

    // --- Vom Laptop: Tasten im Fenster und Neuigkeiten vom Ton

    pub fn command(&mut self, command: Command) {
        match command {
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
        match command {
            Command::Volume(_) | Command::Mute(_) => self.tell_receiver(),
            _ => self.tell_media(),
        }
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
            SoundState::Ended => return self.finish("FINISHED"),
            SoundState::Failed => {
                self.failed = Some(media.now.title.clone());
                return self.finish("ERROR");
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
