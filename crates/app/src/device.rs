//! Woran Handys diesen Laptop wiedererkennen: Kennung und Zertifikat, einmal erzeugt und dann behalten.
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use echocast_core::Identity;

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
        Ok(Device { id, name: format!("EchoCast ({})", host()), identity })
    }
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
