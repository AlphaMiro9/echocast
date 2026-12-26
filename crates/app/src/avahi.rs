//! Macht den Laptop im WLAN als Chromecast sichtbar, über den Dienst Avahi, der auf jedem Linux-Desktop läuft.
use std::time::Duration;

use tokio::sync::watch;
use zbus::Connection;
use zbus::OwnedObjectPath;

use crate::network::{self, Network};

/// So oft schauen wir nach, ob das Netz gewechselt hat oder Avahi neu gestartet wurde.
const LOOK: Duration = Duration::from_secs(3);
const IPV4: i32 = 0;
/// Die Adresse gehört auch dem Rechnernamen; die Rückwärtssuche bleibt bei ihm.
const NO_REVERSE: u32 = 16;
/// Avahi: Der Eintrag wird geprüft oder steht.
const FINE: std::ops::RangeInclusive<i32> = 0..=2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    #[default]
    Unknown,
    Visible(Network),
    NoNetwork,
    /// Das Netz ist da, aber Avahi antwortet nicht.
    NoAvahi(Network),
}

#[zbus::proxy(interface = "org.freedesktop.Avahi.Server", default_service = "org.freedesktop.Avahi", default_path = "/")]
trait Server {
    fn entry_group_new(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(interface = "org.freedesktop.Avahi.EntryGroup", default_service = "org.freedesktop.Avahi")]
trait EntryGroup {
    fn add_address(&self, interface: i32, protocol: i32, flags: u32, name: &str, address: &str) -> zbus::Result<()>;
    #[allow(clippy::too_many_arguments)]
    fn add_service(
        &self,
        interface: i32,
        protocol: i32,
        flags: u32,
        name: &str,
        kind: &str,
        domain: &str,
        host: &str,
        port: u16,
        txt: &[Vec<u8>],
    ) -> zbus::Result<()>;
    fn commit(&self) -> zbus::Result<()>;
    fn free(&self) -> zbus::Result<()>;
    fn get_state(&self) -> zbus::Result<i32>;
}

/// Hält den Eintrag aktuell, solange [wanted] gilt. [id] unterscheidet uns von anderen Geräten im Netz.
pub async fn announce(
    mut name: watch::Receiver<String>,
    id: String,
    port: u16,
    mut wanted: watch::Receiver<bool>,
    tell: watch::Sender<Visibility>,
) {
    let mut bus = None;
    let mut entry: Option<(Network, String, EntryGroupProxy<'static>)> = None;
    loop {
        let network = network::find();
        let called = name.borrow_and_update().clone();
        let stands = match &entry {
            Some((at, known, group)) => {
                *wanted.borrow()
                    && *known == called
                    && Some(at) == network.as_ref()
                    && group.get_state().await.is_ok_and(|state| FINE.contains(&state))
            }
            None => false,
        };
        if !stands {
            if let Some((_, _, group)) = entry.take() {
                let _ = group.free().await;
            }
            let state = match network {
                None => Visibility::NoNetwork,
                Some(_) if !*wanted.borrow() => Visibility::Unknown,
                Some(network) => match register(&mut bus, &network, &called, &id, port).await {
                    Ok(group) => {
                        tracing::info!("Sichtbar als «{called}» auf {}", network.address);
                        entry = Some((network.clone(), called, group));
                        Visibility::Visible(network)
                    }
                    Err(e) => {
                        tracing::warn!("Avahi: {e}");
                        bus = None;
                        Visibility::NoAvahi(network)
                    }
                },
            };
            tell.send_if_modified(|old| std::mem::replace(old, state.clone()) != state);
        }
        tokio::select! {
            () = tokio::time::sleep(LOOK) => {}
            changed = name.changed() => if changed.is_err() { return },
            changed = wanted.changed() => if changed.is_err() { return },
        }
    }
}

async fn register(
    bus: &mut Option<Connection>,
    network: &Network,
    name: &str,
    id: &str,
    port: u16,
) -> zbus::Result<EntryGroupProxy<'static>> {
    let bus = match bus {
        Some(bus) => bus,
        None => bus.insert(Connection::system().await?),
    };
    let path = ServerProxy::new(bus).await?.entry_group_new().await?;
    let group = EntryGroupProxy::builder(bus).path(path).build().await?;
    let card = network.index as i32;
    // Ein eigener Name nur mit IPv4: Unter dem Rechnernamen fände das Handy auch IPv6, und dort hört niemand zu.
    let host = format!("echocast-{}.local", &id[..8]);
    group.add_address(card, IPV4, NO_REVERSE, &host, &network.address.to_string()).await?;
    let kind = "_googlecast._tcp";
    group.add_service(card, IPV4, 0, &format!("EchoCast-{id}"), kind, "", &host, port, &txt(name, id)).await?;
    group.commit().await?;
    Ok(group)
}

/// Was ein Chromecast über sich verrät: Kennung, Name, Modell und dass er nur Ton kann (ca=4).
fn txt(name: &str, id: &str) -> Vec<Vec<u8>> {
    let fields = [("id", id), ("fn", name), ("md", "EchoCast"), ("ve", "05"), ("ca", "4"), ("st", "0"), ("rs", "")];
    // Länger darf ein Eintrag nicht sein.
    fields.iter().map(|(key, value)| format!("{key}={value}").into_bytes().into_iter().take(255).collect()).collect()
}
