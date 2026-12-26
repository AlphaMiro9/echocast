//! Der Dienst: nimmt Handys über TLS an und verbindet Gespräch und Ton. Läuft in eigenen Fäden, unabhängig vom Fenster.
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::time::{interval, timeout};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::cast::{Client, Command, Receiver, Report, Snapshot, SoundState};
use crate::sound::{self, News};

const BEAT: Duration = Duration::from_secs(5);
/// Ein Handy antwortet auf jeden Herzschlag; bleibt es länger still, ist es weg.
const SILENCE: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_secs(10);
/// Mehr Handys hat kein Haushalt gleichzeitig in der Hand.
const GUESTS: usize = 16;

/// Das selbst ausgestellte Zertifikat, als PEM zum Aufbewahren.
#[derive(Clone)]
pub struct Identity {
    pub certificate: String,
    pub key: String,
}

impl Identity {
    pub fn generate() -> Result<Self, String> {
        let made = rcgen::generate_simple_self_signed(["echocast.local".to_owned()]).map_err(|e| e.to_string())?;
        Ok(Identity { certificate: made.cert.pem(), key: made.signing_key.serialize_pem() })
    }

    fn acceptor(&self) -> Result<TlsAcceptor, String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let certificate = CertificateDer::from_pem_slice(self.certificate.as_bytes()).map_err(|e| text(&e))?;
        let key = PrivateKeyDer::from_pem_slice(self.key.as_bytes()).map_err(|e| text(&e))?;
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .and_then(|b| b.with_no_client_auth().with_single_cert(vec![certificate], key))
            .map_err(|e| text(&e))?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }

    /// Lässt sich dieses Paar noch gebrauchen?
    pub fn valid(&self) -> bool {
        self.acceptor().is_ok()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// Ein anderes Programm belegt den Anschluss.
    Port,
    /// GStreamer fehlt oder ist unvollständig.
    Sound(String),
}

/// Alles, was die Oberfläche wissen muss.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub cast: Snapshot,
    /// Verbundene Handys.
    pub guests: usize,
    pub problem: Option<Problem>,
}

enum Event {
    Connected(Client, mpsc::Sender<Vec<u8>>),
    Bytes(Client, Vec<u8>),
    Beat(Client),
    Gone(Client),
    Command(Command),
    Port(bool),
    Close(oneshot::Sender<()>),
}

pub struct Service {
    runtime: tokio::runtime::Runtime,
    events: mpsc::UnboundedSender<Event>,
    view: watch::Receiver<View>,
}

/// Nimmt Befehle vom Fenster und von den Medientasten entgegen.
#[derive(Clone)]
pub struct Remote(mpsc::UnboundedSender<Event>);

impl Remote {
    pub fn send(&self, command: Command) {
        let _ = self.0.send(Event::Command(command));
    }
}

impl Service {
    pub fn start(identity: &Identity, port: u16) -> Result<Self, String> {
        let acceptor = identity.acceptor()?;
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?;
        let (events, inbox) = mpsc::unbounded_channel();
        let (publish, view) = watch::channel(View::default());
        runtime.spawn(hub(inbox, publish));
        runtime.spawn(listen(port, acceptor, events.clone()));
        Ok(Service { runtime, events, view })
    }

    pub fn view(&self) -> watch::Receiver<View> {
        self.view.clone()
    }

    pub fn remote(&self) -> Remote {
        Remote(self.events.clone())
    }

