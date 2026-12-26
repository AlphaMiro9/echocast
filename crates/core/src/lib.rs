//! Der Kern von EchoCast: das Cast-Gespräch als Empfänger, der Ton und der Dienst, der beides verbindet. Hier steht
//! nichts über Fenster, Avahi oder Firewall, damit später auch andere Systeme damit laufen.
mod cast;
mod envelope;
mod server;
mod sound;

pub use cast::{Command, Now, Phase, Snapshot, Station};
pub use server::{Identity, Problem, Remote, Service, View};
