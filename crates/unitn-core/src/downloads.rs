//! Songs downloaded for listening offline: songs from the user's music
//! servers (their original files) and online songs whose artist allows it.
//!
//! Files live in one folder as `<md5 of the song key>.<type>`, so a song is
//! found again from its key alone, without a database.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::model::Track;
use crate::util::md5_hex;

/// File types a downloaded song can have.
pub const TYPES: [&str; 7] = ["mp3", "flac", "m4a", "ogg", "opus", "wav", "aac"];

fn stem(key: &Path) -> String {
    md5_hex(key.to_string_lossy().as_bytes())
}

/// The downloaded file of the song with this key, if there is one.
pub fn file(dir: &Path, key: &Path) -> Option<PathBuf> {
    let stem = stem(key);
    TYPES.iter().map(|t| dir.join(format!("{stem}.{t}"))).find(|f| f.is_file())
}

/// Where to download a song from: online songs only with their artist's
/// permission (`download_url`), server songs from their stream, which is
/// the original file. Radio and podcasts are not songs to download here.
pub fn source(t: &Track) -> Option<String> {
    if let Some(url) = &t.download_url {
        return Some(url.clone());
    }
    let key = t.path.to_string_lossy();
    let server = ["jellyfin://", "plex://", "subsonic://"].iter().any(|s| key.starts_with(s));
    if server {
        t.stream_url.clone()
    } else {
        None
    }
}

/// How many songs are downloaded and how many bytes they take.
pub fn size(dir: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    entries
        .flatten()
        .filter(|e| is_song_file(&e.path()))
        .filter_map(|e| e.metadata().ok())
        .fold((0, 0), |(n, size), m| (n + 1, size + m.len()))
}

fn is_song_file(path: &Path) -> bool {
    path.extension().is_some_and(|x| TYPES.iter().any(|t| x == *t))
}

/// Deletes one downloaded song. True if there was one.
pub fn delete(dir: &Path, key: &Path) -> bool {
    file(dir, key).is_some_and(|f| std::fs::remove_file(f).is_ok())
}

/// Deletes every downloaded song; returns how many.
pub fn delete_all(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let n = entries.flatten().filter(|e| is_song_file(&e.path()) && std::fs::remove_file(e.path()).is_ok()).count();
    let _ = std::fs::remove_file(dir.join(INDEX));
    let _ = std::fs::remove_dir_all(dir.join(COVERS));
    n
}

/// The file type of audio data, from its first bytes.
pub fn sniff(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"fLaC") {
        Some("flac")
    } else if head.starts_with(b"OggS") {
        // Opus inside Ogg says so in its first packet.
        Some(if head.windows(8).any(|w| w == b"OpusHead") { "opus" } else { "ogg" })
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE") {
        Some("wav")
    } else if head.get(4..8) == Some(b"ftyp") {
        Some("m4a")
    } else if head.starts_with(b"ID3") || (head.len() > 1 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        // MP3 frames and ADTS AAC both start with a sync word; ADTS has
        // layer bits 00.
        if head.len() > 1 && head[0] == 0xFF && head[1] & 0x06 == 0 && !head.starts_with(b"ID3") {
            Some("aac")
        } else {
            Some("mp3")
        }
    } else {
        None
    }
}

