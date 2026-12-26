//! Medientasten, Sperrbildschirm und die Anzeige in der Leiste (MPRIS). Dazu hält der Laptop sich wach, solange er spielt.
use std::collections::HashMap;

use echocast_core::{Command, Now, Phase, Remote, View};
use tokio::sync::watch;
use zbus::zvariant::{OwnedVariant, Variant};
use zbus::{Connection, ObjectPath, OwnedFd, interface};

use crate::APP_ID;

const NAME: &str = "org.mpris.MediaPlayer2.echocast";
const PATH: &str = "/org/mpris/MediaPlayer2";

struct Root;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}
    fn quit(&self) {}
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        "EchoCast"
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        APP_ID
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    view: watch::Receiver<View>,
    remote: Remote,
}

impl Player {
    fn now(&self) -> Option<Now> {
        self.view.borrow().cast.now.clone()
    }

    fn jump(&self, position: f64) {
        self.remote.send(Command::Seek(position));
    }
}

fn micros(seconds: f64) -> i64 {
    (seconds * 1e6) as i64
}

fn track(now: &Now) -> String {
    format!("/ch/swissecho/EchoCast/{}", now.id)
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.remote.send(Command::Next);
    }

    fn previous(&self) {
        self.remote.send(Command::Previous);
    }

    fn open_uri(&self, _uri: &str) {}

    fn play(&self) {
        self.remote.send(Command::Play);
    }

    fn pause(&self) {
        self.remote.send(Command::Pause);
    }

    fn play_pause(&self) {
        let paused = self.now().is_some_and(|n| n.phase == Phase::Paused);
        self.remote.send(if paused { Command::Play } else { Command::Pause });
    }

    fn stop(&self) {
        self.remote.send(Command::Stop);
    }

    fn seek(&self, offset: i64) {
        if let Some(now) = self.now() {
            self.jump((now.position + offset as f64 / 1e6).max(0.0));
        }
    }

    fn set_position(&self, id: ObjectPath<'_>, position: i64) {
        if self.now().is_some_and(|now| track(&now) == id.as_str()) {
            self.jump(position as f64 / 1e6);
        }
    }

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match self.now().map(|n| n.phase) {
            None => "Stopped",
            Some(Phase::Paused) => "Paused",
            Some(_) => "Playing",
        }
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let Some(now) = self.now() else { return HashMap::new() };
        let mut list: Vec<(&str, Variant<'_>)> = vec![("xesam:title", now.title.clone().into())];
        if let Ok(id) = ObjectPath::try_from(track(&now)) {
            list.push(("mpris:trackid", id.into()));
        }
        if !now.subtitle.is_empty() {
            list.push(("xesam:artist", vec![now.subtitle.clone()].into()));
        }
        if !now.image.is_empty() {
            list.push(("mpris:artUrl", now.image.clone().into()));
        }
        if let Some(length) = now.duration {
            list.push(("mpris:length", micros(length).into()));
        }
        list.into_iter().filter_map(|(key, value)| Some((key.to_owned(), value.try_to_owned().ok()?))).collect()
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.view.borrow().cast.volume
    }

    #[zbus(property)]
    fn set_volume(&self, level: f64) {
        self.remote.send(Command::Volume(level));
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.now().map_or(1.0, |n| n.rate)
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.now().map_or(0, |n| micros(n.position))
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.now().is_some_and(|n| n.next)
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.now().is_some_and(|n| n.previous)
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.now().is_some_and(|n| !n.live)
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

pub async fn serve(view: watch::Receiver<View>, remote: Remote) {
    // Ohne Sitzungsbus fehlen nur die Medientasten; spielen geht trotzdem.
    if let Err(e) = follow(view, remote).await {
        tracing::warn!("Medientasten: {e}");
    }
}

async fn follow(mut view: watch::Receiver<View>, remote: Remote) -> zbus::Result<()> {
    let player = Player { view: view.clone(), remote };
    let bus = zbus::connection::Builder::session().serve_at(PATH, Root).serve_at(PATH, player).build().await?;
    let player = bus.object_server().interface::<_, Player>(PATH).await?;
    let emit = player.signal_emitter();
    let mut before = view.borrow_and_update().cast.clone();
    let mut awake = None;
    while view.changed().await.is_ok() {
        let cast = view.borrow_and_update().cast.clone();
        let (old, new) = (before.now.as_ref(), cast.now.as_ref());
        // Nur wer etwas spielt, bekommt die Medientasten; sonst nähme EchoCast sie dem Musikprogramm weg.
        if old.is_none() && new.is_some() {
            bus.request_name(NAME).await?;
        }
        let iface = player.get().await;
        if old.map(|n| n.phase) != new.map(|n| n.phase) {
            iface.playback_status_changed(emit).await?;
        }
        if old.map(|n| (n.id, n.duration)) != new.map(|n| (n.id, n.duration)) {
            iface.metadata_changed(emit).await?;
            iface.can_seek_changed(emit).await?;
        }
        if old.map(|n| (n.previous, n.next)) != new.map(|n| (n.previous, n.next)) {
            iface.can_go_previous_changed(emit).await?;
            iface.can_go_next_changed(emit).await?;
        }
        if old.map(|n| n.rate) != new.map(|n| n.rate) {
            iface.rate_changed(emit).await?;
        }
        if before.volume != cast.volume {
            iface.volume_changed(emit).await?;
        }
        drop(iface);
        if old.is_some() && new.is_none() {
            bus.release_name(NAME).await?;
        }
        let playing = new.is_some_and(|n| n.phase != Phase::Paused);
        if !playing {
            awake = None;
        } else if awake.is_none() {
            awake = stay_awake().await.inspect_err(|e| tracing::info!("Wachhalten: {e}")).ok();
        }
        before = cast;
    }
    Ok(())
}

/// Solange der Rückgabewert lebt, geht der Laptop nicht von selbst schlafen. Bildschirm und Deckel bleiben, wie sie sind.
pub async fn stay_awake() -> zbus::Result<OwnedFd> {
    let bus = Connection::system().await?;
    let manager = "org.freedesktop.login1";
    let ask = ("sleep", "EchoCast", "Radio", "block");
    let answer = bus.call_method(Some(manager), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Inhibit", &ask).await?;
    answer.body().deserialize()
}
