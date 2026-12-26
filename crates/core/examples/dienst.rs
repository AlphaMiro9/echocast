//! Der Dienst ohne Fenster, zum Ausprobieren: cargo run -p echocast-core --example dienst -- 8010
//! Zeilen auf der Eingabe wirken wie Knöpfe im Fenster: weiter, zurueck, schlaf MINUTEN.
use echocast_core::{Command, Identity, Service};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(8009);
    let service = Service::start(&Identity::generate().unwrap(), port).unwrap();
    let mut view = service.view();
    let remote = service.remote();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            match line.split_whitespace().collect::<Vec<_>>()[..] {
                ["weiter"] => remote.send(Command::Next),
                ["zurueck"] => remote.send(Command::Previous),
                ["schlaf", minutes] => remote.send(Command::Sleep(minutes.parse().ok())),
                _ => eprintln!("Unbekannt: {line}"),
            }
        }
    });
    let start = std::time::Instant::now();
    while view.changed().await.is_ok() {
        println!("{:6.2} {:?}", start.elapsed().as_secs_f32(), *view.borrow_and_update());
    }
}
