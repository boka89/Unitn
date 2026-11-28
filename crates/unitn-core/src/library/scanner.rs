use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::Result;
use lofty::prelude::*;
use lofty::tag::ItemKey;
use walkdir::WalkDir;

use super::Library;
use crate::model::Track;

/// File extensions the playback engine can decode.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "m4a", "mp4", "m4b", "aac", "wav", "aif", "aiff", "caf", "mka",
];

/// Image files commonly used as album art next to the music.
const FOLDER_COVERS: &[&str] = &[
    "cover.jpg", "cover.jpeg", "cover.png", "folder.jpg", "folder.jpeg", "folder.png", "front.jpg",
    "front.png", "Cover.jpg", "Cover.png", "Folder.jpg", "Folder.png", "Front.jpg", "AlbumArt.jpg",
];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ScanStats {
    /// Audio files found.
    pub scanned: usize,
    /// Files that were new or changed and got (re)indexed.
    pub updated: usize,
    /// Index entries removed because the file is gone.
    pub removed: usize,
}

/// Key used for an album's cached cover.
pub fn album_key(artist: &str, album: &str) -> String {
    format!("{artist}\u{1f}{album}")
}

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// All audio files below `dir`, sorted by path.
pub fn audio_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(true)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_audio(e.path()))
        .map(|e| e.into_path())
        .collect();
    files.sort();
    files
}

/// Most tracks written in one go while scanning.
const WRITE_BATCH: usize = 100;
/// Longest time read tags wait before they are written.
const WRITE_EVERY: Duration = Duration::from_millis(500);

/// Incrementally scans `folders`: unchanged files (same mtime) are skipped,
/// changed/new files are re-read, missing files are dropped from the index.
/// `progress` is called every few files with the number of files seen.
///
/// Files are read with no database lock held: reading tags can take seconds
/// per file (e.g. cloud-only files that have to be downloaded first), and a
/// write lock held meanwhile would make every other write in the app (a
/// like, a playlist change) wait and fail with "database is locked". Read
/// tracks are written in short batches instead.
pub fn scan(
    lib: &Library,
    folders: &[PathBuf],
    cover_dir: &Path,
    mut progress: impl FnMut(usize),
) -> Result<ScanStats> {
    fs::create_dir_all(cover_dir)?;
    let known = lib.track_mtimes()?;
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stats = ScanStats::default();
    let mut pending: Vec<(Track, i64)> = Vec::new();
    let mut last_write = Instant::now();

    for folder in folders {
        for entry in WalkDir::new(folder).follow_links(true).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() || !is_audio(entry.path()) {
                continue;
            }
            let path = entry.path().to_path_buf();
            stats.scanned += 1;
            if stats.scanned % 25 == 0 {
                progress(stats.scanned);
            }
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let unchanged = known.get(&path) == Some(&mtime);
            seen.insert(path.clone());
            if unchanged {
                continue;
            }
            pending.push((read_track(&path, cover_dir), mtime));
            stats.updated += 1;
            if pending.len() >= WRITE_BATCH || last_write.elapsed() >= WRITE_EVERY {
                write_tracks(lib, &pending)?;
                pending.clear();
                last_write = Instant::now();
            }
        }
    }
    write_tracks(lib, &pending)?;

    let gone: Vec<&PathBuf> = known
        .keys()
        .filter(|path| !seen.contains(*path))
        .filter(|path| !folders.iter().any(|f| path.starts_with(f)) || !path.exists())
        .collect();
    if !gone.is_empty() {
        lib.write(|lib| gone.iter().try_for_each(|path| lib.delete_track(path)))?;
        stats.removed = gone.len();
    }
    progress(stats.scanned);
    Ok(stats)
}

/// Stores read tracks in one short write transaction.
fn write_tracks(lib: &Library, tracks: &[(Track, i64)]) -> Result<()> {
    if tracks.is_empty() {
        return Ok(());
    }
    lib.write(|lib| tracks.iter().try_for_each(|(t, mtime)| lib.upsert_track(t, *mtime)))
}