/// Downloads a song into `dir` and returns the file and its size. Goes
/// through a `.part` file, so a cancelled or broken download never looks
/// finished; the file type comes from the data itself (`fallback_ext` if it
/// can't be told). `progress` gets the share done (0..1, or -1 when the
/// size is unknown); `cancel` stops it.
pub fn download(
    url: &str,
    dir: &Path,
    key: &Path,
    fallback_ext: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<(PathBuf, u64)> {
    let response = ureq::AgentBuilder::new()
        .user_agent(crate::USER_AGENT)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build()
        .get(url)
        .call()
        .map_err(|e| crate::servers::explain(e, "the song"))?;
    let total: Option<u64> = response.header("Content-Length").and_then(|v| v.parse().ok()).filter(|n| *n > 0);
    std::fs::create_dir_all(dir)?;
    let stem = stem(key);
    let part = dir.join(format!("{stem}.part"));
    let result = (|| -> Result<(u64, Vec<u8>)> {
        let mut out = std::fs::File::create(&part)?;
        let mut reader = response.into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let (mut done, mut reported) = (0u64, -1.0f32);
        let mut head = Vec::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if head.len() < 64 {
                head.extend_from_slice(&buf[..n.min(64 - head.len())]);
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            let share = total.map_or(-1.0, |t| (done as f32 / t as f32).min(1.0));
            if share < 0.0 || share - reported >= 0.02 {
                reported = share;
                progress(share);
            }
        }
        if let Some(t) = total {
            if done < t {
                bail!("the download stopped early ({done} of {t} bytes)");
            }
        }
        if done == 0 {
            bail!("the server sent an empty file");
        }
        out.sync_all()?;
        Ok((done, head))
    })();
    let (bytes, head) = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    let ext = sniff(&head)
        .or_else(|| fallback_ext.filter(|e| TYPES.contains(e)))
        .with_context(|| {
            let _ = std::fs::remove_file(&part);
            "the server didn't send audio"
        })?;
    // A different type left from before would be found first: remove it.
    let _ = delete(dir, key);
    let target = dir.join(format!("{stem}.{ext}"));
    std::fs::rename(&part, &target)?;
    Ok((target, bytes))
}

const INDEX: &str = "index.json";
const COVERS: &str = "covers";

/// Keeps a copy of a downloaded song's cover next to the downloads, so it
/// shows offline and after the picture cache is cleared: the cover file it
/// already has (server and library songs), or the online cover. Songs of an
/// album share one file. None if there is no cover.
pub fn save_cover(dir: &Path, t: &Track) -> Option<PathBuf> {
    let covers = dir.join(COVERS);
    let local = t.cover.as_ref().filter(|p| p.is_file());
    let source = match (local, &t.art_url) {
        (Some(p), _) => p.to_string_lossy().into_owned(),
        (None, Some(url)) => url.clone(),
        (None, None) => return None,
    };
    let stem = md5_hex(source.as_bytes());
    if let Some(existing) = ["jpg", "png", "webp"].iter().map(|x| covers.join(format!("{stem}.{x}"))).find(|p| p.is_file()) {
        return Some(existing);
    }
    let data = match local {
        Some(p) => std::fs::read(p).ok()?,
        None => crate::servers::fetch_image(t.art_url.as_deref()?).ok()?,
    };
    let ext = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if data.get(8..12) == Some(b"WEBP") {
        "webp"
    } else if data.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else {
        return None;
    };
    std::fs::create_dir_all(&covers).ok()?;
    let target = covers.join(format!("{stem}.{ext}"));
    std::fs::write(&target, &data).ok()?;
    Some(target)
}

/// Deletes saved covers no downloaded song uses any more.
fn prune_covers(dir: &Path, kept: &[Track]) {
    let used: std::collections::HashSet<&Path> = kept.iter().filter_map(|t| t.cover.as_deref()).collect();
    let Ok(entries) = std::fs::read_dir(dir.join(COVERS)) else { return };
    for e in entries.flatten() {
        if !used.contains(e.path().as_path()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The downloaded songs' details (newest first), so they can be listed and
/// played offline — also online songs, which aren't in the library.
pub fn load_index(dir: &Path) -> Vec<Track> {
    std::fs::read(dir.join(INDEX))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Track>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| file(dir, &t.path).is_some())
        .collect()
}

fn save_index(dir: &Path, tracks: &[Track]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{INDEX}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(tracks)?)?;
    std::fs::rename(tmp, dir.join(INDEX))?;
    Ok(())
}

/// Adds a just-downloaded song to the index (first). Addresses that carry a
/// server's access token are not kept: the file plays without them.
pub fn remember(dir: &Path, t: &Track) -> Result<()> {
    let mut t = t.clone();
    let key = t.path.to_string_lossy().into_owned();
    if ["jellyfin://", "plex://", "subsonic://"].iter().any(|s| key.starts_with(s)) {
        t.stream_url = None;
        t.download_url = None;
    }
    let mut all = load_index(dir);
    all.retain(|x| x.path != t.path);
    all.insert(0, t);
    save_index(dir, &all)
}

/// Gives an indexed song its saved cover (keeps the list's order).
pub fn set_cover(dir: &Path, key: &Path, cover: &Path) -> Result<()> {
    let mut all = load_index(dir);
    for t in all.iter_mut().filter(|t| t.path == key) {
        t.cover = Some(cover.to_path_buf());
    }
    save_index(dir, &all)
}

/// Removes songs from the index (after their files were deleted).
pub fn forget(dir: &Path, keys: &[&Path]) -> Result<()> {
    let mut all = load_index(dir);
    all.retain(|x| !keys.contains(&x.path.as_path()));
    prune_covers(dir, &all);
    save_index(dir, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_file_types() {
        assert_eq!(sniff(b"fLaC\0\0\0"), Some("flac"));
        assert_eq!(sniff(b"ID3\x04\0\0"), Some("mp3"));
        assert_eq!(sniff(&[0xFF, 0xFB, 0x90, 0x00]), Some("mp3"));
        assert_eq!(sniff(&[0xFF, 0xF1, 0x50, 0x80]), Some("aac"));
        assert_eq!(sniff(b"\0\0\0\x20ftypM4A "), Some("m4a"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), Some("wav"));
        assert_eq!(sniff(b"OggS\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x13OpusHead"), Some("opus"));
        assert_eq!(sniff(b"<html>"), None);
    }

    #[test]
    fn only_allowed_songs_have_a_source() {
        let mut t = Track { path: "plex://server/1".into(), stream_url: Some("https://p/file.flac?X-Plex-Token=t".into()), ..Default::default() };
        assert_eq!(source(&t).as_deref(), Some("https://p/file.flac?X-Plex-Token=t"));
        t.path = "audius://api.audius.co/v1/x".into();
        assert_eq!(source(&t), None, "online songs need their artist's permission");
        t.download_url = Some("https://api.audius.co/v1/tracks/x/download".into());
        assert_eq!(source(&t).as_deref(), Some("https://api.audius.co/v1/tracks/x/download"));
        let radio = Track { path: "https://radio/stream".into(), stream_url: Some("https://radio/stream".into()), ..Default::default() };
        assert_eq!(source(&radio), None);
    }

    #[test]
    fn files_are_found_by_key() {
        let dir = std::env::temp_dir().join(format!("unitn-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = Path::new("subsonic://host/abc");
        assert_eq!(file(&dir, key), None);
        std::fs::write(dir.join(format!("{}.flac", stem(key))), b"fLaC").unwrap();
        assert!(file(&dir, key).is_some());
        assert_eq!(size(&dir), (1, 4));
        let t = Track { path: key.into(), title: "Song".into(), stream_url: Some("https://h/x?token=secret".into()), ..Default::default() };
        let other = Track { path: "subsonic://host/gone".into(), ..Default::default() };
        remember(&dir, &other).unwrap();
        remember(&dir, &t).unwrap();
        let listed = load_index(&dir);
        assert_eq!(listed.len(), 1, "songs without a file are left out");
        assert_eq!(listed[0].title, "Song");
        assert_eq!(listed[0].stream_url, None, "no server tokens in the index");
        // Covers: copied from the song's own cover file, shared, pruned.
        let art = dir.join("art.png");
        std::fs::write(&art, [0x89, b'P', b'N', b'G', 0, 0]).unwrap();
        let with_cover = Track { cover: Some(art.clone()), ..t.clone() };
        let saved = save_cover(&dir, &with_cover).expect("cover saved");
        assert!(saved.starts_with(dir.join(COVERS)) && saved.extension().unwrap() == "png");
        assert_eq!(save_cover(&dir, &with_cover), Some(saved.clone()), "one file per cover");
        remember(&dir, &Track { cover: Some(saved.clone()), ..t.clone() }).unwrap();
        assert_eq!(load_index(&dir)[0].cover.as_ref(), Some(&saved));
        forget(&dir, &[key]).unwrap();
        assert!(!saved.exists(), "unused covers are deleted");
        assert!(load_index(&dir).is_empty());
        assert_eq!(delete_all(&dir), 1);
        assert_eq!(file(&dir, key), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
