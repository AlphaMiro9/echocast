//! Woran Handys diesen Laptop wiedererkennen: Kennung und Zertifikat, einmal erzeugt und dann behalten.
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use echocast_core::{Identity, Station};

/// Länger zeigen die Handys Namen nicht an.
const NAME: usize = 40;
/// So viele Sender passen ins Fenster, ohne zu erschlagen.
const STATIONS: usize = 5;

pub struct Device {
    pub id: String,
    pub name: String,
    pub identity: Identity,
}

impl Device {
    pub fn load() -> Result<Self, String> {
        let folder = folder();
        let id = fs::read_to_string(folder.join("id")).ok().filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        let id = match id {
            Some(id) => id,
            None => {
                let new = fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|e| e.to_string())?.trim().replace('-', "");
                keep(&folder, "id", &new);
                new
            }
        };
        let read = |name| fs::read_to_string(folder.join(name)).ok();
        let old = read("certificate.pem").zip(read("key.pem")).map(|(certificate, key)| Identity { certificate, key });
        let identity = match old.filter(Identity::valid) {
            Some(identity) => identity,
            None => {
                let new = Identity::generate()?;
                keep(&folder, "certificate.pem", &new.certificate);
                keep(&folder, "key.pem", &new.key);
                new
            }
        };
        Ok(Device { id, name: name(&read("name").unwrap_or_default()), identity })
    }
}

/// Der selbst gewählte Name, sonst der des Laptops.
fn name(wish: &str) -> String {
    let wish: String = wish.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME).collect();
    if wish.is_empty() { format!("EchoCast ({})", host()) } else { wish }
}

/// Merkt sich einen neuen Namen und sagt, wie das Gerät jetzt heisst; ein leerer holt den ursprünglichen zurück.
pub fn rename(wish: &str) -> String {
    let name = name(wish);
    keep(&folder(), "name", if wish.trim().is_empty() { "" } else { &name });
    name
}

/// Die zuletzt gehörten Sender. Sie bleiben auf diesem Laptop.
pub fn stations() -> Vec<Station> {
    let text = fs::read_to_string(folder().join("stations.json")).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn keep_stations(stations: &[Station]) {
    match serde_json::to_string(stations) {
        Ok(text) => keep(&folder(), "stations.json", &text),
        Err(e) => tracing::warn!("Zuletzt gehört: {e}"),
    }
}

/// Das Netz, in dem zuletzt ein Handy durchkam. Dort braucht es keinen Hinweis auf die Firewall mehr.
pub fn reached() -> String {
    fs::read_to_string(folder().join("netz")).unwrap_or_default()
}

pub fn keep_reached(network: &str) {
    keep(&folder(), "netz", network);
}

/// Setzt den Sender zuoberst; false, wenn er dort schon steht.
pub fn remember(stations: &mut Vec<Station>, new: Station) -> bool {
    if stations.first() == Some(&new) {
        return false;
    }
    stations.retain(|old| old.url != new.url);
    stations.insert(0, new);
    stations.truncate(STATIONS);
    true
}

fn folder() -> PathBuf {
    let set = |key| std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")));
    data.unwrap_or_else(std::env::temp_dir).join("echocast")
}

/// Klappt das Speichern nicht, läuft alles trotzdem; nur gilt der Laptop beim nächsten Mal als neues Gerät.
fn keep(folder: &Path, name: &str, text: &str) {
    let write = || {
        fs::create_dir_all(folder)?;
        let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(folder.join(name))?;
        file.write_all(text.as_bytes())
    };
    if let Err(e) = write() {
        tracing::warn!("{}: {e}", folder.join(name).display());
    }
}

/// Der schöne Name aus den Einstellungen des Systems, sonst der technische.
fn host() -> String {
    let pretty = fs::read_to_string("/etc/machine-info").ok().and_then(|text| {
        let value = text.lines().find_map(|line| line.strip_prefix("PRETTY_HOSTNAME="))?.trim_matches(['"', '\'']).to_owned();
        Some(value).filter(|v| !v.is_empty())
    });
    pretty.or_else(|| fs::read_to_string("/proc/sys/kernel/hostname").ok()).map_or_else(|| "Laptop".into(), |name| name.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_last_stations() {
        let station = |url: &str, title: &str| Station { url: url.into(), title: title.into(), ..Station::default() };
        let mut list = Vec::new();
        for n in 0..7 {
            assert!(remember(&mut list, station(&n.to_string(), "alt")));
        }
        assert!(remember(&mut list, station("4", "neu")));
        assert!(!remember(&mut list, station("4", "neu")));
        assert_eq!(list.iter().map(|s| s.url.as_str()).collect::<Vec<_>>(), ["4", "6", "5", "3", "2"]);
        assert_eq!(list[0].title, "neu");
    }

    #[test]
    fn takes_a_name_of_its_own() {
        assert_eq!(name("  Küche \n unten "), "Küche unten");
        assert!(name("  ").starts_with("EchoCast ("));
        assert_eq!(name(&"ü".repeat(99)).chars().count(), NAME);
    }
}