/// Reads tags (and embedded cover art) of one file. Never fails: files with
/// unreadable tags are still indexed using their file name.
pub fn read_track(path: &Path, cover_dir: &Path) -> Track {
    let mut t = Track { path: path.to_path_buf(), ..Default::default() };
    let mut picture: Option<Vec<u8>> = None;

    if let Ok(tagged) = lofty::read_from_path(path) {
        t.duration_ms = tagged.properties().duration().as_millis() as u64;
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            fn s(v: Option<std::borrow::Cow<'_, str>>) -> String {
                v.map(|x| x.trim().to_string()).unwrap_or_default()
            }
            t.title = s(tag.title());
            t.artist = s(tag.artist());
            t.album = s(tag.album());
            t.genre = s(tag.genre());
            t.album_artist = tag
                .get_string(&ItemKey::AlbumArtist)
                .map(|x| x.trim().to_string())
                .unwrap_or_default();
            t.track_no = tag.track().unwrap_or(0);
            t.disc_no = tag.disk().unwrap_or(0);
            t.year = tag.year().unwrap_or(0);
            picture = tag.pictures().first().map(|p| p.data().to_vec());
        }
    }

    if t.title.is_empty() {
        t.title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Unknown".into());
    }
    if t.artist.is_empty() {
        t.artist = "Unknown Artist".into();
    }
    if t.album.is_empty() {
        t.album = "Unknown Album".into();
    }

    let key = album_key(t.grouping_artist(), &t.album);
    t.cover = picture
        .and_then(|data| save_cover(&data, cover_dir, &key))
        .or_else(|| folder_cover(path));
    t
}

/// Stores cover image bytes in the cover cache; returns the file path.
pub fn save_cover(data: &[u8], cover_dir: &Path, key: &str) -> Option<PathBuf> {
    let ext = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if data.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else {
        return None;
    };
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    let file = cover_dir.join(format!("{:016x}.{ext}", h.finish()));
    if !file.exists() {
        fs::write(&file, data).ok()?;
    }
    Some(file)
}

/// Stores a downloaded artist photo in `dir` (the "artists" folder) as
/// `<Artist name>.jpg` / `.png`, so people can find it. Returns its path.
pub fn save_artist_photo(data: &[u8], dir: &Path, artist: &str) -> Option<PathBuf> {
    let ext = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if data.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else {
        return None;
    };
    fs::create_dir_all(dir).ok()?;
    let file = dir.join(format!("{}.{ext}", artist_file_stem(artist)));
    fs::write(&file, data).ok()?;
    Some(file)
}

/// Saves a picture the user chose for an artist (`Artist.own.jpg`). It wins
/// over an `artist.jpg` in the music folder and over downloaded photos.
pub fn save_own_artist_photo(data: &[u8], dir: &Path, artist: &str) -> Option<PathBuf> {
    let ext = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if data.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else {
        return None;
    };
    fs::create_dir_all(dir).ok()?;
    let stem = artist_file_stem(artist);
    for old in ["jpg", "png"] {
        let _ = fs::remove_file(dir.join(format!("{stem}.own.{old}")));
    }
    let file = dir.join(format!("{stem}.own.{ext}"));
    fs::write(&file, data).ok()?;
    Some(file)
}

/// Whether `path` is a picture the user chose (see `save_own_artist_photo`).
pub fn is_own_artist_photo(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(".own."))
}

/// Moves an artist photo saved by an older version (a hashed name in the
/// covers folder) into `dir` under the artist's name. Returns the new path,
/// or `None` when it is already there or can't be moved.
pub fn move_artist_photo(old: &Path, dir: &Path, artist: &str) -> Option<PathBuf> {
    if old.parent() == Some(dir) {
        return None;
    }
    let ext = old.extension()?.to_str()?;
    fs::create_dir_all(dir).ok()?;
    let new = dir.join(format!("{}.{ext}", artist_file_stem(artist)));
    if fs::rename(old, &new).is_err() {
        fs::copy(old, &new).ok()?;
        let _ = fs::remove_file(old);
    }
    Some(new)
}

