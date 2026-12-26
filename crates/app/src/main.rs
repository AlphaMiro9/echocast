//! EchoCast macht den Laptop zum Lautsprecher fürs Handy. Hier beginnt alles: Gerät vorbereiten, Fenster öffnen.
mod avahi;
mod bluetooth;
mod device;
mod mpris;
mod network;
mod picture;
mod texts;
mod window;

const APP_ID: &str = "ch.swissecho.EchoCast";

fn main() -> cosmic::iced::Result {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,echocast=info,echocast_core=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let running = window::Running::default();
    let result = window::open(running.clone());
    // Erst wenn das Fenster zu ist: den Handys Bescheid sagen.
    running.close();
    result
}
