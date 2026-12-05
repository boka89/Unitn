//! Checks the online catalogs against their live APIs: popular list,
//! an album's songs, a search, and a decoded song.
//!
//!     cargo run -p unitn-core --example catalog_check
//!     JAMENDO_CLIENT_ID=... cargo run -p unitn-core --example catalog_check
//!
//! Audius needs no key; Jamendo is checked when JAMENDO_CLIENT_ID is set.
//! UNITN_SAVE_CATALOGS=<file> writes the working configurations (CI uses it
//! for the screenshots).

use unitn_core::audio::check_source;
use unitn_core::catalogs;
use unitn_core::servers::{self, ServerConfig, ServerKind};

fn run(kind: ServerKind, key: &str) -> anyhow::Result<(ServerConfig, String)> {
    let cfg = servers::connect(kind, "", "", key)?;
    let popular = servers::albums(&cfg)?;
    println!("{}: {} cards on the start page", kind.label(), popular.len());
    for a in popular.iter().take(6) {
        println!("  {} — {} ({}) cover: {}", a.artist, a.title, a.year, a.image_url.is_some());
    }
    let list = popular.first().ok_or_else(|| anyhow::anyhow!("nothing popular"))?;
    let songs = servers::album_tracks(&cfg, list)?;
    println!("  \"{}\": {} songs", list.title, songs.len());
    let album = popular.iter().find(|a| !a.id.starts_with('@')).ok_or_else(|| anyhow::anyhow!("no albums"))?;
    if let Some(url) = &album.image_url {
        println!("  cover of \"{}\": {} bytes", album.title, servers::fetch_image(url)?.len());
    }
    let tracks = servers::album_tracks(&cfg, album)?;
    println!("  album \"{}\" by {}: {} songs", album.title, album.artist, tracks.len());
    for t in tracks.iter().take(4) {
        println!("    {}. {} — {} ({} s)", t.track_no, t.artist, t.title, t.duration_ms / 1000);
    }
    let found = catalogs::search(&cfg, "ambient")?;
    println!("  search \"ambient\": {} cards (first: {:?})", found.len(), found.first().map(|a| &a.title));
    let song = tracks.first().or(songs.first()).ok_or_else(|| anyhow::anyhow!("no songs"))?;
    let info = check_source(&song.source(), 3.0)?;
    Ok((cfg, format!("{} — {}: {info}", song.artist, song.title)))
}

fn main() {
    let mut failed = false;
    let mut working = Vec::new();
    let mut checks = vec![(ServerKind::Audius, String::new())];
    match std::env::var("JAMENDO_CLIENT_ID") {
        Ok(id) if !id.trim().is_empty() => checks.insert(0, (ServerKind::Jamendo, id)),
        _ => println!("RESULT Jamendo: SKIPPED (no JAMENDO_CLIENT_ID)"),
    }
    for (kind, key) in checks {
        match run(kind, &key) {
            Ok((cfg, info)) => {
                println!("RESULT {}: OK ({info})", kind.label());
                working.push(cfg);
            }
            Err(e) => {
                println!("RESULT {}: FAILED: {e:#}", kind.label());
                failed = true;
            }
        }
    }
    if let Ok(file) = std::env::var("UNITN_SAVE_CATALOGS") {
        let _ = std::fs::write(file, serde_json::to_string(&working).unwrap_or_default());
    }
    if failed {
        std::process::exit(1);
    }
}
