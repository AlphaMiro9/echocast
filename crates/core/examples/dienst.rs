//! Der Dienst ohne Fenster, zum Ausprobieren: cargo run -p echocast-core --example dienst -- 8010
use echocast_core::{Identity, Service};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(8009);
    let service = Service::start(&Identity::generate().unwrap(), port).unwrap();
    let mut view = service.view();
    let start = std::time::Instant::now();
    while view.changed().await.is_ok() {
        println!("{:6.2} {:?}", start.elapsed().as_secs_f32(), *view.borrow_and_update());
    }
}