/// An artist name made safe as a file name on Windows, macOS and Linux.
fn artist_file_stem(artist: &str) -> String {
    let mut stem: String = artist
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(100)
        .collect();
    stem = stem.trim_end_matches(['.', ' ']).trim_start().to_string();
    // Names Windows reserves for devices.
    let upper = stem.to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str())
        || ((upper.starts_with("COM") || upper.starts_with("LPT")) && upper.len() == 4 && upper.as_bytes()[3].is_ascii_digit());
    if stem.is_empty() || reserved {
        stem.insert(0, '_');
    }
    stem
}

/// A cover previously stored by [`save_cover`] under `key`, if any.
pub fn cached_cover(cover_dir: &Path, key: &str) -> Option<PathBuf> {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    let stem = format!("{:016x}", h.finish());
    ["jpg", "png"].iter().map(|ext| cover_dir.join(format!("{stem}.{ext}"))).find(|p| p.is_file())
}

fn folder_cover(track: &Path) -> Option<PathBuf> {
    let dir = track.parent()?;
    FOLDER_COVERS.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// Artist photo names people keep with their music (the Kodi / Jellyfin
/// convention), compared without regard to case.
const ARTIST_IMAGES: &[&str] = &["artist.jpg", "artist.jpeg", "artist.png", "artist.webp"];

/// A photo of the artist stored with the music: `artist.jpg` (or `.jpeg`,
/// `.png`, `.webp`) in the song's own folder or the folder above it, as in
/// `Music/Artist/artist.jpg` next to `Music/Artist/Album/01 Song.flac`.
pub fn local_artist_image(track: &Path) -> Option<PathBuf> {
    let album_dir = track.parent()?;
    let dirs = [Some(album_dir), album_dir.parent()];
    dirs.into_iter().flatten().find_map(|dir| {
        let mut found: Vec<(usize, PathBuf)> = fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                let rank = ARTIST_IMAGES.iter().position(|n| *n == name)?;
                let path = e.path();
                path.is_file().then_some((rank, path))
            })
            .collect();
        found.sort();
        found.into_iter().next().map(|(_, p)| p)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn own_artist_photo_replaces_the_last_one() {
        let dir = std::env::temp_dir().join(format!("unitn-own-{}", std::process::id()));
        let png = [0x89, b'P', b'N', b'G', 0, 0];
        let jpg = [0xFF, 0xD8, 0xFF, 0];
        let a = super::save_own_artist_photo(&png, &dir, "Band").unwrap();
        assert!(super::is_own_artist_photo(&a) && a.exists());
        let b = super::save_own_artist_photo(&jpg, &dir, "Band").unwrap();
        assert!(!a.exists() && b.exists());
        assert!(super::save_own_artist_photo(b"text", &dir, "Band").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn recognises_audio_extensions() {
        assert!(is_audio(Path::new("/a/b.FLAC")));
        assert!(is_audio(Path::new("song.mp3")));
        assert!(!is_audio(Path::new("cover.jpg")));
        assert!(!is_audio(Path::new("noext")));
    }

    #[test]
    fn scans_a_folder() {
        let root = std::env::temp_dir().join(format!("unitn-scan-{}", std::process::id()));
        let music = root.join("music/Artist/Album");
        fs::create_dir_all(&music).unwrap();
        fs::write(music.join("01 Intro.wav"), crate::audio::test_wav(8000, 0.1)).unwrap();
        fs::write(music.join("notes.txt"), b"hi").unwrap();

        let lib = Library::open_in_memory().unwrap();
        let folders = vec![root.join("music")];
        let stats = scan(&lib, &folders, &root.join("covers"), |_| {}).unwrap();
        assert_eq!(stats.scanned, 1);
        assert_eq!(stats.updated, 1);
        let tracks = lib.tracks(None).unwrap();
        assert_eq!(tracks[0].title, "01 Intro");

        // Second scan: nothing changed.
        let stats = scan(&lib, &folders, &root.join("covers"), |_| {}).unwrap();
        assert_eq!(stats.updated, 0);

        // File removed: index entry is dropped.
        fs::remove_file(music.join("01 Intro.wav")).unwrap();
        let stats = scan(&lib, &folders, &root.join("covers"), |_| {}).unwrap();
        assert_eq!(stats.removed, 1);
        assert_eq!(lib.track_count().unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_local_artist_images() {
        let root = std::env::temp_dir().join(format!("unitn-artist-img-{}", std::process::id()));
        let album = root.join("Artist/Album");
        fs::create_dir_all(&album).unwrap();
        let song = album.join("01 Song.flac");
        fs::write(&song, b"x").unwrap();
        assert_eq!(local_artist_image(&song), None);

        // In the artist folder, any capitalisation.
        fs::write(root.join("Artist/Artist.WEBP"), b"x").unwrap();
        assert_eq!(local_artist_image(&song), Some(root.join("Artist/Artist.WEBP")));
        // The song's own folder comes first, and .jpg before .png.
        fs::write(album.join("artist.png"), b"x").unwrap();
        fs::write(album.join("artist.jpg"), b"x").unwrap();
        assert_eq!(local_artist_image(&song), Some(album.join("artist.jpg")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn artist_photo_file_names() {
        assert_eq!(artist_file_stem("Daft Punk"), "Daft Punk");
        assert_eq!(artist_file_stem("AC/DC"), "AC_DC");
        assert_eq!(artist_file_stem("Who? What: \"Why\"."), "Who_ What_ _Why_");
        assert_eq!(artist_file_stem("Björk"), "Björk");
        assert_eq!(artist_file_stem("con"), "_con");
        assert_eq!(artist_file_stem("..."), "_");

        let root = std::env::temp_dir().join(format!("unitn-artist-photo-{}", std::process::id()));
        let (covers, artists) = (root.join("covers"), root.join("artists"));
        fs::create_dir_all(&covers).unwrap();
        let jpg = [0xFF, 0xD8, 1, 2, 3];
        assert_eq!(save_artist_photo(&jpg, &artists, "AC/DC"), Some(artists.join("AC_DC.jpg")));
        assert_eq!(save_artist_photo(b"not an image", &artists, "X"), None);

        let old = covers.join("0123456789abcdef.png");
        fs::write(&old, b"png").unwrap();
        let moved = move_artist_photo(&old, &artists, "Air").unwrap();
        assert_eq!(moved, artists.join("Air.png"));
        assert!(moved.is_file() && !old.exists());
        assert_eq!(move_artist_photo(&moved, &artists, "Air"), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// Other connections can write while a scan is reading files (a like
    /// during a scan used to wait for the scan and fail "database is locked").
    #[test]
    fn scan_lets_others_write_meanwhile() {
        let root = std::env::temp_dir().join(format!("unitn-scan-lock-{}", std::process::id()));
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        for i in 0..30 {
            fs::write(music.join(format!("{i:02}.wav")), crate::audio::test_wav(8000, 0.05)).unwrap();
        }
        let db = root.join("lib.sqlite3");
        let lib = Library::open(&db).unwrap();
        let other = Library::open(&db).unwrap();
        let mut wrote = None;
        scan(&lib, &[music], &root.join("covers"), |n| {
            if n == 25 && wrote.is_none() {
                wrote = Some(other.create_playlist("Likes").map_err(|e| e.to_string()));
            }
        })
        .unwrap();
        assert!(matches!(wrote, Some(Ok(_))), "write during scan failed: {wrote:?}");
        assert_eq!(lib.track_count().unwrap(), 30);
        let _ = fs::remove_dir_all(&root);
    }
}