    /// Lässt etwas mitlaufen, solange es den Dienst gibt.
    pub fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(work);
    }

    /// Verabschiedet sich von den Handys, damit sie nicht erst lange nach uns suchen.
    pub fn close(self) {
        let (done, wait) = oneshot::channel();
        let _ = self.events.send(Event::Close(done));
        self.runtime.block_on(async {
            let _ = timeout(Duration::from_secs(1), wait).await;
            // Die letzten Bytes sollen noch hinaus.
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        self.runtime.shutdown_background();
    }
}

async fn hub(mut inbox: mpsc::UnboundedReceiver<Event>, publish: watch::Sender<View>) {
    // Die Sekunde des Starts genügt, damit niemand eine Sitzung von vorhin für diese hält.
    let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut receiver = Receiver::new(format!("echocast-{start}"));
    let mut lines = std::collections::BTreeMap::new();
    let (tell, mut news) = mpsc::unbounded_channel();
    let (sound, silent) = match sound::start(tell.clone()) {
        Ok(sound) => (Some(sound), None),
        Err(why) => {
            tracing::error!("Kein Ton: {why}");
            (None, Some(Problem::Sound(why)))
        }
    };
    let mut port = true;
    let mut closing = None;
    let mut second = interval(Duration::from_secs(1));
    second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last = tokio::time::Instant::now();
    loop {
        if !receiver.sleeping() {
            last = tokio::time::Instant::now();
        }
        tokio::select! {
            _ = second.tick(), if receiver.sleeping() => {
                receiver.pass(last.elapsed().as_secs_f64());
                last = tokio::time::Instant::now();
            }
            event = inbox.recv() => match event {
                Some(Event::Connected(client, line)) => {
                    receiver.connect(client);
                    lines.insert(client, line);
                }
                Some(Event::Bytes(client, bytes)) => {
                    if receiver.feed(client, &bytes).is_err() {
                        tracing::info!("Handy {client}: kein Cast-Gespräch");
                        receiver.disconnect(client);
                        lines.remove(&client);
                    }
                }
                Some(Event::Beat(client)) => receiver.ping(client),
                Some(Event::Gone(client)) => {
                    receiver.disconnect(client);
                    lines.remove(&client);
                }
                Some(Event::Command(command)) => receiver.command(command),
                Some(Event::Port(free)) => port = free,
                Some(Event::Close(done)) => {
                    receiver.close();
                    closing = Some(done);
                }
                None => return,
            },
            Some(news) = news.recv() => match news {
                News::Report(report) => receiver.report(&report),
                News::Mixer(level, muted) => receiver.mixer(level, muted),
            },
        }
        for (epoch, action) in receiver.actions() {
            tracing::debug!("Ton: {action:?}");
            match &sound {
                Some(sound) => {
                    let _ = sound.send((epoch, action));
                }
                None => {
                    let failed = Report { epoch, state: SoundState::Failed, position: 0.0, duration: None, retrying: false };
                    let _ = tell.send(News::Report(failed));
                }
            }
        }
        lines.retain(|client, line| {
            let out = receiver.output(*client);
            // Wer so lange nichts abholt, ist weg; er kann sich neu verbinden.
            let there = out.is_empty() || line.try_send(out).is_ok();
            if !there {
                receiver.disconnect(*client);
            }
            there
        });
        if let Some(done) = closing.take() {
            let _ = done.send(());
            return;
        }
        let problem = silent.clone().or((!port).then_some(Problem::Port));
        let view = View { cast: receiver.snapshot(), guests: lines.len(), problem };
        publish.send_if_modified(|old| {
            let changed = *old != view;
            *old = view;
            changed
        });
    }
}

async fn listen(port: u16, acceptor: TlsAcceptor, events: mpsc::UnboundedSender<Event>) {
    // Nur IPv4: So reicht eine einzige Regel in der Firewall, und mehr spricht im Heimnetz niemand mit einem Chromecast.
    let listener = loop {
        match TcpListener::bind(("0.0.0.0", port)).await {
            Ok(listener) => break listener,
            Err(e) => {
                tracing::warn!("Anschluss {port}: {e}");
                let _ = events.send(Event::Port(false));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    };
    let _ = events.send(Event::Port(true));
    let guests = Arc::new(Semaphore::new(GUESTS));
    let mut next = 0;
    loop {
        let Ok(place) = guests.clone().acquire_owned().await else { return };
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                // Etwa zu viele offene Dateien: kurz warten statt den Prozessor zu verheizen.
                tracing::warn!("Annehmen: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        next += 1;
        let (client, acceptor, events) = (next, acceptor.clone(), events.clone());
        tokio::spawn(async move {
            if let Err(e) = talk(client, stream, acceptor, &events).await {
                tracing::info!("Handy {client}: {e}");
            }
            let _ = events.send(Event::Gone(client));
            drop(place);
        });
    }
}

async fn talk(client: Client, stream: TcpStream, acceptor: TlsAcceptor, events: &mpsc::UnboundedSender<Event>) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let stream = timeout(STEP, acceptor.accept(stream)).await??;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (line, mut out) = mpsc::channel::<Vec<u8>>(64);
    let _ = events.send(Event::Connected(client, line));
    let mut beat = interval(BEAT);
    let mut heard = tokio::time::Instant::now();
    let mut buffer = vec![0; 8192];
    loop {
        tokio::select! {
            count = reader.read(&mut buffer) => match count? {
                0 => return Ok(()),
                count => {
                    heard = tokio::time::Instant::now();
                    let _ = events.send(Event::Bytes(client, buffer[..count].to_vec()));
                }
            },
            bytes = out.recv() => match bytes {
                Some(bytes) => timeout(STEP, async { writer.write_all(&bytes).await?; writer.flush().await }).await??,
                None => {
                    let _ = timeout(STEP, writer.shutdown()).await;
                    return Ok(());
                }
            },
            _ = beat.tick() => {
                if heard.elapsed() > SILENCE {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                let _ = events.send(Event::Beat(client));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tokio_rustls::TlsConnector;
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    use super::*;
    use crate::envelope::{self, Message};

    async fn until(view: &mut watch::Receiver<View>, what: impl FnMut(&View) -> bool) {
        timeout(STEP, view.wait_for(what)).await.expect("zu spät").expect("Dienst beendet");
    }

    /// Meldet sich über TLS an und wartet auf den Stand des Geräts.
    async fn call(port: u16, identity: &Identity) -> (Value, tokio_rustls::client::TlsStream<TcpStream>) {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(identity.certificate.as_bytes()).unwrap()).unwrap();
        let provider = Arc::new(aws_lc_rs::default_provider());
        let config = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap();
        let connector = TlsConnector::from(Arc::new(config.with_root_certificates(roots).with_no_client_auth()));
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut stream = connector.connect("echocast.local".try_into().unwrap(), stream).await.unwrap();
        let mut bytes = Vec::new();
        for (service, body) in [("tp.connection", json!({"type": "CONNECT"})), ("receiver", json!({"type": "GET_STATUS", "requestId": 5}))]
        {
            let namespace = format!("urn:x-cast:com.google.cast.{service}");
            envelope::write(
                &mut bytes,
                &Message { source: "sender-0".into(), to: "receiver-0".into(), namespace, payload: body.to_string() },
            );
        }
        stream.write_all(&bytes).await.unwrap();
        let mut inbox = Vec::new();
        loop {
            stream.read_buf(&mut inbox).await.unwrap();
            while let Some(message) = envelope::read(&mut inbox).unwrap() {
                let body: Value = serde_json::from_str(&message.payload).unwrap();
                if body["requestId"] == 5 {
                    return (body, stream);
                }
            }
        }
    }

    #[test]
    fn waits_for_the_port_and_then_talks() {
        let identity = Identity::generate().unwrap();
        let taken = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let service = Service::start(&identity, port).unwrap();
        let mut view = service.view();
        let test = async {
            until(&mut view, |v| v.problem == Some(Problem::Port)).await;
            drop(taken);
            until(&mut view, |v| v.problem != Some(Problem::Port)).await;
            // Wer kein TLS spricht, stört die anderen nicht.
            let mut stranger = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            let (status, phone) = call(port, &identity).await;
            assert_eq!(status["type"], "RECEIVER_STATUS");
            until(&mut view, |v| v.guests == 1).await;
            phone
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut phone = runtime.block_on(test);
        service.close();
        // Beim Beenden erfährt es das Handy, statt lange nach uns zu suchen.
        let mut rest = Vec::new();
        let _ = runtime.block_on(phone.read_to_end(&mut rest));
        assert!(String::from_utf8_lossy(&rest).contains(r#""applications":[]"#));
    }
}
