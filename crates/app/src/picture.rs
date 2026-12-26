//! Holt das Bild einer Folge. Die Adresse kommt vom Handy, der Inhalt von irgendwoher: beides mit Grenzen.
use std::io::Cursor;
use std::time::Duration;

use cosmic::widget::image::Handle;
use image::{ImageReader, Limits};

const BYTES: u64 = 8 * 1024 * 1024;
const SIDE: u32 = 512;

pub async fn load(url: String) -> Option<Handle> {
    let made = tokio::task::spawn_blocking(move || fetch(&url).and_then(|bytes| shrink(&bytes))).await;
    made.ok()?.inspect_err(|e| tracing::info!("Bild: {e}")).ok()
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let request = ureq::get(url).config().timeout_global(Some(Duration::from_secs(15))).user_agent("EchoCast").build();
    let mut answer = request.call().map_err(|e| e.to_string())?;
    answer.body_mut().with_config().limit(BYTES).read_to_vec().map_err(|e| e.to_string())
}

/// Klein genug fürs Fenster: Manche Podcasts liefern 3000 Punkte breite Bilder.
fn shrink(bytes: &[u8]) -> Result<Handle, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(8000), Some(8000));
    reader.limits(limits);
    let small = reader.decode().map_err(|e| e.to_string())?.thumbnail(SIDE, SIDE).into_rgba8();
    Ok(Handle::from_rgba(small.width(), small.height(), small.into_raw()))
}
