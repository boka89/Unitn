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
    // Downloads: only songs whose artist allows them. Look through the
    // popular songs and a few searches for one, download it, play the file.
    let mut pool = songs.clone();
    pool.extend(tracks.iter().cloned());
    for q in ["ambient", "free download", "creative commons", "piano"] {
        if pool.iter().any(|t| t.download_url.is_some()) {
            break;
        }
        pool.extend(servers::search_tracks(&cfg, q).unwrap_or_default());
    }
    let allowed = pool.iter().filter(|t| t.download_url.is_some()).count();
    println!("  downloadable: {allowed} of {} songs looked at", pool.len());
    let download = match pool.iter().find(|t| t.download_url.is_some()) {
        Some(t) => {
            let dir = std::env::temp_dir().join(format!("unitn-downloads-{}", kind.label()));
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let url = unitn_core::downloads::source(t).unwrap_or_default();
            let (file, bytes) = unitn_core::downloads::download(&url, &dir, &dir, t, t.stream_ext.as_deref(), &cancel, |_| {})?;
            let played = check_source(&unitn_core::audio::Source::File(file.clone()), 3.0)?;
            println!("  downloaded \"{}\": {} ({bytes} bytes), plays: {played}", t.title, file.display());
            let cover = unitn_core::downloads::save_cover(&dir, t);
            println!("  cover: {:?} (from {:?})", cover, t.art_url.as_deref().and_then(|u| u.lines().next()));
            let again = unitn_core::catalogs::cover_url(&cfg, &t.path).ok().flatten().is_some();
            format!("downloaded \"{}\", {bytes} bytes, cover {}, cover lookup {}", t.title,
                if cover.is_some() { "saved" } else { "MISSING" }, if again { "ok" } else { "MISSING" })
        }
        None => "no downloadable song found".to_string(),
    };
    Ok((cfg, format!("{} — {}: {info}; {download}", song.artist, song.title)))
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
