//! Finding songs that are in the library more than once: the same title by
//! the same artist and about as long, whatever the album, the file format or
//! where it is (a folder on this computer, a music server).

use std::collections::HashMap;

use crate::artistinfo::fold;
use crate::model::Track;

/// Copies whose lengths differ by more than this are different versions.
const SAME_LENGTH_MS: u64 = 3_000;

/// Copies of one song. `best` is the copy with the highest quality.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub tracks: Vec<Track>,
    pub best: usize,
}

/// Groups of two or more copies, largest groups first, then by title.
/// `quality` scores a copy (higher is better; see [`quality`]).
pub fn find(tracks: &[Track], quality: impl Fn(&Track) -> f64) -> Vec<Group> {
    let mut by_song: HashMap<(String, String), Vec<&Track>> = HashMap::new();
    for t in tracks {
        let title = song_title(&t.title);
        if title.is_empty() {
            continue;
        }
        by_song.entry((main_artist(&t.artist), title)).or_default().push(t);
    }
    let mut groups = Vec::new();
    for (_, mut copies) in by_song {
        if copies.len() < 2 {
            continue;
        }
        // Same song, same length (a live or extended version is longer).
        copies.sort_by_key(|t| t.duration_ms);
        let mut run: Vec<&Track> = Vec::new();
        for t in copies {
            let fits = run.last().is_none_or(|last| {
                t.duration_ms == 0 || last.duration_ms == 0 || t.duration_ms - last.duration_ms <= SAME_LENGTH_MS
            });
            if !fits {
                push_group(&mut groups, std::mem::take(&mut run), &quality);
            }
            run.push(t);
        }
        push_group(&mut groups, run, &quality);
    }
    groups.sort_by(|a, b| {
        b.tracks.len().cmp(&a.tracks.len()).then_with(|| a.tracks[0].title.to_lowercase().cmp(&b.tracks[0].title.to_lowercase()))
    });
    groups
}

fn push_group(groups: &mut Vec<Group>, run: Vec<&Track>, quality: &impl Fn(&Track) -> f64) {
    if run.len() < 2 {
        return;
    }
    let tracks: Vec<Track> = run.into_iter().cloned().collect();
    let best = (0..tracks.len())
        .max_by(|&a, &b| quality(&tracks[a]).partial_cmp(&quality(&tracks[b])).unwrap_or(std::cmp::Ordering::Equal))
        .unwrap_or(0);
    groups.push(Group { tracks, best });
}

/// A copy's quality: lossless beats lossy, then the higher bitrate (kbps,
/// when known), and a file on this computer beats a server copy.
pub fn quality(t: &Track, bitrate_kbps: Option<u32>) -> f64 {
    let ext = format_of(t);
    let lossless = matches!(ext.as_str(), "flac" | "alac" | "wav" | "aiff" | "aif" | "ape" | "wv");
    let rate = bitrate_kbps.unwrap_or(match ext.as_str() {
        "opus" => 160,
        "ogg" | "m4a" | "aac" => 192,
        _ => 128,
    });
    (if lossless { 10_000.0 } else { 0.0 }) + f64::from(rate.min(9_000)) + if t.is_remote() { 0.0 } else { 0.5 }
}

/// The file type ("flac", "mp3"…), from the file name or the server.
pub fn format_of(t: &Track) -> String {
    t.stream_ext
        .clone()
        .or_else(|| if t.is_remote() { None } else { t.path.extension().map(|e| e.to_string_lossy().to_string()) })
        .unwrap_or_default()
        .to_lowercase()
}

/// The title to compare: folded, without "(Remastered 2011)", "[Bonus
/// Track]", "- 2009 Remaster" and the like. "(Live)" and "(Remix)" stay:
/// those are other recordings.
pub fn song_title(title: &str) -> String {
    let mut t = title.to_string();
    // Bracketed notes about the release, not the recording.
    loop {
        let lower = t.to_lowercase();
        let found = ['(', '['].iter().find_map(|open| {
            let close = if *open == '(' { ')' } else { ']' };
            let start = lower.rfind(*open)?;
            let end = lower[start..].find(close)? + start;
            release_note(&lower[start + 1..end]).then_some((start, end))
        });
        match found {
            Some((start, end)) => t.replace_range(start..=end, " "),
            None => break,
        }
    }
    // "Song - Remastered 2011", "Song - 2009 Remaster".
    if let Some(i) = t.to_lowercase().rfind(" - ") {
        if release_note(&t.to_lowercase()[i + 3..]) {
            t.truncate(i);
        }
    }
    fold(&t)
}

fn release_note(s: &str) -> bool {
    ["remaster", "deluxe", "bonus", "explicit", "album version", "clean", "digital"].iter().any(|w| s.contains(w))
}

/// The first artist ("A feat. B" and "A & B" → A), folded.
pub fn main_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    let cut = [" feat. ", " feat ", " ft. ", " featuring ", " & ", " and ", " x ", ", ", "; ", " / "]
        .iter()
        .filter_map(|sep| lower.find(sep))
        .min()
        .unwrap_or(artist.len());
    fold(&artist[..cut])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn t(path: &str, title: &str, artist: &str, secs: u64) -> Track {
        Track { path: PathBuf::from(path), title: title.into(), artist: artist.into(), duration_ms: secs * 1000, ..Default::default() }
    }

    #[test]
    fn titles_ignore_release_notes_but_not_versions() {
        assert_eq!(song_title("Yesterday (Remastered 2009)"), song_title("yesterday"));
        assert_eq!(song_title("Yesterday - 2009 Remaster"), song_title("Yesterday"));
        assert_eq!(song_title("Hello [Bonus Track]"), "hello");
        assert_ne!(song_title("Hello (Live)"), song_title("Hello"));
        assert_eq!(main_artist("Calvin Harris feat. Rihanna"), main_artist("calvin harris"));
        assert_eq!(main_artist("Céline Dion"), "celine dion");
    }

    #[test]
    fn finds_copies_of_the_same_song() {
        let tracks = vec![
            t("/a/Yesterday.mp3", "Yesterday", "The Beatles", 125),
            t("/b/Yesterday.flac", "Yesterday (Remastered 2009)", "Beatles", 126),
            t("/c/Yesterday live.mp3", "Yesterday", "The Beatles", 180), // longer: another version
            t("/d/Help.mp3", "Help!", "The Beatles", 140),
        ];
        let groups = find(&tracks, |t| quality(t, None));
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.tracks.len(), 2);
        assert_eq!(g.tracks[g.best].path, PathBuf::from("/b/Yesterday.flac"));
    }

    #[test]
    fn prefers_lossless_then_bitrate_then_local() {
        let mp3 = t("/a.mp3", "x", "y", 1);
        let flac = t("/a.flac", "x", "y", 1);
        assert!(quality(&flac, Some(900)) > quality(&mp3, Some(320)));
        assert!(quality(&mp3, Some(320)) > quality(&mp3, Some(128)));
        let mut remote = mp3.clone();
        remote.path = PathBuf::from("jellyfin://s/1");
        remote.stream_url = Some("http://x".into());
        remote.stream_ext = Some("mp3".into());
        assert!(quality(&mp3, Some(320)) > quality(&remote, Some(320)));
    }
}
