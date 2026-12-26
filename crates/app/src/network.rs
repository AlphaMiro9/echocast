//! Das Heimnetz: welche Adresse der Laptop dort hat und ob die Firewall Handys hereinlässt.
use std::fmt;
use std::net::Ipv4Addr;
use std::path::Path;

use if_addrs::IfAddr;

use crate::device;

/// Legt mit Rechten des Verwalters die Regel an; nur das installierte Paket bringt ihn mit.
const HELPER: &str = "/usr/lib/echocast/freigabe";
/// Dort vermerkt der Helfer das freigegebene Netz. Die Regeln selbst darf nur root lesen.
const MARK: &str = "/var/lib/echocast/freigabe";
/// Nur im Flatpak: auf welchem System es läuft.
const HOST: &str = "/run/host/os-release";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub index: u32,
    pub address: Ipv4Addr,
    prefix: u8,
}

impl fmt::Display for Network {
    /// Das ganze Netz, etwa 192.168.1.0/24.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mask = u32::MAX.checked_shl(32 - u32::from(self.prefix)).unwrap_or(0);
        write!(f, "{}/{}", Ipv4Addr::from(u32::from(self.address) & mask), self.prefix)
    }
}

/// Sucht die Adresse an einer echten Netzwerkkarte: VPN, Docker und virtuelle Rechner sind nicht das Heimnetz.
pub fn find() -> Option<Network> {
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let mut found: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|card| Path::new("/sys/class/net").join(&card.name).join("device").exists())
        .filter_map(|card| {
            // Mehr als ein /16 gibt der Helfer nicht frei; das Handy ist trotzdem darin.
            let IfAddr::V4(v4) = &card.addr else { return None };
            let network = Network { index: card.index?, address: v4.ip, prefix: v4.prefixlen.max(16) };
            v4.ip.is_private().then(|| (metric(&routes, &card.name), network))
        })
        .collect();
    // Kabel und WLAN zugleich: Es gilt, was auch das System bevorzugt.
    found.sort_by_key(|(metric, network)| (*metric, network.index));
    found.into_iter().next().map(|(_, network)| network)
}

/// Rang der Karte für den Weg ins Internet; ohne solchen Weg zuletzt.
fn metric(routes: &str, card: &str) -> u32 {
    let columns = routes.lines().skip(1).map(|line| line.split_whitespace().collect::<Vec<_>>());
    let default = columns.filter(|c| c.len() > 6 && c[0] == card && c[1] == "00000000");
    default.filter_map(|c| c[6].parse().ok()).min().unwrap_or(u32::MAX)
}

/// Steht die Firewall im Weg, und wie wird sie geöffnet?
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Firewall {
    #[default]
    Open,
    /// Der Helfer aus dem Paket kann es.
    Button,
    /// Flatpak und AppImage haben keinen Helfer: Der Nutzer gibt den Befehl selbst ein.
    Command(String),
}

pub fn firewall(network: &Network, port: u16) -> Firewall {
    let name = network.to_string();
    let config = std::fs::read_to_string("/etc/ufw/ufw.conf").ok();
    if std::fs::read_to_string(MARK).is_ok_and(|text| text.trim() == name) {
        Firewall::Open
    } else if Path::new(HELPER).exists() {
        if config.is_some_and(|text| enabled(&text)) { Firewall::Button } else { Firewall::Open }
    } else if likely(config.as_deref(), &std::fs::read_to_string(HOST).unwrap_or_default()) && device::reached() != name {
        Firewall::Command(format!("sudo ufw allow proto tcp from {name} to any port {port} comment EchoCast"))
    } else {
        Firewall::Open
    }
}

/// Aus dem Flatpak ist die Einstellung der Firewall nicht zu sehen. Dann zählt, ob das System überhaupt ufw mitbringt.
fn likely(config: Option<&str>, host: &str) -> bool {
    let ubuntu = |line: &str| (line.starts_with("ID=") || line.starts_with("ID_LIKE=")) && line.contains("ubuntu");
    config.map_or_else(|| host.lines().any(ubuntu), enabled)
}

fn enabled(config: &str) -> bool {
    config.lines().any(|line| line.trim().eq_ignore_ascii_case("ENABLED=yes"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shared {
    Done,
    /// Der Nutzer hat das Fenster für das Passwort geschlossen.
    Cancelled,
    Failed,
}

/// Fragt über Polkit nach dem Passwort und gibt nur dieses eine Netz frei. Das Passwort sieht EchoCast nie.
pub async fn share(network: Network) -> Shared {
    let run = tokio::process::Command::new("pkexec").arg(HELPER).arg("erlauben").arg(network.to_string()).output().await;
    match run {
        Ok(run) if run.status.success() => Shared::Done,
        Ok(run) if run.status.code() == Some(126) => Shared::Cancelled,
        Ok(run) => {
            tracing::warn!("Freigabe: {}", String::from_utf8_lossy(&run.stderr));
            Shared::Failed
        }
        Err(e) => {
            tracing::warn!("pkexec: {e}");
            Shared::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_whole_network() {
        let network = |address: [u8; 4], prefix| Network { index: 1, address: address.into(), prefix }.to_string();
        assert_eq!(network([192, 168, 1, 20], 24), "192.168.1.0/24");
        assert_eq!(network([10, 1, 200, 7], 17), "10.1.128.0/17");
        assert_eq!(network([10, 1, 2, 3], 32), "10.1.2.3/32");
    }

    #[test]
    fn prefers_what_the_system_prefers() {
        let routes = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
            wlan0\t00000000\t01B2A8C0\t0003\t0\t0\t600\t00000000\n\
            eth0\t00000000\t01B2A8C0\t0003\t0\t0\t100\t00000000\n\
            eth1\t00B2A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\n";
        assert_eq!([metric(routes, "wlan0"), metric(routes, "eth0"), metric(routes, "eth1")], [600, 100, u32::MAX]);
    }

    #[test]
    fn reads_whether_the_firewall_is_on() {
        assert!(enabled("# ENABLED=no\nENABLED=yes\nLOGLEVEL=low\n"));
        assert!(!enabled("# ENABLED=yes\nENABLED=no\n"));
    }

    #[test]
    fn guesses_the_firewall_only_when_it_cannot_look() {
        let pop = "NAME=\"Pop!_OS\"\nID=pop\nID_LIKE=\"ubuntu debian\"\n";
        assert!(likely(None, pop));
        assert!(!likely(Some("ENABLED=no"), pop));
        assert!(likely(Some("ENABLED=yes"), ""));
        assert!(!likely(None, "ID=fedora\nHOME_URL=https://ubuntu.example\n"));
        assert!(!likely(None, ""));
    }
}
