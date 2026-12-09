//! Application state and the glue between the UI and `unitn-core`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use unitn_core::artistinfo;
use unitn_core::artwork::{AlbumCandidate, ArtFetcher};
use unitn_core::audio::eq::EqSettings;
use unitn_core::audio::{PlayState, Player, PlayerEvent, Source, Spectrum};
use unitn_core::library::{m3u, scanner, EpisodeState, Library, Podcast};
use unitn_core::lyrics::{self, Lyrics};
use unitn_core::downloads;
use unitn_core::podcasts::{self, Show};
use unitn_core::model::{Album, Artist, Playlist, Station, Track};
use unitn_core::radio::RadioBrowser;
use unitn_core::servers::{self, ServerAlbum, ServerConfig, ServerKind};
use unitn_core::log::log;
use unitn_core::util::format_time;

use crate::media::{Media, MediaCmd};
use crate::settings::{Paths, Settings};
use crate::{
    AlbumItem, AppWindow, ArtistItem, DayBar, DupRow, SearchHit, Dnd, EpisodeItem, FixCandidate, PlaylistItem, PodcastItem, QueueEntry, ServerItem,
    StatRow, StatTile, StationItem, Theme, TrackItem, VizInfo,
};

const RADIO_LIMIT: u32 = 150;
/// Bars in the large visualizer; the mini one in the player bar groups them by four.
const VIZ_BARS: usize = 64;
const RADIO_TAB_POPULAR: i32 = 0;
const RADIO_TAB_FAVORITES: i32 = 1;
/// The browse buttons on the Radio page, in their order there.
const RADIO_PICK_COUNTRY: i32 = 0;
const RADIO_PICK_LANGUAGE: i32 = 1;
const RADIO_PICK_TAG: i32 = 2;
const RADIO_PICK_CODEC: i32 = 3;
const RADIO_PICK_BITRATE: i32 = 4;
const RADIO_FILTER_NAMES: [&str; 5] = ["Country", "Language", "Tag", "Format", "Bitrate"];
/// Minimum bitrates offered by the Bitrate button (0 = any).
const RADIO_BITRATES: [u32; 5] = [0, 64, 128, 192, 320];
/// At most this many rows in a browse list (the tag list is long).
const RADIO_PICKER_ROWS: usize = 400;
/// Genre chips on the Radio page, in their order there (Radio Browser tags).
const RADIO_GENRES: [&str; 6] = ["pop", "rock", "jazz", "classical", "electronic", "news"];
/// No chip selected (search results or a genre).
const RADIO_TAB_OTHER: i32 = -1;

/// Results of background work, delivered to the UI thread.
enum Bg {
    ScanProgress(usize),
    /// Artist photos found (in music folders, already downloaded, or just
    /// downloaded) for the Artists page: (artist, image file).
    ArtistPhotos(Vec<(String, PathBuf)>),
    ArtistPhotosDone,
    /// TheAudioDB's biography and photo for an artist (None: not found).
    ArtistInfo { name: String, info: Option<artistinfo::ArtistInfo> },
    /// Album covers made small enough for lists, decoded off the UI thread.
    Thumbs(Vec<(PathBuf, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)>),
    /// The cover thread finished its list.
    ThumbsDone,
    ScanDone(Result<scanner::ScanStats, String>),
    Stations { request: u64, result: Result<Vec<Station>, String> },
    /// The countries, languages, tags or formats of the radio directory.
    RadioFacets { kind: unitn_core::radio::FacetKind, result: Result<Vec<unitn_core::radio::Facet>, String> },
    /// A cover was downloaded for an album.
    ArtFound,
    /// Artist photo lookup finished.
    ArtistImage { artist: String, path: Option<PathBuf> },
    /// The online album art lookup finished (number of covers found).
    ArtDone(usize),
    /// "Fix album info" search results.
    FixResults { request: u64, result: Result<Vec<AlbumCandidate>, String> },
    /// A thumbnail for search result `index` was downloaded.
    FixThumb { request: u64, index: usize, path: PathBuf },
    /// The corrected album was saved (new artist and title).
    FixSaved(Result<(String, String, bool), String>),
    /// Signing in to a new server finished.
    ServerConnected(Result<ServerConfig, String>),
    /// Songs found on the music servers for a library search.
    ServerSearch { request: u64, tracks: Vec<Track> },
    /// Lyrics lookup finished (`lyrics` is `None` when there are none).
    Lyrics { track: PathBuf, lyrics: Option<Lyrics>, failed: bool },
    /// Podcast search (or a pasted RSS link) finished.
    PodcastResults { request: u64, result: Result<Vec<Show>, String> },
    /// Subscribing finished: the show's title, or why it failed.
    /// The feed of the subscribed show (its title), or why it failed.
    PodcastSubscribed { feed: String, result: Result<String, String> },
    /// A show from the search results, opened without subscribing: its
    /// episodes.
    PodcastPreview { feed: String, result: Result<podcasts::Feed, String> },
    /// A show's feed was reloaded.
    PodcastRefreshed { feed: String, result: Result<(), String> },
    /// An episode download got further (0..1, or -1 when the size isn't known).
    EpisodeDownload { key: PathBuf, progress: f32 },
    /// An episode download finished: its size, or why it failed.
    EpisodeDownloaded { key: PathBuf, result: Result<u64, String> },
    /// Missing covers of downloaded songs were found and saved.
    DownloadCovers,
    /// A song download finished: its size, or why it failed.
    SongDownloaded { track: Track, result: Result<(PathBuf, u64), String> },
    /// "Sign in with Plex": waiting for the user to approve in the browser.
    PlexWaiting { login: u64, code: Option<String>, opened: bool },
    /// The Plex sign-in was approved in the browser; connecting to the server.
    PlexApproved { login: u64 },
    /// Plex servers found on the network (GDM) for the Add server dialog.
    PlexFound { request: u64, found: Vec<servers::FoundPlex> },
    /// Progress text for a Plex sign-in that searches the network first.
    PlexStatus { login: u64, text: String },
    /// The album list of a server arrived.
    ServerAlbums { request: u64, key: String, result: Result<Vec<ServerAlbum>, String> },
    /// A server album cover was downloaded.
    /// A server album cover was downloaded (server key, album id).
    ServerCover { key: String, id: String, path: PathBuf },
    /// A radio station's logo was downloaded (`url`: the station's favicon).
    StationLogo { url: String },
    /// The album list of a server was fetched for the library.
    ServerSynced { key: String, result: Result<Vec<ServerAlbum>, String> },
    /// All songs of a server for the library, with their stream refs.
    ServerSongs { key: String, tracks: Vec<(Track, String)> },
    /// The songs of a server album arrived.
    /// Albums and song lists found in an online catalog.
    CatalogSearch { request: u64, result: Result<Vec<ServerAlbum>, String> },
    /// What an online catalog chosen in "Show music from" shows for a search
    /// (empty: what's popular): its albums and songs.
    CatalogView { key: String, query: String, result: Result<(Vec<ServerAlbum>, Vec<Track>), String> },
    /// An online catalog's key was checked (Settings).
    CatalogConnected(Result<ServerConfig, String>),
    ServerTracks { request: u64, album: ServerAlbum, result: Result<Vec<Track>, String> },
}

/// What is shown for the open server.
#[derive(Default)]
struct ServerView {
    /// The open server, or the open online catalog when `catalog` is set
    /// (an index into `settings.catalogs` then).
    index: Option<usize>,
    catalog: bool,
    /// All albums, per server (url|user), loaded once per session.
    cache: HashMap<String, Vec<ServerAlbum>>,
    /// The albums shown.
    shown: Vec<ServerAlbum>,
    model: Option<Rc<VecModel<AlbumItem>>>,
}

/// Which music the Music views (Song / Album / Artist) show.
#[derive(Clone, Debug, Default, PartialEq)]
enum MusicSource {
    #[default]
    All,
    /// Only the music on this device.
    Phone,
    /// Only one server's (by its key).
    Server(String),
}

/// What the Music views show for an online catalog (Jamendo, Audius): its
/// popular albums and songs, or what a search found there. Catalogs are
/// too big to copy into the library, so this is asked for each search.
#[derive(Clone, Default)]
struct CatalogView {
    key: String,
    query: String,
    albums: Vec<ServerAlbum>,
    songs: Vec<Track>,
}

/// Server albums are fetched again for the library after this long.
const SERVER_SYNC_SECS: i64 = 12 * 60 * 60;

/// At most this many server covers wait to be downloaded (about three
/// screens of albums).
const MAX_COVER_JOBS: usize = 36;

/// Server album covers waiting to be downloaded, newest wish first, and
/// whether a worker is downloading them.
#[derive(Default)]
struct CoverJobs {
    queue: Vec<(String, String, String)>,
    /// Download threads at work (at most `COVER_WORKERS`).
    running: usize,
}

/// Radio station logos waiting to be downloaded (favicon address, file),
/// newest wish first, and the download threads at work.
#[derive(Default)]
struct LogoJobs {
    queue: Vec<(String, PathBuf)>,
    running: usize,
}

/// The sleep timer: pause at a time, or when the song ends.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sleep {
    Off,
    At(std::time::Instant),
    EndOfSong,
}

/// Covers downloaded at the same time: one slow server (or an Audius node
/// that is down) doesn't hold up the others.
const COVER_WORKERS: usize = 4;

fn server_key(cfg: &ServerConfig) -> String {
    format!("{}|{}", cfg.url, cfg.user)
}

fn server_cover_key(cfg_key: &str, album_id: &str) -> String {
    format!("server\u{1f}{cfg_key}\u{1f}{album_id}")
}

/// State of the "Fix album info" dialog.
#[derive(Default)]
struct FixState {
    /// The album being corrected (grouping artist, title).
    target: Option<(String, String)>,
    candidates: Vec<AlbumCandidate>,
    selected: Option<usize>,
    local_cover: Option<PathBuf>,
    rows: Vec<FixCandidate>,
    saving: bool,
}

/// The song being listened to, for the Statistics page: how much of it was
/// heard (seeking doesn't count) and where it was at the last update.
struct Listen {
    track: Track,
    heard: f64,
    last: f64,
}

/// Settings page.
const PAGE_SETTINGS: i32 = 7;
/// Statistics page.
// (11 and 12 are the phone's Playlists and Sources pages.)
const PAGE_STATS: i32 = 13;
/// The downloaded songs.
const PAGE_DOWNLOADS: i32 = 15;
/// Rows in each top list.
const STATS_TOP: usize = 10;
/// Days in the listening chart.
const STATS_DAYS: u32 = 30;

enum StationQuery {
    Top,
    /// Name search and/or filters.
    Filtered(unitn_core::radio::Filter),
}

/// Something in the play queue.
#[derive(Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
enum Item {
    Track(Track),
    Station(Station),
}

/// Where the songs playing now were started from: Now Playing's back
/// button returns there.
#[derive(Clone)]
enum PlayOrigin {
    /// An album page, as it was shown (also server and online albums).
    Album { album: Album, tracks: Vec<Track>, from_server: bool, in_library: bool, server_key: Option<String>, from_downloads: bool },
    Playlist(i64),
    /// Any other page (Songs, Artists, Podcasts, a search, …).
    Page(i32),
}

/// What's playing, kept between starts ("Continue where I left off").
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    queue: Vec<Item>,
    current: Option<usize>,
    position: f64,
}

/// Loads a cover and shrinks it to list size (at most 400 px, enough for the
/// 200 px album page cover on high-DPI screens). Runs on the cover thread.
const THUMB_SIZE: u32 = 320;

/// Full-size images (Now Playing cover, artist photo behind it) are made no
/// bigger than this, and only the last few are kept in memory.
const COVER_MAX: u32 = 1920;
const COVER_CACHE: usize = 3;

/// Loads a full-size image, shrunk to at most [`COVER_MAX`] on its longer side.
fn decode_cover(path: &Path) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = if img.width() > COVER_MAX || img.height() > COVER_MAX {
        img.resize(COVER_MAX, COVER_MAX, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(slint::SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

/// Where the small copy of `path` is kept in the thumbnail folder. The name
/// depends on the file's path, size and modification time, so an edited or
/// replaced image gets a new thumbnail.
fn thumb_file(path: &Path, dir: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    // FNV-1a: stable across Rust versions (unlike DefaultHasher).
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.to_string_lossy().bytes().chain(meta.len().to_le_bytes()).chain(mtime.to_le_bytes()) {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    Some(dir.join(format!("{h:016x}.jpg")))
}

/// A cover or artist photo at grid size (at most [`THUMB_SIZE`]). It is read
/// from the thumbnail folder when it's there; otherwise the original is
/// decoded once, shrunk and saved there, so later visits only read a small
/// JPEG instead of decoding a big image again.
fn decode_thumb(path: &Path, dir: &Path) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let cached = thumb_file(path, dir);
    let from_cache = cached
        .as_ref()
        .and_then(|c| image::ImageReader::open(c).ok())
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.decode().ok());
    let img = match from_cache {
        Some(img) => img,
        None => {
            let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
            // 320px is sharp for the biggest album / artist cards; a decoded
            // thumbnail costs width × height × 4 bytes of memory.
            let img = if img.width() > THUMB_SIZE || img.height() > THUMB_SIZE { img.thumbnail(THUMB_SIZE, THUMB_SIZE) } else { img };
            if let Some(c) = &cached {
                let _ = std::fs::create_dir_all(dir);
                let rgb = img.to_rgb8();
                if let Ok(file) = std::fs::File::create(c) {
                    let mut out = std::io::BufWriter::new(file);
                    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
                    if rgb.write_with_encoder(enc).is_err() {
                        drop(out);
                        let _ = std::fs::remove_file(c);
                    }
                }
            }
            img
        }
    };
    let rgba = img.to_rgba8();
    Some(slint::SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}


/// The album a downloaded song is listed under: its album artist (or
/// artist) and album title ("Other songs" without one).
fn download_album_of(t: &Track) -> (&str, &str) {
    let who = if t.album_artist.is_empty() { t.artist.as_str() } else { t.album_artist.as_str() };
    let title = if t.album.is_empty() { "Other songs" } else { t.album.as_str() };
    (who, title)
}

/// The albums of downloaded songs, for the Music views.
fn downloaded_albums(tracks: &[Track]) -> Vec<Album> {
    let mut albums: Vec<Album> = Vec::new();
    for t in tracks {
        let (who, title) = download_album_of(t);
        match albums.iter_mut().find(|a| a.title.eq_ignore_ascii_case(title) && a.artist.eq_ignore_ascii_case(who)) {
            Some(a) => {
                a.track_count += 1;
                a.duration_ms += t.duration_ms;
                a.year = a.year.max(t.year);
                if a.cover.is_none() {
                    a.cover = t.cover.clone();
                }
            }
            None => albums.push(Album {
                title: title.to_string(),
                artist: who.to_string(),
                year: t.year,
                track_count: 1,
                duration_ms: t.duration_ms,
                cover: t.cover.clone(),
                ..Default::default()
            }),
        }
    }
    albums
}

/// The download stem of a song key (only keys like `plex://…` can be downloaded).
fn song_stem(key: &Path) -> Option<String> {
    let k = key.to_string_lossy();
    k.contains("://").then(|| unitn_core::util::md5_hex(k.as_bytes()))
}

fn is_episode(t: &Track) -> bool {
    t.path.to_string_lossy().starts_with("podcast://")
}

fn track_key(t: &Track) -> String {
    t.path.to_string_lossy().into_owned()
}

/// Identifies an album by artist and title, the same way for local and
/// server albums, so the album that is playing can be marked.
fn album_key(artist: &str, title: &str) -> String {
    if title.trim().is_empty() {
        return String::new();
    }
    format!("{}\u{1f}{}", artist.trim().to_lowercase(), title.trim().to_lowercase())
}

fn station_key(s: &Station) -> String {
    format!("radio:{}", s.uuid)
}

/// The browse list a Radio page button opens, for the ones the directory lists.
fn facet_kind(which: i32) -> Option<unitn_core::radio::FacetKind> {
    use unitn_core::radio::FacetKind;
    match which {
        RADIO_PICK_COUNTRY => Some(FacetKind::Country),
        RADIO_PICK_LANGUAGE => Some(FacetKind::Language),
        RADIO_PICK_TAG => Some(FacetKind::Tag),
        RADIO_PICK_CODEC => Some(FacetKind::Codec),
        _ => None,
    }
}

fn facet_slot(kind: unitn_core::radio::FacetKind) -> usize {
    use unitn_core::radio::FacetKind;
    match kind {
        FacetKind::Country => 0,
        FacetKind::Language => 1,
        FacetKind::Tag => 2,
        FacetKind::Codec => 3,
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn initial(name: &str) -> SharedString {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "♪".into())
        .into()
}

/// Downloads a station's logo and stores it as a PNG of at most 128 pixels.
/// Tiny icons (favicons of 16 pixels) aren't worth showing.
fn save_station_logo(url: &str, file: &Path) -> anyhow::Result<()> {
    let data = servers::fetch_image(url)?;
    let img = image::load_from_memory(&data)?;
    if img.width() < 32 || img.height() < 32 {
        anyhow::bail!("too small ({}×{})", img.width(), img.height());
    }
    let img = if img.width() > 128 || img.height() > 128 {
        img.resize(128, 128, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    img.to_rgba8().save_with_format(file, image::ImageFormat::Png)?;
    Ok(())
}

/// Which badge a server or catalog gets (see `Brand` in widgets.slint):
/// 0 Jellyfin, 1 Plex, 2 Subsonic, 3 Navidrome, 4 Jamendo, 5 Audius.
fn badge_kind(cfg: &ServerConfig) -> i32 {
    match cfg.kind {
        ServerKind::Jellyfin => 0,
        ServerKind::Plex => 1,
        ServerKind::Subsonic if cfg.name.to_lowercase().contains("navidrome") => 3,
        ServerKind::Subsonic => 2,
        ServerKind::Jamendo => 4,
        ServerKind::Audius => 5,
    }
}

/// A file size for people: "840 KB", "12.3 MB", "1.4 GB".
fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb < 1.0 {
        format!("{} KB", (bytes / 1024).max(1))
    } else if mb < 1024.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} GB", mb / 1024.0)
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

// ---- Visualizer paths (SVG commands in a 1000 × 1000 viewbox) ----

/// Smooth spectrum curve: (filled area, outline), `width` × 1000 viewbox.
fn wave_paths(bars: &[f32], width: f32) -> (String, String) {
    use std::fmt::Write;
    let n = bars.len().max(2);
    let pts: Vec<(f32, f32)> = (0..n)
        .map(|i| (i as f32 / (n - 1) as f32 * width, 985.0 - bars.get(i).copied().unwrap_or(0.0) * 930.0))
        .collect();
    let mut line = format!("M {:.1} {:.1}", pts[0].0, pts[0].1);
    for i in 0..n - 1 {
        let (p0, p1, p2, p3) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1], pts[(i + 2).min(n - 1)]);
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        let _ = write!(line, " C {:.1} {:.1} {:.1} {:.1} {:.1} {:.1}", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
    let area = format!("{line} L {width:.1} 1000 L 0 1000 Z");
    (area, line)
}

/// Oscilloscope trace with automatic gain, `width` × 1000 viewbox.
fn scope_path(wave: &[f32], width: f32) -> String {
    use std::fmt::Write;
    let peak = wave.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let gain = (0.9 / peak.max(0.05)).min(6.0);
    let n = wave.len().max(2);
    let mut path = String::with_capacity(n * 14);
    for (i, s) in wave.iter().enumerate() {
        let x = i as f32 / (n - 1) as f32 * width;
        let y = 500.0 - (s * gain).clamp(-1.0, 1.0) * 460.0;
        let _ = write!(path, "{} {:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x, y);
    }
    path
}

/// Symmetric ring of spokes around the album art.
fn radial_path(bars: &[f32]) -> String {
    use std::fmt::Write;
    let n = bars.len().max(1);
    let spokes = n * 2;
    let mut path = String::with_capacity(spokes * 32);
    for k in 0..spokes {
        let v = bars[if k < n { k } else { spokes - 1 - k }.min(n - 1)];
        let angle = -std::f32::consts::FRAC_PI_2 + k as f32 / spokes as f32 * std::f32::consts::TAU;
        let (r0, r1) = (225.0, 240.0 + v * 245.0);
        let (c, s) = (angle.cos(), angle.sin());
        let _ = write!(path, "M {:.1} {:.1} L {:.1} {:.1} ", 500.0 + c * r0, 500.0 + s * r0, 500.0 + c * r1, 500.0 + s * r1);
    }
    path
}

/// How many visualizer styles there are (see `Visualizer` in widgets.slint).
const VIZ_STYLES: i32 = 9;

/// "Blocks": LED-style bars made of segments, `width` × 1000 viewbox.
fn blocks_path(bars: &[f32], width: f32) -> String {
    use std::fmt::Write;
    const SEGMENTS: usize = 18;
    let n = bars.len().max(1);
    let step = width / n as f32;
    let (w, seg) = (step * 0.78, 1000.0 / SEGMENTS as f32);
    let mut path = String::with_capacity(n * SEGMENTS * 24);
    for (i, v) in bars.iter().enumerate() {
        let lit = ((v.clamp(0.0, 1.0) * SEGMENTS as f32).round() as usize).max(1);
        let x = i as f32 * step + (step - w) / 2.0;
        for k in 0..lit {
            let y = 1000.0 - (k + 1) as f32 * seg + seg * 0.14;
            let _ = write!(path, "M {x:.1} {y:.1} h {w:.1} v {:.1} h {:.1} Z ", seg * 0.72, -w);
        }
    }
    path
}

/// "Rings": four circles around the cover, one per range (bass … treble),
/// that swell with it. 1000 × 1000 viewbox.
fn rings_path(bars: &[f32]) -> String {
    use std::fmt::Write;
    let n = bars.len().max(4);
    let mut path = String::new();
    for ring in 0..4 {
        let part = &bars[ring * n / 4..((ring + 1) * n / 4).min(bars.len())];
        let level = if part.is_empty() { 0.0 } else { part.iter().sum::<f32>() / part.len() as f32 };
        let r = 235.0 + ring as f32 * 55.0 + level.clamp(0.0, 1.0) * 70.0;
        let _ = write!(path, "M {:.1} 500 a {r:.1} {r:.1} 0 1 0 {:.1} 0 a {r:.1} {r:.1} 0 1 0 {:.1} 0 ", 500.0 - r, 2.0 * r, -2.0 * r);
    }
    path
}

/// "Mountains": the spectrum as a smooth landscape mirrored around the
/// middle: (filled area, outline), `width` × 1000 viewbox.
fn mountains_paths(bars: &[f32], width: f32) -> (String, String) {
    use std::fmt::Write;
    let n = bars.len().max(2);
    let curve = |sign: f32| -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| (i as f32 / (n - 1) as f32 * width, 500.0 + sign * (6.0 + bars.get(i).copied().unwrap_or(0.0) * 460.0)))
            .collect()
    };
    let smooth = |pts: &[(f32, f32)], start: bool| -> String {
        let mut out = if start { format!("M {:.1} {:.1}", pts[0].0, pts[0].1) } else { format!(" L {:.1} {:.1}", pts[0].0, pts[0].1) };
        for i in 0..pts.len() - 1 {
            let (p0, p1, p2, p3) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1], pts[(i + 2).min(pts.len() - 1)]);
            let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
            let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
            let _ = write!(out, " C {:.1} {:.1} {:.1} {:.1} {:.1} {:.1}", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
        }
        out
    };
    let top = curve(-1.0);
    let mut bottom = curve(1.0);
    bottom.reverse();
    let up = smooth(&top, true);
    let down = smooth(&bottom, true);
    let area = format!("{up}{} Z", smooth(&bottom, false));
    (area, format!("{up} {down}"))
}

/// "Bloom": a smooth flower-like shape around the cover whose petals follow
/// the spectrum. 1000 × 1000 viewbox, closed.
fn bloom_path(bars: &[f32]) -> String {
    use std::fmt::Write;
    let n = bars.len().max(1);
    let points = n * 2;
    let pts: Vec<(f32, f32)> = (0..points)
        .map(|k| {
            let v = bars[if k < n { k } else { points - 1 - k }.min(n - 1)].clamp(0.0, 1.0);
            let angle = -std::f32::consts::FRAC_PI_2 + k as f32 / points as f32 * std::f32::consts::TAU;
            let r = 225.0 + v * 250.0;
            (500.0 + angle.cos() * r, 500.0 + angle.sin() * r)
        })
        .collect();
    let mut path = format!("M {:.1} {:.1}", pts[0].0, pts[0].1);
    for i in 0..points {
        let p = |j: usize| pts[(j + points) % points];
        let (p0, p1, p2, p3) = (p(i + points - 1), p(i), p(i + 1), p(i + 2));
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        let _ = write!(path, " C {:.1} {:.1} {:.1} {:.1} {:.1} {:.1}", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
    path.push_str(" Z");
    path
}

/// Equalizer presets, in the order shown in Settings.
const EQ_PRESETS: [[f32; 10]; 14] = [
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],       // Flat
    [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0],       // Bass boost
    [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 4.0, 5.0, 6.0],       // Treble boost
    [-2.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.0, 1.5, 0.0, -1.0],   // Vocal
    [5.0, 4.0, 2.0, -1.0, -2.0, -1.0, 1.0, 3.0, 4.0, 5.0],    // Rock
    [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, -1.0, 1.0, 2.0],    // Pop
    [3.0, 2.0, 1.0, 2.0, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0],     // Jazz
    [4.0, 3.0, 2.0, 1.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],     // Classical
    [5.0, 4.0, 1.0, 0.0, -2.0, 1.0, 0.0, 1.0, 4.0, 5.0],      // Electronic
    [6.0, 4.0, 1.0, 0.0, -1.0, 0.0, -1.0, 0.0, 3.0, 4.0],     // Loudness
    [4.5, 4.5, 3.5, 1.0, 1.5, 1.5, 3.0, 3.5, 3.0, 2.0],       // Acoustic
    [3.5, 6.5, 5.0, 0.0, 2.0, 3.5, 5.0, 4.5, 3.5, 0.0],       // Dance
    [5.0, 4.0, 1.5, 3.0, -1.0, -1.0, 1.5, -0.5, 2.0, 3.0],    // Hip-Hop
    [5.0, 3.5, 0.0, -3.5, -3.0, 0.0, 5.0, 5.5, 5.5, 5.0],     // Techno
];

/// Smooth SVG path through the band gains, for a viewbox of
/// (100 × aspect) × 100 (the display's own aspect ratio).
fn eq_curve(gains: &[f32; 10], aspect: f32) -> String {
    let w = 100.0 * aspect.clamp(0.2, 20.0);
    let pts: Vec<(f32, f32)> = gains
        .iter()
        .enumerate()
        .map(|(i, g)| ((0.05 + i as f32 * 0.1) * w, 50.0 - g.clamp(-12.0, 12.0) / 12.0 * 44.0))
        .collect();
    let mut d = format!("M 0 {:.1} L {:.1} {:.1}", pts[0].1, pts[0].0, pts[0].1);
    // Catmull-Rom through the points, as cubic Béziers.
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let (p1, p2) = (pts[i], pts[i + 1]);
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        d += &format!(" C {:.1} {:.1} {:.1} {:.1} {:.1} {:.1}", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
    d += &format!(" L {w:.1} {:.1}", pts[9].1);
    d
}

fn long_duration(ms: u64) -> String {
    let minutes = (ms as f64 / 60_000.0).round() as u64;
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

/// The playlist the Like button on Now Playing fills. Other features
/// (playing Likes shuffled) look it up by this exact name.
pub const LIKES_PLAYLIST: &str = "Likes";

/// Marks drag payloads that started in Unitn (see `App::drop_items`).
pub const DRAG_PREFIX: &str = "unitn:";

pub struct App {
    ui: Weak<AppWindow>,
    paths: Paths,
    settings: Settings,
    library: Library,
    player: Player,
    player_events: Receiver<PlayerEvent>,
    media: Media,
    media_rx: Receiver<MediaCmd>,
    radio: RadioBrowser,
    bg_tx: Sender<Bg>,
    bg_rx: Receiver<Bg>,

    covers: HashMap<PathBuf, Option<Image>>,
    /// Paths in `covers`, least recently used first.
    cover_order: std::collections::VecDeque<PathBuf>,
    /// The Artists page is shown (its pictures and photo lookups are wanted).
    artist_pictures: bool,
    /// The page shown (0 Albums, 1 Artists, …).
    page: i32,
    /// Albums / artists on screen in their grid, with a screen's margin
    /// above and below: only their pictures are kept in memory.
    album_range: Option<(usize, usize)>,
    artist_range: Option<(usize, usize)>,
    albums: Vec<Album>,
    artist_filter: Option<String>,
    album_tracks: Vec<Track>,
    open_album: Option<Album>,
    /// The artist whose page is shown (Albums filtered to them).
    open_artist: Option<Artist>,
    /// TheAudioDB's info on the open artist.
    artist_info: Option<artistinfo::ArtistInfo>,
    /// The copies listed on the Duplicates page, by their row index.
    dup_copies: Vec<Track>,
    album_from_server: bool,
    /// The open server album was opened from the library's Albums (not a
    /// server's own album page).
    album_in_library: bool,
    /// Server key of the open server album.
    open_server_key: Option<String>,
    /// For each of `albums`: the server and album it is, if it's on a server.
    album_origins: Vec<Option<(String, ServerAlbum)>>,
    albums_model: Option<Rc<VecModel<AlbumItem>>>,
    music_source: MusicSource,
    /// Servers whose albums are being fetched for the library.
    server_syncing: HashSet<String>,
    cover_jobs: Arc<std::sync::Mutex<CoverJobs>>,
    /// Server album covers already asked for (server cover keys).
    covers_requested: HashSet<String>,
    /// Station logos asked for (downloaded, failed or on their way).
    logos_requested: HashSet<String>,
    logo_jobs: Arc<std::sync::Mutex<LogoJobs>>,
    /// The sleep timer, and what it last showed.
    sleep: Sleep,
    sleep_label: String,
    server: ServerView,
    server_request: Arc<AtomicU64>,
    /// Current "Sign in with Plex" attempt; bumping it cancels the old one.
    plex_login: Arc<AtomicU64>,
    /// Current Plex network search in the Add server dialog, and its finds.
    plex_find: u64,
    plex_found: Vec<servers::FoundPlex>,
    /// Current library search, so late server results can be ignored.
    search_request: Arc<AtomicU64>,
    /// Lyrics of the current song, and the song they were asked for.
    lyrics: Option<Lyrics>,
    lyrics_for: Option<PathBuf>,
    lyrics_line: Option<usize>,
    podcasts: Vec<Podcast>,
    /// The show from the search results that is open without being
    /// subscribed to.
    podcast_preview: Option<Show>,
    /// Small copies of the shows' covers for the list (decoding the big
    /// covers for every row made scrolling hang).
    podcast_thumbs: HashMap<PathBuf, Option<Image>>,
    podcast_results: Vec<Show>,
    podcast_request: Arc<AtomicU64>,
    /// Feed of the show that is open.
    podcast_feed: Option<String>,
    podcast_episodes: Vec<EpisodeState>,
    /// Episodes started in this session: song key → (feed, guid).
    episode_keys: HashMap<PathBuf, (String, String)>,
    /// Episodes being downloaded: key → (stop it, how far: 0..1 or -1).
    downloads: HashMap<PathBuf, (Arc<AtomicBool>, f32)>,
    /// Songs waiting for or being downloaded: key → stop the batch.
    song_downloads: HashMap<PathBuf, Arc<AtomicBool>>,
    /// Downloaded songs, as the stems of their files (md5 of the key).
    downloaded_songs: HashSet<String>,
    /// The download asked for last: how many songs, how many done, failed.
    song_batch: (usize, usize, usize),
    /// Where the songs playing now were started from.
    play_origin: Option<PlayOrigin>,
    /// The Downloads page's songs, albums and artists.
    download_tracks: Vec<Track>,
    download_albums: Vec<(Album, Vec<Track>)>,
    download_artists: Vec<(String, Vec<Track>)>,
    download_info: String,
    /// The album page shows downloaded songs (from the Downloads page).
    album_from_downloads: bool,
    /// Covers of songs downloaded before covers were kept were looked up.
    covers_backfilled: bool,
    /// The Music views of an online catalog chosen in "Show music from".
    catalog_view: Option<CatalogView>,
    /// Where to continue an episode once it starts playing.
    resume_at: Option<(PathBuf, f64)>,
    episode_saved_at: f64,
    fix: FixState,
    fix_request: Arc<AtomicU64>,
    artists: Vec<Artist>,
    songs: Vec<Track>,
    query: String,
    scanning: bool,
    rescan_pending: bool,

    stations: Vec<Station>,
    favorites: HashSet<String>,
    radio_tab: i32,
    radio_request: u64,
    /// Radio filters; several can be on at once (see `refresh_radio`).
    radio_favorites: bool,
    /// Picked in the browse lists: (value sent to the directory, name shown).
    radio_country: Option<(String, String)>,
    radio_language: Option<(String, String)>,
    radio_tag: Option<(String, String)>,
    radio_codec: Option<(String, String)>,
    radio_bitrate: u32,
    /// Browse lists loaded so far (country, language, tag, format).
    radio_facets: [Option<Vec<unitn_core::radio::Facet>>; 4],
    /// The open browse list (-1 none), and what each of its rows picks
    /// (None = "Any").
    radio_picker: i32,
    radio_picker_query: String,
    radio_picker_rows: Vec<Option<(String, String)>>,
    radio_genres: [bool; RADIO_GENRES.len()],
    radio_query: String,

    queue: Vec<Item>,
    queue_model: Rc<VecModel<QueueEntry>>,
    current: Option<usize>,
    history: Vec<usize>,
    state: PlayState,
    position: f64,
    duration: Option<f64>,
    stream_title: String,

    rng: u64,
    toast_timer: Timer,

    spectrum: Spectrum,
    viz_bars: Rc<VecModel<f32>>,
    viz_peaks: Rc<VecModel<f32>>,
    mini_bars: Rc<VecModel<f32>>,
    mini_peaks: Rc<VecModel<f32>>,
    viz_idle: bool,

    last_viz_style: i32,
    artist_image_pending: HashSet<String>,
    /// Photo of each artist for the Artists page (artist.jpg or downloaded).
    artist_photos: HashMap<String, PathBuf>,
    /// The Artists page's photo finder thread is running.
    artist_photos_running: bool,
    /// Small album covers for the album grid and album page.
    thumbs: HashMap<PathBuf, Option<Image>>,
    /// Covers waiting for the cover thread, and whether it runs.
    thumb_queue: Vec<PathBuf>,
    thumb_queued: HashSet<PathBuf>,
    thumbs_loading: bool,
    playlists: Vec<Playlist>,
    current_playlist: Option<usize>,
    playlist_tracks: Vec<Track>,
    /// (context, index) of the song menu that is open.
    menu_target: (i32, i32),
    /// The open menu's playlists (indices into `playlists`): podcast
    /// playlists for an episode, music playlists otherwise.
    menu_playlists: Vec<usize>,
    /// The episode an episode menu is for.
    menu_episode: Option<Track>,
    /// Songs picked on the Songs page (long press), in the order picked.
    song_selection: Vec<Track>,
    /// Size, maximized state and position of the full window while the mini
    /// player is shown.
    full_window: Option<(f32, f32, bool, Option<(i32, i32)>)>,
    /// Queue index the engine was told to play next (gapless).
    planned_next: Option<usize>,
    eq_gains_model: Rc<VecModel<f32>>,
    eq_aspect: f32,
    glass_trial: Option<std::time::Instant>,
    last_eq_save: std::time::Instant,
    art_running: Option<Arc<AtomicBool>>,
    last_art_reload: std::time::Instant,
    buffering_since: Option<std::time::Instant>,
    buffering_warned: bool,
    logged_second: i64,
    listen: Option<Listen>,
    /// Keeps the computer awake while playing (Settings).
    awake: crate::system::StayAwake,
    /// Android: when the session was last saved, and at which position (the
    /// app can be closed by the system at any time, without a clean exit).
    session_saved: (std::time::Instant, f64),
    /// Statistics page: 0 = last 30 days, 1 = all time.
    stats_period: i32,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ui: &AppWindow,
        paths: Paths,
        settings: Settings,
        library: Library,
        player: Player,
        player_events: Receiver<PlayerEvent>,
        media: Media,
        media_rx: Receiver<MediaCmd>,
    ) -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let queue_model = Rc::new(VecModel::default());
        ui.set_queue(ModelRc::from(queue_model.clone()));
        let zeros = |n: usize| Rc::new(VecModel::from(vec![0.0f32; n]));
        let (viz_bars, viz_peaks) = (zeros(VIZ_BARS), zeros(VIZ_BARS));
        let (mini_bars, mini_peaks) = (zeros(VIZ_BARS / 4), zeros(VIZ_BARS / 4));
        ui.set_viz_bars(ModelRc::from(viz_bars.clone()));
        ui.set_viz_peaks(ModelRc::from(viz_peaks.clone()));
        ui.set_mini_bars(ModelRc::from(mini_bars.clone()));
        ui.set_mini_peaks(ModelRc::from(mini_peaks.clone()));
        let spectrum = player.spectrum(VIZ_BARS);
        let downloaded_songs = downloads::downloaded_stems(&paths.songs);
        Self {
            ui: ui.as_weak(),
            paths,
            settings,
            library,
            player,
            player_events,
            media,
            media_rx,
            radio: RadioBrowser::new(),
            bg_tx,
            bg_rx,
            covers: HashMap::new(),
            cover_order: std::collections::VecDeque::new(),
            artist_pictures: false,
            page: 0,
            album_range: None,
            artist_range: None,
            albums: Vec::new(),
            artist_filter: None,
            album_tracks: Vec::new(),
            open_album: None,
            open_artist: None,
            artist_info: None,
            dup_copies: Vec::new(),
            album_from_server: false,
            album_in_library: false,
            open_server_key: None,
            album_origins: Vec::new(),
            albums_model: None,
            music_source: MusicSource::All,
            server_syncing: HashSet::new(),
            cover_jobs: Arc::new(std::sync::Mutex::new(CoverJobs::default())),
            covers_requested: HashSet::new(),
            logos_requested: HashSet::new(),
            logo_jobs: Arc::new(std::sync::Mutex::new(LogoJobs::default())),
            sleep: Sleep::Off,
            sleep_label: String::new(),
            server: ServerView::default(),
            server_request: Arc::new(AtomicU64::new(0)),
            plex_login: Arc::new(AtomicU64::new(0)),
            plex_find: 0,
            plex_found: Vec::new(),
            search_request: Arc::new(AtomicU64::new(0)),
            lyrics: None,
            lyrics_for: None,
            lyrics_line: None,
            podcasts: Vec::new(),
            podcast_preview: None,
            podcast_thumbs: HashMap::new(),
            podcast_results: Vec::new(),
            podcast_request: Arc::new(AtomicU64::new(0)),
            podcast_feed: None,
            podcast_episodes: Vec::new(),
            episode_keys: HashMap::new(),
            downloads: HashMap::new(),
            song_downloads: HashMap::new(),
            downloaded_songs,
            song_batch: (0, 0, 0),
            play_origin: None,
            download_tracks: Vec::new(),
            download_albums: Vec::new(),
            download_artists: Vec::new(),
            download_info: String::new(),
            album_from_downloads: false,
            covers_backfilled: false,
            catalog_view: None,
            resume_at: None,
            episode_saved_at: 0.0,
            fix: FixState::default(),
            fix_request: Arc::new(AtomicU64::new(0)),
            artists: Vec::new(),
            songs: Vec::new(),
            query: String::new(),
            scanning: false,
            rescan_pending: false,
            stations: Vec::new(),
            favorites: HashSet::new(),
            radio_tab: RADIO_TAB_POPULAR,
            radio_request: 0,
            radio_favorites: false,
            radio_country: None,
            radio_language: None,
            radio_tag: None,
            radio_codec: None,
            radio_bitrate: 0,
            radio_facets: Default::default(),
            radio_picker: -1,
            radio_picker_query: String::new(),
            radio_picker_rows: Vec::new(),
            radio_genres: [false; RADIO_GENRES.len()],
            radio_query: String::new(),
            queue: Vec::new(),
            queue_model,
            current: None,
            history: Vec::new(),
            state: PlayState::Stopped,
            position: 0.0,
            duration: None,
            stream_title: String::new(),
            rng: seed | 1,
            toast_timer: Timer::default(),
            spectrum,
            viz_bars,
            viz_peaks,
            mini_bars,
            mini_peaks,
            viz_idle: false,
            last_viz_style: -1,
            artist_image_pending: HashSet::new(),
            artist_photos: HashMap::new(),
            artist_photos_running: false,
            thumbs: HashMap::new(),
            thumb_queue: Vec::new(),
            thumb_queued: HashSet::new(),
            thumbs_loading: false,
            playlists: Vec::new(),
            current_playlist: None,
            playlist_tracks: Vec::new(),
            menu_target: (0, -1),
            menu_playlists: Vec::new(),
            menu_episode: None,
            song_selection: Vec::new(),
            full_window: None,
            planned_next: None,
            eq_gains_model: Rc::new(VecModel::from(vec![0.0f32; 10])),
            eq_aspect: 1.5,
            glass_trial: None,
            last_eq_save: std::time::Instant::now(),
            art_running: None,
            last_art_reload: std::time::Instant::now(),
            buffering_since: None,
            buffering_warned: false,
            logged_second: -1,
            listen: None,
            awake: Default::default(),
            session_saved: (std::time::Instant::now(), 0.0),
            stats_period: 0,
        }
    }

    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Initial setup once the window is visible.
    pub fn start(&mut self) {
        if let Some(ui) = self.ui() {
            ui.invoke_apply_theme(self.settings.theme);
            ui.set_volume(self.settings.volume);
            ui.set_shuffle(self.settings.shuffle);
            ui.set_repeat_mode(self.settings.repeat);
            ui.global::<Theme>().set_opacity(self.settings.opacity.clamp(0.5, 1.0));
            ui.set_viz_style(self.settings.viz_style.clamp(0, VIZ_STYLES - 1));
            ui.set_download_art(self.settings.download_art);
            ui.set_crossfade(self.settings.crossfade);
            ui.set_gapless_albums(self.settings.gapless_albums);
            ui.set_lyrics_online(self.settings.lyrics_online);
            ui.set_startup_sound(self.settings.startup_sound);
            ui.set_resume_session(self.settings.resume_session);
            ui.set_lyrics_autosave(self.settings.lyrics_autosave as i32);
            ui.set_lyrics_open(self.settings.lyrics_open);
            self.show_sort();
            ui.set_sort_ignore_articles(self.settings.sort_ignore_articles);
            ui.set_glass_available(crate::glass::AVAILABLE);
            ui.global::<Theme>().set_mobile(cfg!(target_os = "android"));
            ui.set_glass(self.settings.glass && crate::glass::AVAILABLE);
            ui.global::<Theme>().set_glass(self.settings.glass && crate::glass::AVAILABLE);
            ui.global::<Theme>().set_compact(self.settings.compact_lists);
            ui.global::<Theme>().set_double_click_play(self.settings.double_click_play);
            ui.global::<Theme>().set_scroll_titles(self.settings.scroll_titles);
            ui.global::<Theme>().set_accent_index(self.settings.accent.clamp(0, 12));
            ui.set_double_click_play(self.settings.double_click_play);
            ui.set_scroll_titles(self.settings.scroll_titles);
            ui.set_keep_awake(self.settings.keep_awake);
            ui.set_np_compact_card(self.settings.np_compact_card);
            ui.set_album_view(self.settings.album_view.clamp(0, 2));
            ui.set_artist_view(self.settings.artist_view.clamp(0, 2));
            ui.set_fullscreen_lyrics(self.settings.fullscreen_lyrics);
            ui.set_sidebar_collapsed(self.settings.sidebar_collapsed);
            ui.set_dup_hide(self.settings.hide_duplicates);
            ui.set_podcast_delete_played(self.settings.podcast_delete_played);
            ui.set_artist_info_online(self.settings.artist_info_online);
            ui.set_launch_at_startup(crate::system::launch_at_login());
            ui.set_eq_gains(ModelRc::from(self.eq_gains_model.clone()));
            ui.set_app_version(env!("CARGO_PKG_VERSION").into());
            ui.set_log_path(self.paths.log.display().to_string().into());
        }
        self.player.set_volume(self.settings.volume);
        self.player.set_crossfade(self.settings.crossfade as f64);
        self.apply_eq();
        self.favorites = self.library.favorite_uuids().unwrap_or_default();
        // "Continue where I left off": the last song, paused.
        self.restore_session();

        self.add_default_folders();

        let t = std::time::Instant::now();
        self.reload_library();
        log(format!("startup: library shown in {} ms", t.elapsed().as_millis()));
        self.refresh_folders();
        self.refresh_playlists();
        self.refresh_servers();
        self.sync_servers(false);
        self.refresh_podcasts();
        self.refresh_all_podcasts();
        self.clean_played_downloads(None);
        self.load_radio_tab(RADIO_TAB_POPULAR);
        self.refresh_now_playing();
        self.refresh_position();
        self.start_scan();
        log(format!("startup: ready in {} ms", t.elapsed().as_millis()));
    }

    /// First run: start with the OS music folder(s).
    fn add_default_folders(&mut self) {
        if self.library.folders().map(|f| f.is_empty()).unwrap_or(false) {
            for music in crate::settings::default_music_folders() {
                if music.is_dir() {
                    let _ = self.library.add_folder(&music);
                }
            }
        }
    }

    /// Android has no folder picker: ask for access to the music files
    /// (if still missing) and scan the Music and Download folders.
    #[cfg(target_os = "android")]
    pub fn find_music(&mut self) {
        if let Some(platform) = crate::android::platform() {
            platform.request_permissions();
        }
        self.add_default_folders();
        self.refresh_folders();
        self.start_scan();
    }

    pub fn set_media(&mut self, media: Media) {
        self.media = media;
        self.refresh_now_playing();
        self.refresh_play_state();
    }

    /// Remembers the window size for the next start (called on exit).
    pub fn remember_window(&mut self, width: f32, height: f32, maximized: bool) {
        self.settings.window_maximized = maximized;
        if !maximized {
            self.settings.window_width = Some(width);
            self.settings.window_height = Some(height);
        }
    }

    /// Remembers where the full window or the mini player is on the screen.
    pub fn remember_position(&mut self, mini: bool, x: i32, y: i32) {
        // Windows reports -32000 for minimized windows.
        if x <= -30000 || y <= -30000 {
            return;
        }
        if mini {
            (self.settings.mini_x, self.settings.mini_y) = (Some(x), Some(y));
        } else {
            (self.settings.window_x, self.settings.window_y) = (Some(x), Some(y));
        }
    }

    pub fn remember_mini_width(&mut self, width: f32) {
        self.settings.mini_width = Some(width);
    }

    /// Switches between the full window and the mini player.
    pub fn toggle_mini_player(&mut self) {
        let Some(ui) = self.ui() else { return };
        let window = ui.window();
        if !ui.get_mini_player() {
            if ui.get_viz_fullscreen() {
                ui.set_viz_fullscreen(false);
            }
            let size = window.size().to_logical(window.scale_factor());
            let pos = window.position();
            let maximized = window.is_maximized();
            self.full_window = Some((size.width, size.height, maximized, (!maximized).then_some((pos.x, pos.y))));
            window.set_maximized(false);
            ui.set_mini_player(true);
            crate::keep_min_size(&ui);
            // The mini player comes back where it was last, at its last width.
            let width = self.settings.mini_width.filter(|w| w.is_finite()).unwrap_or(crate::MINI_DEFAULT_WIDTH);
            let width = width.clamp(crate::MINI_WIDTH.0 as f32, crate::MINI_WIDTH.1 as f32);
            window.set_size(slint::LogicalSize::new(width, crate::mini_height(&ui) as f32));
            if let Some((x, y)) = self.settings.mini_x.zip(self.settings.mini_y) {
                window.set_position(slint::PhysicalPosition::new(x, y));
                crate::keep_on_screen(&ui);
            }
            self.settings.mini_player = true;
            log("window: mini player");
        } else {
            ui.set_mini_player(false);
            crate::keep_min_size(&ui);
            // Back to the full window's size and place (also after the app
            // was started as the mini player).
            let s = &self.settings;
            let saved = (
                s.window_width.unwrap_or(1280.0).max(960.0),
                s.window_height.unwrap_or(820.0).max(620.0),
                s.window_maximized,
                s.window_x.zip(s.window_y),
            );
            let (w, h, maximized, pos) = self.full_window.take().unwrap_or(saved);
            window.set_size(slint::LogicalSize::new(w, h));
            if let Some((x, y)) = pos {
                window.set_position(slint::PhysicalPosition::new(x, y));
                crate::keep_on_screen(&ui);
            }
            if maximized {
                window.set_maximized(true);
            }
            self.settings.mini_player = false;
            log("window: full player");
        }
        self.save_settings();
        // The mini player may show lyrics while the lyrics panel is closed.
        self.load_lyrics();
    }

    /// Shows or hides the mini player's line of lyrics.
    pub fn toggle_mini_lyrics(&mut self) {
        let Some(ui) = self.ui() else { return };
        self.settings.mini_lyrics = !self.settings.mini_lyrics;
        ui.set_mini_lyrics(self.settings.mini_lyrics);
        if ui.get_mini_player() {
            crate::keep_min_size(&ui);
            let width = ui.window().size().to_logical(ui.window().scale_factor()).width;
            ui.window().set_size(slint::LogicalSize::new(width, crate::mini_height(&ui) as f32));
        }
        self.save_settings();
        self.load_lyrics();
    }

    /// Whether lyrics are shown anywhere: the lyrics panel, or the mini
    /// player's line.
    fn lyrics_wanted(&self) -> bool {
        self.settings.lyrics_open
            || (self.settings.mini_lyrics && self.ui().is_some_and(|ui| ui.get_mini_player()))
            || (self.settings.fullscreen_lyrics && self.ui().is_some_and(|ui| ui.get_viz_fullscreen()))
    }

    pub fn save_settings(&self) {
        self.settings.save(&self.paths.settings);
    }

    fn show_toast(&mut self, message: &str) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast(message.into());
        let weak = self.ui.clone();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_secs(5), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast(SharedString::new());
            }
        });
    }

    // ------------------------------------------------------------------
    // Event pump
    // ------------------------------------------------------------------

    pub fn poll(&mut self) {
        self.tick_glass_trial();
        self.tick_sleep_timer();
        // Android may end the app without warning (low memory, swiped away):
        // keep "Continue where I left off" and the play counts up to date.
        #[cfg(target_os = "android")]
        {
            let (at, position) = self.session_saved;
            if at.elapsed() >= Duration::from_secs(10) && (self.position - position).abs() > 1.0 {
                self.session_saved = (std::time::Instant::now(), self.position);
                self.save_session();
            }
        }
        // One event at a time, so nothing is lost if handling one goes wrong.
        while let Ok(e) = self.player_events.try_recv() {
            self.on_player_event(e);
        }
        if self.state == PlayState::Buffering && !self.buffering_warned {
            if let Some(since) = self.buffering_since {
                if since.elapsed() > Duration::from_secs(12) {
                    self.buffering_warned = true;
                    log("ui: still buffering after 12 s");
                    self.show_toast("Still buffering… if this persists, please share the log file");
                }
            }
        }
        let jobs: Vec<Bg> = self.bg_rx.try_iter().collect();
        for j in jobs {
            self.on_background(j);
        }
        let keys: Vec<MediaCmd> = self.media_rx.try_iter().collect();
        for k in keys {
            self.on_media_key(k);
        }
        // Android: the user just allowed (or refused) access to the music.
        #[cfg(target_os = "android")]
        {
            if crate::android::take_permissions_changed() {
                log("android: permissions answered, scanning again");
                self.add_default_folders();
                self.refresh_folders();
                self.start_scan();
            }
        }
    }

    /// Advances the visualizer animation (called ~30 times per second).
    pub fn tick_visualizer(&mut self) {
        let active = self.spectrum.update();
        let style_changed = self.update_viz_paths(active);
        if !active && self.viz_idle && !style_changed {
            return; // already drawn at rest
        }
        self.viz_idle = !active;
        let bars = self.spectrum.bars();
        let peaks = self.spectrum.peaks();
        for (i, v) in bars.iter().enumerate() {
            self.viz_bars.set_row_data(i, *v);
        }
        for (i, v) in peaks.iter().enumerate() {
            self.viz_peaks.set_row_data(i, *v);
        }
        for i in 0..self.mini_bars.row_count() {
            let group = |s: &[f32]| s.iter().skip(4 * i).take(4).cloned().fold(0.0f32, f32::max);
            self.mini_bars.set_row_data(i, group(bars));
            self.mini_peaks.set_row_data(i, group(peaks));
        }
    }

    /// Computes the path-based visualizer styles when one is on screen.
    /// Returns whether the style changed since the last frame.
    fn update_viz_paths(&mut self, active: bool) -> bool {
        let Some(ui) = self.ui() else { return false };
        let style = ui.get_viz_style();
        let changed = style != self.last_viz_style;
        self.last_viz_style = style;
        let visible = ui.get_viz_fullscreen() || ui.get_page() == 6;
        if !visible || style < 2 || (!active && !changed && self.viz_idle) {
            return changed;
        }
        let bars = self.spectrum.bars();
        let width = 1000.0 * ui.global::<VizInfo>().get_aspect().max(0.2);
        match style {
            2 => {
                let (area, line) = wave_paths(bars, width);
                ui.set_viz_path_a(area.into());
                ui.set_viz_path_b(line.into());
            }
            3 => ui.set_viz_path_a(scope_path(&self.spectrum.waveform(600), width).into()),
            5 => ui.set_viz_path_a(blocks_path(bars, width).into()),
            6 => ui.set_viz_path_a(rings_path(bars).into()),
            7 => {
                let (area, line) = mountains_paths(bars, width);
                ui.set_viz_path_a(area.into());
                ui.set_viz_path_b(line.into());
            }
            8 => ui.set_viz_path_a(bloom_path(bars).into()),
            _ => ui.set_viz_path_a(radial_path(bars).into()),
        }
        changed
    }

    fn apply_eq(&mut self) {
        let settings = EqSettings {
            enabled: self.settings.eq_enabled,
            gains: self.settings.eq_gains,
            preamp_db: self.settings.eq_preamp,
        };
        self.player.set_equalizer(settings);
        for (i, g) in self.settings.eq_gains.iter().enumerate() {
            if self.eq_gains_model.row_data(i) != Some(*g) {
                self.eq_gains_model.set_row_data(i, *g);
            }
        }
        let curve = eq_curve(&self.settings.eq_gains, self.eq_aspect);
        if let Some(ui) = self.ui() {
            ui.set_eq_enabled(self.settings.eq_enabled);
            ui.set_eq_preset(self.settings.eq_preset);
            ui.set_eq_preamp(self.settings.eq_preamp);
            ui.set_eq_open(self.settings.eq_open);
            ui.set_eq_bands(if self.settings.eq_bands == 10 { 10 } else { 8 });
            ui.set_eq_curve(curve.into());
        }
        // Dragging sends many changes: save at most once a second (and on exit).
        if self.last_eq_save.elapsed() > Duration::from_secs(1) {
            self.last_eq_save = std::time::Instant::now();
            self.save_settings();
        }
    }

    pub fn set_eq_aspect(&mut self, aspect: f32) {
        if aspect.is_finite() && aspect > 0.0 && (aspect - self.eq_aspect).abs() > 0.001 {
            self.eq_aspect = aspect;
            let curve = eq_curve(&self.settings.eq_gains, aspect);
            if let Some(ui) = self.ui() {
                ui.set_eq_curve(curve.into());
            }
        }
    }

    pub fn set_eq_open(&mut self, open: bool) {
        self.settings.eq_open = open;
        if let Some(ui) = self.ui() {
            ui.set_eq_open(open);
        }
        self.save_settings();
    }

    pub fn set_eq_preamp(&mut self, db: f32) {
        self.settings.eq_preamp = ((db * 2.0).round() / 2.0).clamp(-12.0, 12.0);
        self.settings.eq_enabled = true;
        self.apply_eq();
    }

    pub fn reset_eq(&mut self) {
        self.settings.eq_preamp = 0.0;
        self.select_eq_preset(0);
    }

    pub fn set_eq_enabled(&mut self, enabled: bool) {
        self.settings.eq_enabled = enabled;
        self.apply_eq();
    }

    pub fn select_eq_preset(&mut self, preset: i32) {
        if let Some(gains) = EQ_PRESETS.get(preset.max(0) as usize) {
            self.settings.eq_gains = *gains;
            self.settings.eq_preset = preset;
            self.settings.eq_enabled = true;
            self.apply_eq();
        }
    }

    /// Phone: 8 or 10 equalizer bands. Going to 8 lines the outer bands up
    /// with their neighbours, as they follow them from then on.
    pub fn set_eq_bands(&mut self, bands: i32) {
        self.settings.eq_bands = if bands == 10 { 10 } else { 8 };
        if self.settings.eq_bands == 8 {
            let g = &mut self.settings.eq_gains;
            if g[0] != g[1] || g[9] != g[8] {
                g[0] = g[1];
                g[9] = g[8];
                self.settings.eq_preset = -1;
            }
        }
        self.apply_eq();
        self.save_settings();
    }

    pub fn set_eq_band(&mut self, band: usize, gain: f32) {
        if band < 10 {
            let gain = (gain * 2.0).round() / 2.0; // 0.5 dB steps
            self.settings.eq_gains[band] = gain;
            // 8 bands (phone): 31 Hz follows 62 Hz, 16 kHz follows 8 kHz.
            if self.settings.eq_bands != 10 && self.ui().is_some_and(|ui| ui.global::<Theme>().get_phone()) {
                match band {
                    1 => self.settings.eq_gains[0] = gain,
                    8 => self.settings.eq_gains[9] = gain,
                    _ => {}
                }
            }
            self.settings.eq_preset = -1;
            self.settings.eq_enabled = true;
            self.apply_eq();
        }
    }

    pub fn set_compact_lists(&mut self, compact: bool) {
        self.settings.compact_lists = compact;
        self.save_settings();
    }

    pub fn set_viz_style(&mut self, style: i32) {
        self.settings.viz_style = style;
        self.save_settings();
    }

    fn on_player_event(&mut self, event: PlayerEvent) {
        match &event {
            PlayerEvent::Position { position, .. } => {
                // About once per second is enough for the log.
                let second = position.floor() as i64;
                if second != self.logged_second {
                    self.logged_second = second;
                    log(format!("ui: event {event:?}"));
                }
            }
            _ => log(format!("ui: event {event:?}")),
        }
        match event {
            PlayerEvent::State(s) => {
                if s == PlayState::Buffering {
                    self.buffering_since = Some(std::time::Instant::now());
                    self.buffering_warned = false;
                }
                self.state = s;
                self.refresh_play_state();
                if s == PlayState::Playing {
                    self.resume_episode();
                }
            }
            PlayerEvent::Position { position, duration } => {
                self.note_listening(position);
                self.position = position;
                if duration.is_some() {
                    self.duration = duration;
                }
                self.refresh_position();
                self.update_lyrics_line();
                self.track_episode_progress();
            }
            PlayerEvent::Advanced => {
                // Gapless: the engine already started the planned next track.
                if let Some(next) = self.planned_next.take() {
                    if let Some(cur) = self.current {
                        self.history.push(cur);
                    }
                    if let Some(item) = self.queue.get(next).cloned() {
                        self.start_listen(&item);
                    }
                    self.mark_current(Some(next));
                    self.position = 0.0;
                    self.stream_title.clear();
                    self.duration = match self.queue.get(next) {
                        Some(Item::Track(t)) => Some(t.duration_secs()).filter(|d| *d > 0.0),
                        _ => None,
                    };
                    self.refresh_now_playing();
                    self.refresh_position();
                    self.update_next();
                }
            }
            PlayerEvent::Ended => {
                if self.sleep == Sleep::EndOfSong {
                    log("sleep timer: the song ended, stopping");
                    self.set_sleep(Sleep::Off);
                    self.player.stop();
                    self.state = PlayState::Stopped;
                    self.refresh_play_state();
                    self.show_toast("Sleep timer: stopped after the song");
                } else if matches!(self.current_item(), Some(Item::Station(_))) {
                    self.state = PlayState::Stopped;
                    self.refresh_play_state();
                } else {
                    self.next(true);
                }
            }
            PlayerEvent::StreamTitle(title) => {
                self.stream_title = title;
                self.refresh_now_playing();
            }
            PlayerEvent::Error(message) => self.show_toast(&message),
        }
    }

    fn on_background(&mut self, job: Bg) {
        match job {
            Bg::Thumbs(done) => self.on_thumbs(done),
            Bg::ArtistPhotos(photos) => self.on_artist_photos(photos),
            Bg::ArtistPhotosDone => self.artist_photos_running = false,
            Bg::ArtistInfo { name, info } => self.on_artist_info(&name, info),
            Bg::ThumbsDone => {
                self.thumbs_loading = false;
                self.load_thumbs();
            }
            Bg::ScanProgress(n) => {
                if let Some(ui) = self.ui() {
                    ui.set_library_status(format!("Scanning… {} found", plural(n, "file", "files")).into());
                }
                // Show music as it arrives on big first scans.
                if n > 0 && n % 1000 == 0 {
                    self.reload_library();
                }
            }
            Bg::ScanDone(result) => {
                self.scanning = false;
                if let Some(ui) = self.ui() {
                    ui.set_scanning(false);
                }
                match result {
                    Ok(_) => {
                        self.reload_library();
                        let n = self.library.track_count().unwrap_or(0) as usize;
                        if let Some(ui) = self.ui() {
                            ui.set_library_status(format!("{} in library", plural(n, "song", "songs")).into());
                        }
                    }
                    Err(e) => {
                        if let Some(ui) = self.ui() {
                            ui.set_library_status("Scan failed".into());
                        }
                        self.show_toast(&format!("Library scan failed: {e}"));
                    }
                }
                if self.rescan_pending {
                    self.rescan_pending = false;
                    self.start_scan();
                } else {
                    self.start_art_fetch();
                }
            }
            Bg::ArtFound => {
                // Show new covers as they arrive, without reloading too often.
                if self.last_art_reload.elapsed() > Duration::from_secs(3) {
                    self.last_art_reload = std::time::Instant::now();
                    self.reload_library();
                }
            }
            Bg::ArtistImage { artist, path } => {
                self.artist_image_pending.remove(&artist);
                if let Some(p) = &path {
                    self.on_artist_photos(vec![(artist.clone(), p.clone())]);
                }
                // A local artist.jpg, if the song has one, stays in front of
                // a downloaded photo.
                let current = match self.current_item() {
                    Some(Item::Track(t)) => {
                        t.grouping_artist() == artist
                            && (t.is_remote() || scanner::local_artist_image(&t.path).is_none())
                    }
                    _ => false,
                };
                if current {
                    self.show_backdrop(path);
                }
            }
            Bg::ArtDone(found) => {
                self.art_running = None;
                if found > 0 {
                    self.reload_library();
                    log(format!("art: downloaded {found} covers"));
                }
            }
            Bg::FixResults { request, result } => self.on_fix_results(request, result),
            Bg::ServerConnected(result) => self.on_server_connected(result),
            Bg::PlexWaiting { login, code, opened } => self.on_plex_waiting(login, code, opened),
            Bg::PlexApproved { login } => {
                if login == self.plex_login.load(Ordering::SeqCst) {
                    if let Some(ui) = self.ui() {
                        ui.set_server_dialog_status("Signed in to Plex. Connecting to your server…".into());
                    }
                }
            }
            Bg::PlexFound { request, found } => self.on_plex_found(request, found),
            Bg::PlexStatus { login, text } => {
                if login == self.plex_login.load(Ordering::SeqCst) {
                    if let Some(ui) = self.ui() {
                        ui.set_server_dialog_status(text.into());
                    }
                }
            }
            Bg::ServerSearch { request, tracks } => self.on_server_search(request, tracks),
            Bg::Lyrics { track, lyrics, failed } => self.on_lyrics(track, lyrics, failed),
            Bg::PodcastResults { request, result } => self.on_podcast_results(request, result),
            Bg::PodcastSubscribed { feed, result } => self.on_podcast_subscribed(feed, result),
            Bg::PodcastPreview { feed, result } => self.on_podcast_preview(feed, result),
            Bg::PodcastRefreshed { feed, result } => self.on_podcast_refreshed(feed, result),
            Bg::EpisodeDownload { key, progress } => self.on_episode_download(key, progress),
            Bg::EpisodeDownloaded { key, result } => self.on_episode_downloaded(key, result),
            Bg::SongDownloaded { track, result } => self.on_song_downloaded(track, result),
            Bg::DownloadCovers => self.refresh_downloads_page(),
            Bg::ServerAlbums { request, key, result } => {
                if request != self.server_request.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(list) => {
                        log(format!("servers: {} albums loaded", list.len()));
                        // Online catalogs are browsed, never added to the library.
                        let catalog = self.settings.catalogs.iter().any(|c| server_key(c) == key);
                        // Also what the library knows about this server.
                        if !catalog {
                            if let Err(e) = self.library.replace_server_albums(&key, &list, unix_now()) {
                                log(format!("servers: could not save albums: {e:#}"));
                            }
                        }
                        self.server.cache.insert(key, list);
                        self.show_server_albums();
                        if !catalog {
                            self.reload_library();
                        }
                    }
                    Err(e) => {
                        if let Some(ui) = self.ui() {
                            ui.set_server_loading(false);
                            ui.set_server_status(e.into());
                        }
                    }
                }
            }
            Bg::ServerCover { key, id, path } => self.on_server_cover(key, id, path),
            Bg::StationLogo { url } => self.on_station_logo(url),
            Bg::ServerSynced { key, result } => self.on_server_synced(key, result),
            Bg::ServerSongs { key, tracks } => self.on_server_songs(key, tracks),
            Bg::CatalogSearch { request, result } => {
                if request != self.server_request.load(Ordering::Relaxed) || !self.server.catalog {
                    return;
                }
                match result {
                    Ok(list) => {
                        let status = if list.is_empty() { "Nothing found".to_string() } else { plural(list.len(), "result", "results") };
                        self.show_album_cards(list, status);
                    }
                    Err(e) => {
                        if let Some(ui) = self.ui() {
                            ui.set_server_loading(false);
                            ui.set_server_status(e.into());
                        }
                    }
                }
            }
            Bg::CatalogConnected(result) => self.on_catalog_connected(result),
            Bg::CatalogView { key, query, result } => self.on_catalog_view(key, query, result),
            Bg::ServerTracks { request, album, result } => {
                if request != self.server_request.load(Ordering::Relaxed) || !self.album_from_server {
                    return;
                }
                match result {
                    Ok(tracks) => {
                        let shown = self.server_album(&album, &tracks);
                        self.show_album_tracks(shown, tracks);
                    }
                    Err(e) => {
                        if let Some(ui) = self.ui() {
                            ui.set_album_info(format!("Could not load the songs: {e}").into());
                        }
                    }
                }
            }
            Bg::FixThumb { request, index, path } => {
                if request != self.fix_request.load(Ordering::Relaxed) {
                    return;
                }
                let (thumb, has) = self.cover(&Some(path.clone()));
                if let Some(row) = self.fix.rows.get_mut(index) {
                    row.thumb = thumb;
                    row.has_thumb = has;
                }
                if self.fix.selected == Some(index) && self.fix.local_cover.is_none() {
                    self.set_fix_preview(Some(path));
                }
                self.push_fix_rows();
            }
            Bg::FixSaved(result) => {
                self.fix.saving = false;
                match result {
                    Ok((artist, album, has_cover)) => {
                        self.close_fix_dialog();
                        self.reload_library();
                        if let Some(a) = self.albums.iter().find(|a| a.artist == artist && a.title == album).cloned() {
                            self.show_album(a);
                        }
                        self.show_toast(if has_cover { "Album info and cover updated" } else { "Album info updated" });
                    }
                    Err(e) => {
                        if let Some(ui) = self.ui() {
                            ui.set_fix_busy(false);
                            ui.set_fix_status(format!("Could not save: {e}").into());
                        }
                    }
                }
            }
            Bg::RadioFacets { kind, result } => self.radio_facets_loaded(kind, result),
            Bg::Stations { request, result } => {
                if request != self.radio_request {
                    return; // a newer request superseded this one
                }
                match result {
                    Ok(list) => {
                        let status = if list.is_empty() { "No stations found".to_string() } else { plural(list.len(), "station", "stations") };
                        self.set_stations(list, status);
                    }
                    Err(e) => self.set_stations(Vec::new(), e),
                }
            }
        }
    }

    fn on_media_key(&mut self, cmd: MediaCmd) {
        match cmd {
            MediaCmd::Play => match self.state {
                PlayState::Paused => self.player.play(),
                PlayState::Stopped => self.toggle_play(),
                _ => {}
            },
            MediaCmd::Pause => {
                if matches!(self.state, PlayState::Playing | PlayState::Buffering) {
                    self.toggle_play();
                }
            }
            MediaCmd::Toggle => self.toggle_play(),
            MediaCmd::Next => self.next(false),
            MediaCmd::Previous => self.previous(),
            MediaCmd::Stop => {
                // Android: the app was swiped away; it ends right after this.
                self.finish_listen();
                self.save_session();
                self.player.stop();
            }
            MediaCmd::SeekTo(secs) => {
                if matches!(self.current_item(), Some(Item::Track(_))) {
                    self.player.seek(secs);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Library
    // ------------------------------------------------------------------

    /// A full-size image (cover or artist photo). Only the last
    /// [`COVER_CACHE`] are kept, so memory doesn't grow with every artist played.
    fn cover(&mut self, path: &Option<PathBuf>) -> (Image, bool) {
        let Some(path) = path else { return (Image::default(), false) };
        if let Some(i) = self.cover_order.iter().position(|p| p == path) {
            let p = self.cover_order.remove(i).unwrap_or_else(|| path.clone());
            self.cover_order.push_back(p);
        } else {
            let img = decode_cover(path).map(Image::from_rgba8);
            self.covers.insert(path.clone(), img);
            self.cover_order.push_back(path.clone());
            while self.cover_order.len() > COVER_CACHE {
                if let Some(old) = self.cover_order.pop_front() {
                    self.covers.remove(&old);
                }
            }
        }
        match self.covers.get(path) {
            Some(Some(img)) => (img.clone(), true),
            _ => (Image::default(), false),
        }
    }

    /// An album cover for lists. Decoding big covers takes long, so ones not
    /// loaded yet are handed to the cover thread and show up when ready.
    /// A grid picture if it's decoded already. Which ones are decoded is
    /// decided by [`Self::sync_thumbs`] (what's on screen).
    fn thumb(&mut self, path: &Option<PathBuf>) -> (Image, bool) {
        match path.as_ref().and_then(|p| self.thumbs.get(p)) {
            Some(Some(img)) => (img.clone(), true),
            _ => (Image::default(), false),
        }
    }

    /// The pictures that should be in memory, most important first: the
    /// open album's cover, then the cards on screen (and a screen's margin)
    /// of the Albums or Artists grid.
    fn wanted_thumbs(&self) -> Vec<PathBuf> {
        let mut wanted: Vec<PathBuf> = Vec::new();
        if let Some(p) = self.open_album.as_ref().and_then(|a| a.cover.clone()) {
            wanted.push(p);
        }
        if let Some(p) = self.open_artist.as_ref().and_then(|a| self.artist_picture(a)) {
            wanted.push(p);
        }
        if let (0, Some((a, b))) = (self.page, self.album_range) {
            wanted.extend(self.albums.iter().take(b + 1).skip(a).filter_map(|al| al.cover.clone()));
        }
        if let (1, Some((a, b))) = (self.page, self.artist_range) {
            wanted.extend(self.artists.iter().take(b + 1).skip(a).filter_map(|ar| self.artist_picture(ar)));
        }
        if self.page == PAGE_DOWNLOADS {
            for p in self.download_tracks.iter().filter_map(|t| t.cover.clone()) {
                if !wanted.contains(&p) {
                    wanted.push(p);
                }
            }
        }
        wanted
    }

    /// Keeps only the wanted pictures in memory: drops the others (also from
    /// the grids) and starts decoding the missing ones.
    fn sync_thumbs(&mut self) {
        let wanted_list = self.wanted_thumbs();
        let wanted: HashSet<PathBuf> = wanted_list.iter().cloned().collect();
        let dropped: HashSet<PathBuf> = self.thumbs.keys().filter(|p| !wanted.contains(*p)).cloned().collect();
        if !dropped.is_empty() {
            for p in &dropped {
                self.thumbs.remove(p);
            }
            if let Some(ui) = self.ui() {
                let albums = ui.get_albums();
                for (i, a) in self.albums.iter().enumerate() {
                    if a.cover.as_ref().is_some_and(|p| dropped.contains(p)) {
                        if let Some(mut row) = albums.row_data(i).filter(|r| r.has_cover) {
                            row.cover = Image::default();
                            row.has_cover = false;
                            albums.set_row_data(i, row);
                        }
                    }
                }
                let artists = ui.get_artists();
                for (i, a) in self.artists.iter().enumerate() {
                    if self.artist_picture(a).is_some_and(|p| dropped.contains(&p)) {
                        if let Some(mut row) = artists.row_data(i).filter(|r| r.has_image) {
                            row.image = Image::default();
                            row.has_image = false;
                            row.pending = true;
                            artists.set_row_data(i, row);
                        }
                    }
                }
            }
        }
        // Decode what's missing (on screen first); forget queued pictures
        // that scrolled away before their turn.
        self.thumb_queue.retain(|p| wanted.contains(p));
        // (Pictures being decoded right now are dropped when they arrive.)
        self.thumb_queued.retain(|p| wanted.contains(p));
        for p in wanted_list {
            if !self.thumbs.contains_key(&p) && self.thumb_queued.insert(p.clone()) {
                self.thumb_queue.push(p);
            }
        }
        self.load_thumbs();
    }

    /// Albums `first..=last` are on screen in the Albums grid.
    pub fn set_album_range(&mut self, first: i32, last: i32) {
        // Only the Albums page shows this grid.
        self.page = 0;
        self.album_range = Self::with_margin(first, last);
        self.sync_thumbs();
    }

    /// Artists `first..=last` are on screen in the Artists grid.
    pub fn set_artist_range(&mut self, first: i32, last: i32) {
        // Only the Artists page shows this grid.
        if self.page != 1 {
            self.page_changed(1);
        }
        self.artist_range = Self::with_margin(first, last);
        self.sync_thumbs();
    }

    /// A visible range plus one screenful above and below it.
    fn with_margin(first: i32, last: i32) -> Option<(usize, usize)> {
        if last < first || last < 0 {
            return None;
        }
        let (first, last) = (first.max(0) as usize, last as usize);
        let span = last - first + 1;
        Some((first.saturating_sub(span), last + span))
    }

    /// Starts the cover thread for the covers waiting, if it isn't running.
    fn load_thumbs(&mut self) {
        if self.thumbs_loading || self.thumb_queue.is_empty() {
            return;
        }
        self.thumbs_loading = true;
        let paths = std::mem::take(&mut self.thumb_queue);
        let (tx, dir) = (self.bg_tx.clone(), self.paths.thumbs.clone());
        thread::spawn(move || {
            // Small chunks, so the cards on screen fill in quickly.
            for chunk in paths.chunks(6) {
                let done: Vec<_> = chunk.iter().map(|p| (p.clone(), decode_thumb(p, &dir))).collect();
                if tx.send(Bg::Thumbs(done)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Bg::ThumbsDone);
        });
    }

    /// Puts covers from the cover thread into the album grid and album page.
    fn on_thumbs(&mut self, done: Vec<(PathBuf, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)>) {
        let mut ready: HashSet<PathBuf> = HashSet::new();
        let mut failed: HashSet<PathBuf> = HashSet::new();
        // Pictures that scrolled away (or whose page was left) meanwhile are dropped.
        let wanted: HashSet<PathBuf> = self.wanted_thumbs().into_iter().collect();
        for (path, pixels) in done {
            self.thumb_queued.remove(&path);
            if !wanted.contains(&path) {
                continue;
            }
            let img = pixels.map(Image::from_rgba8);
            if img.is_some() {
                ready.insert(path.clone());
            } else {
                failed.insert(path.clone());
            }
            self.thumbs.insert(path, img);
        }
        if ready.is_empty() && failed.is_empty() {
            return;
        }
        let Some(ui) = self.ui() else { return };
        if self.page == PAGE_DOWNLOADS {
            self.render_downloads();
        }
        let model = ui.get_albums();
        for (i, a) in self.albums.iter().enumerate() {
            let Some(path) = a.cover.as_ref().filter(|p| ready.contains(*p)) else { continue };
            if let (Some(mut row), Some(Some(img))) = (model.row_data(i), self.thumbs.get(path)) {
                row.cover = img.clone();
                row.has_cover = true;
                model.set_row_data(i, row);
            }
        }
        let artists = ui.get_artists();
        for i in 0..if self.artist_pictures { self.artists.len() } else { 0 } {
            let Some(path) = self.artist_picture(&self.artists[i]) else { continue };
            if failed.contains(&path) {
                // No picture after all: show the initial.
                if let Some(mut row) = artists.row_data(i).filter(|r| r.pending) {
                    row.pending = false;
                    artists.set_row_data(i, row);
                }
                continue;
            }
            if !ready.contains(&path) {
                continue;
            }
            if let (Some(mut row), Some(Some(img))) = (artists.row_data(i), self.thumbs.get(&path)) {
                row.image = img.clone();
                row.has_image = true;
                row.pending = false;
                artists.set_row_data(i, row);
            }
        }
        if let Some(path) = self.open_artist.as_ref().and_then(|a| self.artist_picture(a)).filter(|p| ready.contains(p)) {
            if let Some(Some(img)) = self.thumbs.get(&path) {
                ui.set_artist_image(img.clone());
                ui.set_artist_has_image(true);
            }
        }
        if let Some(path) = self.open_album.as_ref().and_then(|a| a.cover.clone()).filter(|p| ready.contains(p)) {
            if let Some(Some(img)) = self.thumbs.get(&path) {
                let mut item = ui.get_album();
                item.cover = img.clone();
                item.has_cover = true;
                ui.set_album(item);
            }
        }
    }

    fn album_item(&mut self, a: &Album) -> AlbumItem {
        let (cover, has_cover) = self.thumb(&a.cover);
        AlbumItem {
            key: album_key(&a.artist, &a.title).into(),
            title: a.title.as_str().into(),
            artist: a.artist.as_str().into(),
            year: if a.year > 0 { a.year.to_string().into() } else { SharedString::new() },
            cover,
            has_cover,
            source: SharedString::new(),
        }
    }

    /// Like `album_item`, but only uses a cover that is already loaded.
    fn album_item_lazy(&self, a: &Album) -> AlbumItem {
        let loaded = a.cover.as_ref().and_then(|p| self.covers.get(p).cloned().flatten());
        AlbumItem {
            key: album_key(&a.artist, &a.title).into(),
            title: a.title.as_str().into(),
            artist: a.artist.as_str().into(),
            year: if a.year > 0 { a.year.to_string().into() } else { SharedString::new() },
            has_cover: loaded.is_some(),
            cover: loaded.unwrap_or_default(),
            source: SharedString::new(),
        }
    }

    fn track_item(&self, t: &Track, number: String) -> TrackItem {
        TrackItem {
            offline: self.offline_state(t),
            key: track_key(t).into(),
            number: number.into(),
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            album: t.album.as_str().into(),
            duration: if t.duration_ms > 0 { format_time(t.duration_secs()).into() } else { SharedString::new() },
            selected: false,
            art: Image::default(),
            has_art: false,
        }
    }

    /// Rows of the Songs page, with the picked songs marked.
    fn song_items(&self) -> Vec<TrackItem> {
        self.songs
            .iter()
            .enumerate()
            .map(|(i, t)| TrackItem { selected: self.is_song_selected(t), ..self.track_item(t, (i + 1).to_string()) })
            .collect()
    }

    fn is_song_selected(&self, t: &Track) -> bool {
        self.song_selection.iter().any(|s| s.path == t.path)
    }

    /// Albums for the Music views: the local ones and the saved server
    /// albums, as chosen by the source chips, the artist and the search.
    fn library_albums(&self, artist: Option<&str>) -> Vec<(Album, Option<(String, ServerAlbum)>)> {
        if let Some(view) = self.shown_catalog() {
            return view
                .albums
                .iter()
                .filter(|sa| artist.is_none_or(|n| sa.artist.eq_ignore_ascii_case(n)))
                .map(|sa| {
                    let album = Album { title: sa.title.clone(), artist: sa.artist.clone(), year: sa.year, ..Default::default() };
                    (album, Some((view.key.clone(), sa.clone())))
                })
                .collect();
        }
        let q = Some(self.query.as_str()).filter(|q| !q.is_empty());
        let mut out: Vec<(Album, Option<(String, ServerAlbum)>)> = Vec::new();
        if !matches!(self.music_source, MusicSource::Server(_)) {
            out.extend(self.library.albums_matching(artist, q).unwrap_or_default().into_iter().map(|a| (a, None)));
        }
        if self.music_source != MusicSource::Phone {
            let only = match &self.music_source {
                MusicSource::Server(k) => Some(k.as_str()),
                _ => None,
            };
            let known: HashSet<String> = self.settings.servers.iter().map(server_key).collect();
            for (key, sa) in self.library.server_albums(only, artist, q).unwrap_or_default() {
                if !known.contains(&key) {
                    continue;
                }
                let album = Album {
                    title: sa.title.clone(),
                    artist: sa.artist.clone(),
                    year: sa.year,
                    // The cover is looked up when the album scrolls into view.
                    ..Default::default()
                };
                out.push((album, Some((key, sa))));
            }
            if only.is_none() {
                // Local and server albums together, sorted the same way.
                out.sort_by_cached_key(|(a, _)| (a.artist.to_lowercase(), a.year, a.title.to_lowercase()));
            }
        }
        if !matches!(self.music_source, MusicSource::Server(_)) {
            // Downloaded songs are on the phone too: their albums, unless
            // the album is already listed (from the library or a server).
            let mut seen: HashSet<(String, String)> =
                out.iter().map(|(a, _)| (a.artist.to_lowercase(), a.title.to_lowercase())).collect();
            let artist = artist.map(str::to_lowercase);
            for a in downloaded_albums(&self.downloaded_library()) {
                if artist.as_ref().is_some_and(|n| *n != a.artist.to_lowercase()) {
                    continue;
                }
                if seen.insert((a.artist.to_lowercase(), a.title.to_lowercase())) {
                    out.push((a, None));
                }
            }
        }
        out
    }

    /// The online catalog chosen in "Show music from", if one is.
    fn source_catalog(&self) -> Option<ServerConfig> {
        let MusicSource::Server(k) = &self.music_source else { return None };
        self.settings.catalogs.iter().find(|c| &server_key(c) == k).cloned()
    }

    /// What the chosen online catalog shows now (once it has arrived).
    fn shown_catalog(&self) -> Option<&CatalogView> {
        let MusicSource::Server(k) = &self.music_source else { return None };
        if !self.settings.catalogs.iter().any(|c| &server_key(c) == k) {
            return None;
        }
        static EMPTY: std::sync::OnceLock<CatalogView> = std::sync::OnceLock::new();
        Some(self.catalog_view.as_ref().filter(|v| &v.key == k).unwrap_or_else(|| EMPTY.get_or_init(CatalogView::default)))
    }

    /// Asks the chosen online catalog for its music (what's popular, or
    /// what matches the search), unless that is shown already.
    fn fetch_catalog_view(&mut self) {
        let Some(cfg) = self.source_catalog() else { return };
        let key = server_key(&cfg);
        let query = if self.query.chars().count() < 2 { String::new() } else { self.query.clone() };
        if self.catalog_view.as_ref().is_some_and(|v| v.key == key && v.query == query) {
            return;
        }
        // Shown again once it arrives; the old list is kept until then.
        self.catalog_view = Some(CatalogView { key: key.clone(), query: query.clone(), ..self.catalog_view.clone().filter(|v| v.key == key).unwrap_or_default() });
        self.show_toast(&format!("Loading {}…", cfg.name));
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = (|| -> anyhow::Result<(Vec<ServerAlbum>, Vec<Track>)> {
                let albums = if query.is_empty() {
                    unitn_core::catalogs::popular(&cfg)?
                } else {
                    unitn_core::catalogs::search(&cfg, &query)?
                };
                // The songs: the list of popular or matching songs first.
                let songs = match albums.iter().find(|a| a.id.starts_with('@')) {
                    Some(list) => unitn_core::catalogs::album_tracks(&cfg, list)?,
                    None if !query.is_empty() => unitn_core::catalogs::search_tracks(&cfg, &query)?,
                    None => Vec::new(),
                };
                Ok((albums, songs))
            })()
            .map_err(|e| {
                log(format!("catalogs: {} for the Music views failed: {e:#}", cfg.name));
                format!("{e:#}")
            });
            let _ = tx.send(Bg::CatalogView { key, query, result });
        });
    }

    fn on_catalog_view(&mut self, key: String, query: String, result: Result<(Vec<ServerAlbum>, Vec<Track>), String>) {
        if !self.catalog_view.as_ref().is_some_and(|v| v.key == key && v.query == query) {
            return;
        }
        match result {
            Ok((albums, songs)) => {
                self.catalog_view = Some(CatalogView { key, query, albums, songs });
                self.reload_library();
            }
            Err(e) => {
                // Asked again when the search changes or the source is chosen again.
                self.catalog_view = Some(CatalogView { key, query, ..Default::default() });
                self.reload_library();
                self.show_toast(&format!("Could not load: {e}"));
            }
        }
    }

    /// The downloaded songs (server and online songs kept on the phone for
    /// listening offline) that match the search.
    fn downloaded_library(&self) -> Vec<Track> {
        let q = self.query.trim().to_lowercase();
        downloads::load_index(&self.paths.songs)
            .into_iter()
            .filter(|t| {
                q.is_empty()
                    || [&t.title, &t.artist, &t.album, &t.album_artist].iter().any(|f| f.to_lowercase().contains(&q))
            })
            .collect()
    }

    /// Adds the downloaded songs not in `out` yet: they are on the phone and
    /// play from their files.
    fn add_downloaded_songs(&self, out: &mut Vec<Track>) {
        // A song saved in the Music folder may be in the library already
        // (found there by the scan): listed once.
        let listed: HashSet<PathBuf> = out.iter().map(|t| t.path.clone()).collect();
        let files: HashMap<PathBuf, PathBuf> = downloads::load_entries(&self.paths.songs).into_iter().map(|(t, f)| (t.path, f)).collect();
        out.extend(
            self.downloaded_library()
                .into_iter()
                .filter(|t| !listed.contains(&t.path) && !files.get(&t.path).is_some_and(|f| listed.contains(f))),
        );
    }

    /// Downloaded songs of an album shown in the Music views (its artist and
    /// title as `downloaded_albums` gives them).
    fn downloaded_album_tracks(&self, album: &Album) -> Vec<Track> {
        let mut tracks: Vec<Track> = downloads::load_index(&self.paths.songs)
            .into_iter()
            .filter(|t| {
                let (who, title) = download_album_of(t);
                who.eq_ignore_ascii_case(&album.artist) && title.eq_ignore_ascii_case(&album.title)
            })
            .collect();
        tracks.sort_by_key(|t| (t.disc_no, t.track_no));
        tracks
    }

    /// Artists for the Music views, local and from server albums.
    fn library_artists(&self) -> Vec<Artist> {
        if let Some(view) = self.shown_catalog() {
            // The artists of the albums and songs found there.
            let mut out: Vec<Artist> = Vec::new();
            let albums = view.albums.iter().filter(|a| !a.id.starts_with('@')).map(|a| (a.artist.as_str(), 1, 0));
            let songs = view.songs.iter().map(|t| (t.artist.as_str(), 0, 1));
            for (name, albums, songs) in albums.chain(songs).filter(|(n, _, _)| !n.is_empty()) {
                match out.iter_mut().find(|a| a.name.eq_ignore_ascii_case(name)) {
                    Some(a) => {
                        a.album_count += albums;
                        a.track_count += songs;
                    }
                    None => out.push(Artist { name: name.to_string(), album_count: albums, track_count: songs, ..Default::default() }),
                }
            }
            out.sort_by_cached_key(|a| a.name.to_lowercase());
            return out;
        }
        let mut by_name: Vec<Artist> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut add = |a: Artist, by_name: &mut Vec<Artist>| {
            let k = a.name.to_lowercase();
            match index.get(&k) {
                Some(&i) => {
                    by_name[i].album_count += a.album_count;
                    by_name[i].track_count += a.track_count;
                }
                None => {
                    index.insert(k, by_name.len());
                    by_name.push(a);
                }
            }
        };
        if !matches!(self.music_source, MusicSource::Server(_)) {
            for a in self.library.artists().unwrap_or_default() {
                add(a, &mut by_name);
            }
        }
        if self.music_source != MusicSource::Phone {
            let only = match &self.music_source {
                MusicSource::Server(k) => Some(k.as_str()),
                _ => None,
            };
            let known: HashSet<String> = self.settings.servers.iter().map(server_key).collect();
            let saved = self.library.server_albums(only, None, None).unwrap_or_default();
            for (_, sa) in saved.into_iter().filter(|(k, _)| known.contains(k)) {
                let name = if sa.artist.is_empty() { "Unknown Artist".to_string() } else { sa.artist };
                add(Artist { name, album_count: 1, ..Default::default() }, &mut by_name);
            }
            by_name.sort_by_cached_key(|a| a.name.to_lowercase());
        }
        if !matches!(self.music_source, MusicSource::Server(_)) {
            // Artists of downloaded songs that aren't listed yet.
            let mut extra: Vec<Artist> = Vec::new();
            for a in downloaded_albums(&self.downloaded_library()) {
                let k = a.artist.to_lowercase();
                if index.contains_key(&k) {
                    continue;
                }
                match extra.iter_mut().find(|x| x.name.to_lowercase() == k) {
                    Some(x) => {
                        x.album_count += 1;
                        x.track_count += a.track_count;
                    }
                    None => extra.push(Artist {
                        name: a.artist.clone(),
                        album_count: 1,
                        track_count: a.track_count,
                        cover: a.cover.clone(),
                        ..Default::default()
                    }),
                }
            }
            if !extra.is_empty() {
                by_name.extend(extra);
                by_name.sort_by_cached_key(|a| a.name.to_lowercase());
            }
        }
        let q = self.query.to_lowercase();
        if !q.is_empty() {
            by_name.retain(|a| a.name.to_lowercase().contains(&q));
        }
        by_name
    }

    /// The songs for the Songs view: local ones and the saved server songs,
    /// as chosen by the source chips and the search.
    fn library_songs(&self) -> Vec<Track> {
        if let Some(view) = self.shown_catalog() {
            return view.songs.clone();
        }
        let mut out = if matches!(self.music_source, MusicSource::Server(_)) {
            Vec::new()
        } else {
            self.library.tracks(Some(&self.query)).unwrap_or_default()
        };
        if self.music_source == MusicSource::Phone {
            self.add_downloaded_songs(&mut out);
            out.sort_by_cached_key(|t| {
                (t.artist.to_lowercase(), t.album.to_lowercase(), t.disc_no, t.track_no, t.title.to_lowercase())
            });
            return out;
        }
        let only = match &self.music_source {
            MusicSource::Server(k) => Some(k.as_str()),
            _ => None,
        };
        let configs: HashMap<String, &ServerConfig> = self.settings.servers.iter().map(|c| (server_key(c), c)).collect();
        let q = Some(self.query.as_str()).filter(|q| !q.is_empty());
        let saved = self.library.server_tracks(only, q).unwrap_or_default();
        for (key, mut t, stream_ref) in saved {
            let Some(cfg) = configs.get(&key) else { continue };
            t.stream_url = Some(servers::stream_url(cfg, &stream_ref));
            out.push(t);
        }
        if only.is_none() {
            self.add_downloaded_songs(&mut out);
        }
        out.sort_by_cached_key(|t| {
            (t.artist.to_lowercase(), t.album.to_lowercase(), t.disc_no, t.track_no, t.title.to_lowercase())
        });
        out
    }

    /// Name shown on a server album's cover in the library (none when only
    /// that server is shown anyway).
    fn source_badge(&self, origin: &Option<(String, ServerAlbum)>) -> SharedString {
        match origin {
            Some((key, _)) if !matches!(self.music_source, MusicSource::Server(_)) => self
                .settings
                .servers
                .iter()
                .find(|c| &server_key(c) == key)
                .map(|c| c.kind.label().into())
                .unwrap_or_default(),
            _ => SharedString::new(),
        }
    }

    fn reload_library(&mut self) {
        self.fetch_catalog_view();
        let mut entries = self.library_albums(self.artist_filter.as_deref());
        if entries.is_empty() && self.artist_filter.is_some() && self.query.is_empty() {
            self.artist_filter = None;
            entries = self.library_albums(None);
        }
        if self.artist_filter.is_none() {
            self.open_artist = None;
        }
        self.artists = self.library_artists();
        self.songs = self.library_songs();
        if self.settings.hide_duplicates {
            self.songs = keep_best_copies(std::mem::take(&mut self.songs));
        }
        // "Your library is empty" (with the way to add music) only when the
        // chosen source has nothing at all.
        let local = self.library.track_count().unwrap_or(0);
        let count = match &self.music_source {
            MusicSource::Phone => local + downloads::size(&self.paths.songs).0 as u64,
            MusicSource::Server(_) => 1,
            MusicSource::All => local + self.library.server_albums(None, None, None).map(|v| v.len() as u64).unwrap_or(0),
        };
        // Sorted as chosen with the Sort buttons; a server album stays with
        // where it comes from.
        {
            let s = &self.settings;
            unitn_core::sort::sort_albums_by(&mut entries, |(a, _)| a, s.album_sort, s.album_sort_reversed, s.sort_ignore_articles);
        }
        self.sort_artists();
        self.sort_songs();

        let (albums, origins): (Vec<Album>, Vec<_>) = entries.into_iter().unzip();
        self.albums = albums;
        self.album_origins = origins;
        let (albums, origins) = (self.albums.clone(), self.album_origins.clone());
        let album_items: Vec<AlbumItem> = albums
            .iter()
            .zip(origins.iter())
            .map(|(a, origin)| {
                // Covers are loaded for what is on screen (see `sync_thumbs`
                // and, for server albums, `albums_visible`).
                let mut item = self.album_item(a);
                item.source = self.source_badge(origin);
                item
            })
            .collect();
        let artist_items = self.artist_items();
        let song_items = self.song_items();
        let albums_model = Rc::new(VecModel::from(album_items));
        self.albums_model = Some(albums_model.clone());

        if let Some(ui) = self.ui() {
            ui.set_albums(ModelRc::from(albums_model));
            ui.set_artists(model(artist_items));
            ui.set_songs(model(song_items));
            ui.set_library_empty(count == 0);
            ui.set_albums_filtered(self.artist_filter.is_some());
            ui.set_albums_title(self.artist_filter.clone().unwrap_or_else(|| "Albums".into()).into());
        }
        self.refresh_source_chips();
        // The first screenful of covers; the rest follow the scrolling.
        self.albums_visible(0, 23);
        self.sync_thumbs();
        self.find_artist_photos();
    }

    pub fn start_scan(&mut self) {
        if self.scanning {
            self.rescan_pending = true;
            return;
        }
        let folders = self.library.folders().unwrap_or_default();
        if folders.is_empty() {
            if let Some(ui) = self.ui() {
                ui.set_library_status("No music folders yet".into());
            }
            return;
        }
        self.scanning = true;
        if let Some(ui) = self.ui() {
            ui.set_scanning(true);
            ui.set_library_status("Scanning…".into());
        }
        let db = self.paths.database.clone();
        let covers = self.paths.covers.clone();
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = Library::open(&db)
                .and_then(|lib| {
                    scanner::scan(&lib, &folders, &covers, move |n| {
                        let _ = progress_tx.send(Bg::ScanProgress(n));
                    })
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Bg::ScanDone(result));
        });
    }

    fn refresh_folders(&self) {
        let folders: Vec<SharedString> = self
            .library
            .folders()
            .unwrap_or_default()
            .iter()
            .map(|f| f.display().to_string().into())
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_folders(model(folders));
        }
    }

    pub fn remove_folder(&mut self, index: usize) {
        let folders = self.library.folders().unwrap_or_default();
        let Some(folder) = folders.get(index) else { return };
        match self.library.remove_folder(folder) {
            Ok(()) => {
                self.show_toast(&format!("Removed {}", folder.display()));
                self.refresh_folders();
                self.reload_library();
            }
            Err(e) => self.show_toast(&format!("Could not remove folder: {e}")),
        }
    }

    /// Turns the macOS frosted-glass background on or off. Turning it on is a
    /// 10-second trial that reverts unless confirmed (like display settings),
    /// so a broken blur can never leave the window unusable.
    pub fn set_glass(&mut self, on: bool) {
        if on && !self.settings.glass {
            self.glass_trial = Some(std::time::Instant::now());
            self.tick_glass_trial();
        } else if !on {
            self.glass_trial = None;
            self.settings.glass = false;
            self.save_settings();
            if let Some(ui) = self.ui() {
                ui.set_glass_countdown(0);
            }
        }
        self.apply_glass();
    }

    /// "Keep" during the trial.
    pub fn keep_glass(&mut self) {
        if self.glass_trial.take().is_some() {
            self.settings.glass = true;
            self.save_settings();
            if let Some(ui) = self.ui() {
                ui.set_glass_countdown(0);
            }
            log("ui: frosted glass kept");
        }
    }

    /// Updates the trial countdown; reverts when time is up.
    fn tick_glass_trial(&mut self) {
        let Some(started) = self.glass_trial else { return };
        let left = 10 - started.elapsed().as_secs() as i32;
        if left <= 0 {
            self.glass_trial = None;
            log("ui: frosted glass not confirmed, reverted");
            if let Some(ui) = self.ui() {
                ui.set_glass_countdown(0);
            }
            self.apply_glass();
            self.show_toast("Frosted glass turned off again (not confirmed)");
        } else if let Some(ui) = self.ui() {
            if ui.get_glass_countdown() != left {
                ui.set_glass_countdown(left);
            }
        }
    }

    pub fn apply_glass(&self) {
        let on = (self.settings.glass || self.glass_trial.is_some()) && crate::glass::AVAILABLE;
        if let Some(ui) = self.ui() {
            ui.global::<Theme>().set_glass(on);
            ui.set_glass(on);
            crate::glass::apply(&ui, on);
        }
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.settings.opacity = opacity.clamp(0.5, 1.0);
        self.save_settings();
    }

    /// Downloads covers for albums without art, in the background.
    pub fn start_art_fetch(&mut self) {
        if !self.settings.download_art || self.art_running.is_some() {
            return;
        }
        let running = Arc::new(AtomicBool::new(true));
        self.art_running = Some(running.clone());
        let db = self.paths.database.clone();
        let covers = self.paths.covers.clone();
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let mut found = 0;
            let result = (|| -> anyhow::Result<()> {
                let lib = Library::open(&db)?;
                let missing = lib.albums_missing_art()?;
                if !missing.is_empty() {
                    log(format!("art: looking up {} albums online", missing.len()));
                }
                let mut fetcher = ArtFetcher::new();
                let mut failures = 0;
                for (artist, album) in missing {
                    if !running.load(Ordering::Relaxed) {
                        break;
                    }
                    match fetcher.find_cover(&artist, &album) {
                        Ok(Some(data)) => {
                            failures = 0;
                            let key = scanner::album_key(&artist, &album);
                            if let Some(path) = scanner::save_cover(&data, &covers, &key) {
                                lib.set_album_cover(&artist, &album, &path)?;
                                lib.record_art_lookup(&artist, &album, true)?;
                                found += 1;
                                let _ = tx.send(Bg::ArtFound);
                            }
                        }
                        Ok(None) => {
                            failures = 0;
                            lib.record_art_lookup(&artist, &album, false)?;
                        }
                        Err(e) => {
                            // Probably offline: try again on the next scan.
                            log(format!("art: lookup failed for {artist} / {album}: {e:#}"));
                            failures += 1;
                            if failures >= 3 {
                                break;
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                log(format!("art: {e:#}"));
            }
            let _ = tx.send(Bg::ArtDone(found));
        });
    }

    fn show_backdrop(&mut self, path: Option<PathBuf>) {
        let (image, has) = self.cover(&path);
        if let Some(ui) = self.ui() {
            ui.set_np_backdrop(image);
            ui.set_np_has_backdrop(has);
        }
    }

    /// Shows the artist's photo behind Now Playing: an `artist.jpg` kept
    /// with the music if there is one, else one downloaded once.
    fn update_backdrop(&mut self, artist: &str, song: Option<&Path>) {
        if let Some(local) = song.and_then(scanner::local_artist_image) {
            return self.show_backdrop(Some(local));
        }
        match self.library.artist_image(artist) {
            Ok(Some(Some(path))) => {
                // Photos from before 0.5.17 sit in the covers folder under a
                // hashed name: move them to the artists folder.
                let path = match scanner::move_artist_photo(&path, &self.paths.artists, artist) {
                    Some(moved) => {
                        let _ = self.library.set_artist_image(artist, Some(&moved));
                        moved
                    }
                    None => path,
                };
                return self.show_backdrop(Some(path));
            }
            Ok(Some(None)) => return self.show_backdrop(None),
            Ok(None) => self.show_backdrop(None),
            Err(_) => return self.show_backdrop(None),
        }
        if !self.settings.download_art || artist == "Unknown Artist" || !self.artist_image_pending.insert(artist.to_string()) {
            return;
        }
        let (artist, db, artists, tx) =
            (artist.to_string(), self.paths.database.clone(), self.paths.artists.clone(), self.bg_tx.clone());
        thread::spawn(move || {
            let result = (|| -> anyhow::Result<Option<PathBuf>> {
                let data = ArtFetcher::new().find_artist_image(&artist)?;
                let path = data.and_then(|d| scanner::save_artist_photo(&d, &artists, &artist));
                Library::open(&db)?.set_artist_image(&artist, path.as_deref())?;
                Ok(path)
            })();
            let path = result.unwrap_or_else(|e| {
                log(format!("art: artist photo for {artist} failed: {e:#}"));
                None
            });
            let _ = tx.send(Bg::ArtistImage { artist, path });
        });
    }

    pub fn set_download_art(&mut self, enabled: bool) {
        self.settings.download_art = enabled;
        self.save_settings();
        if enabled {
            self.start_art_fetch();
        } else if let Some(running) = self.art_running.take() {
            running.store(false, Ordering::Relaxed);
        }
    }

    pub fn add_folder(&mut self, folder: PathBuf) {
        match self.library.add_folder(&folder) {
            Ok(()) => {
                self.refresh_folders();
                self.show_toast(&format!("Added {}", folder.display()));
                self.start_scan();
            }
            Err(e) => self.show_toast(&format!("Could not add folder: {e}")),
        }
    }

    pub fn search_library(&mut self, query: &str) {
        self.query = query.trim().to_string();
        self.reload_library();
        if let Some(ui) = self.ui() {
            ui.set_library_query(self.query.as_str().into());
        }
        self.update_search_hits();
        // Also search the connected music servers; their songs are added
        // below the local ones when they arrive.
        let request = self.search_request.fetch_add(1, Ordering::SeqCst) + 1;
        // Servers whose songs are saved are searched locally already; ask
        // only the others (not synced yet).
        let servers: Vec<ServerConfig> = match &self.music_source {
            MusicSource::Phone => Vec::new(),
            MusicSource::All => self.settings.servers.clone(),
            MusicSource::Server(k) => self.settings.servers.iter().filter(|c| &server_key(c) == k).cloned().collect(),
        }
        .into_iter()
        .filter(|c| !self.library.server_has_tracks(&server_key(c)).unwrap_or(false))
        .collect();
        if self.query.chars().count() < 2 || servers.is_empty() {
            return;
        }
        let (query, tx, current) = (self.query.clone(), self.bg_tx.clone(), self.search_request.clone());
        thread::spawn(move || {
            let mut tracks = Vec::new();
            for cfg in &servers {
                if current.load(Ordering::SeqCst) != request {
                    return;
                }
                match servers::search_tracks(cfg, &query) {
                    Ok(found) => tracks.extend(found),
                    Err(e) => log(format!("servers: searching {} failed: {e:#}", cfg.name)),
                }
            }
            let _ = tx.send(Bg::ServerSearch { request, tracks });
        });
    }

    fn sort_albums(&mut self) {
        let s = &self.settings;
        unitn_core::sort::sort_albums(&mut self.albums, s.album_sort, s.album_sort_reversed, s.sort_ignore_articles);
    }

    fn sort_artists(&mut self) {
        let s = &self.settings;
        unitn_core::sort::sort_artists(&mut self.artists, s.artist_sort, s.artist_sort_reversed, s.sort_ignore_articles);
    }

    fn sort_songs(&mut self) {
        // Dates added are only needed for "Recently added".
        let added = if self.settings.song_sort == 6 { self.library.added_times().unwrap_or_default() } else { HashMap::new() };
        let s = &self.settings;
        unitn_core::sort::sort_songs(&mut self.songs, s.song_sort, s.song_sort_reversed, &added, s.sort_ignore_articles);
    }

    /// The picture for an artist: their photo, else one of their album covers.
    fn artist_picture(&self, a: &Artist) -> Option<PathBuf> {
        self.artist_photos.get(&a.name).cloned().or_else(|| a.cover.clone())
    }

    fn artist_item(&mut self, a: &Artist) -> ArtistItem {
        let picture = self.artist_picture(a);
        let (image, has_image) = self.thumb(&picture);
        // Has a picture that isn't decoded yet (and didn't fail before).
        let pending = !has_image && picture.as_ref().is_some_and(|p| !matches!(self.thumbs.get(p), Some(None)));
        ArtistItem {
            name: a.name.as_str().into(),
            info: format!(
                "{} • {}",
                plural(a.album_count as usize, "album", "albums"),
                plural(a.track_count as usize, "song", "songs")
            )
            .into(),
            initial: initial(&a.name),
            image,
            has_image,
            pending,
        }
    }

    fn artist_items(&mut self) -> Vec<ArtistItem> {
        let artists = self.artists.clone();
        artists.iter().map(|a| self.artist_item(a)).collect()
    }

    /// Updates one artist on the Artists page (after their photo arrived).
    fn refresh_artist(&mut self, name: &str) {
        let Some(i) = self.artists.iter().position(|a| a.name == name) else { return };
        let artist = self.artists[i].clone();
        let item = self.artist_item(&artist);
        if let Some(ui) = self.ui() {
            let model = ui.get_artists();
            if i < model.row_count() {
                model.set_row_data(i, item);
            }
        }
    }

    /// Finds photos for the Artists page in the background: an artist.jpg in
    /// the music folders, else one downloaded earlier; then, if album art
    /// downloads are on, downloads the missing ones slowly (the photo
    /// services ask for no more than about one request a second).
    /// Only the shown grid's pictures are kept; leaving a grid frees them.
    pub fn page_changed(&mut self, page: i32) {
        self.page = page;
        if page == PAGE_STATS {
            self.refresh_stats();
        }
        if page == PAGE_DOWNLOADS {
            self.show_downloads();
            self.backfill_download_covers();
        }
        if page == PAGE_SETTINGS {
            self.show_downloads_size();
            self.show_song_downloads_size();
        }
        if page != 0 {
            self.album_range = None;
        }
        if page != 1 {
            self.artist_range = None;
        }
        self.artist_pictures = page == 1;
        if page == 1 {
            self.find_artist_photos();
        }
        self.sync_thumbs();
    }

    fn find_artist_photos(&mut self) {
        if !self.artist_pictures || self.artist_photos_running || self.artists.is_empty() {
            return;
        }
        self.artist_photos_running = true;
        let artists: Vec<(String, Option<PathBuf>)> =
            self.artists.iter().filter(|a| !self.artist_photos.contains_key(&a.name)).map(|a| (a.name.clone(), a.sample.clone())).collect();
        let pending = self.artist_image_pending.clone();
        let (db, dir, tx, download) =
            (self.paths.database.clone(), self.paths.artists.clone(), self.bg_tx.clone(), self.settings.download_art);
        thread::spawn(move || {
            let Ok(library) = Library::open(&db) else {
                let _ = tx.send(Bg::ArtistPhotosDone);
                return;
            };
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for (name, sample) in artists {
                // A picture the user chose comes first.
                if let Ok(Some(Some(photo))) = library.artist_image(&name) {
                    if scanner::is_own_artist_photo(&photo) && photo.is_file() {
                        found.push((name, photo));
                        continue;
                    }
                }
                if let Some(photo) = sample.as_deref().and_then(scanner::local_artist_image) {
                    found.push((name, photo));
                    continue;
                }
                match library.artist_image(&name) {
                    Ok(Some(Some(photo))) if photo.is_file() => found.push((name, photo)),
                    Ok(Some(_)) => {} // looked up before: there is none
                    _ => missing.push(name),
                }
            }
            if tx.send(Bg::ArtistPhotos(found)).is_err() {
                return;
            }
            if download {
                let skip = ["unknown artist", "various artists", "various", "va"];
                let mut fetcher = ArtFetcher::new();
                for name in missing.into_iter().filter(|n| !skip.contains(&n.to_lowercase().as_str()) && !pending.contains(n)) {
                    // TheAudioDB's free key allows about 30 requests a minute.
                    std::thread::sleep(Duration::from_millis(2100));
                    let photo = (|| -> anyhow::Result<Option<PathBuf>> {
                        // TheAudioDB's square photos first, then Wikimedia Commons.
                        let mut data = artist_info_cached(&library, &name, &mut fetcher)
                            .and_then(|i| i.thumb)
                            .and_then(|url| artistinfo::download(&url).ok().flatten());
                        if data.is_none() {
                            data = fetcher.find_artist_image(&name)?;
                        }
                        let path = data.and_then(|d| scanner::save_artist_photo(&d, &dir, &name));
                        library.set_artist_image(&name, path.as_deref())?;
                        Ok(path)
                    })();
                    match photo {
                        Ok(Some(path)) => {
                            if tx.send(Bg::ArtistPhotos(vec![(name, path)])).is_err() {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(e) => log(format!("art: artist photo for {name} failed: {e:#}")),
                    }
                }
            }
            let _ = tx.send(Bg::ArtistPhotosDone);
        });
    }

    fn on_artist_photos(&mut self, photos: Vec<(String, PathBuf)>) {
        let names: Vec<String> = photos.iter().map(|(n, _)| n.clone()).collect();
        self.artist_photos.extend(photos);
        for name in &names {
            self.refresh_artist(name);
        }
        self.sync_thumbs();
    }

    /// Shows the sort menus' labels and the chosen orders.
    fn show_sort(&self) {
        use unitn_core::sort::{Order, ALBUM_ORDERS, ARTIST_ORDERS, SONG_ORDERS};
        let Some(ui) = self.ui() else { return };
        let labels = |orders: &[Order]| model(orders.iter().map(|o| SharedString::from(o.label)).collect::<Vec<_>>());
        let desc = |orders: &[Order], i: usize, reversed: bool| orders.get(i).map(|o| o.descending).unwrap_or(false) != reversed;
        let s = &self.settings;
        ui.set_album_sort_labels(labels(ALBUM_ORDERS));
        ui.set_artist_sort_labels(labels(ARTIST_ORDERS));
        ui.set_song_sort_labels(labels(SONG_ORDERS));
        ui.set_album_sort(s.album_sort as i32);
        ui.set_artist_sort(s.artist_sort as i32);
        ui.set_song_sort(s.song_sort as i32);
        ui.set_album_sort_desc(desc(ALBUM_ORDERS, s.album_sort, s.album_sort_reversed));
        ui.set_artist_sort_desc(desc(ARTIST_ORDERS, s.artist_sort, s.artist_sort_reversed));
        ui.set_song_sort_desc(desc(SONG_ORDERS, s.song_sort, s.song_sort_reversed));
    }

    /// Picks the sort order of a page (0 Albums, 1 Artists, 2 Songs), in its
    /// natural direction.
    pub fn set_sort(&mut self, page: i32, index: usize) {
        use unitn_core::sort::{ALBUM_ORDERS, ARTIST_ORDERS, SONG_ORDERS};
        let s = &mut self.settings;
        match page {
            0 if index < ALBUM_ORDERS.len() => (s.album_sort, s.album_sort_reversed) = (index, false),
            1 if index < ARTIST_ORDERS.len() => (s.artist_sort, s.artist_sort_reversed) = (index, false),
            2 if index < SONG_ORDERS.len() => (s.song_sort, s.song_sort_reversed) = (index, false),
            _ => return,
        }
        self.apply_sort(page);
    }

    /// Flips the direction of a page's sort order.
    pub fn flip_sort(&mut self, page: i32) {
        let s = &mut self.settings;
        match page {
            0 => s.album_sort_reversed = !s.album_sort_reversed,
            1 => s.artist_sort_reversed = !s.artist_sort_reversed,
            2 => s.song_sort_reversed = !s.song_sort_reversed,
            _ => return,
        }
        self.apply_sort(page);
    }

    /// Whether sorting skips a leading "The", "A" or "An"; re-sorts all pages.
    pub fn set_sort_ignore_articles(&mut self, on: bool) {
        self.settings.sort_ignore_articles = on;
        for page in 0..3 {
            self.apply_sort(page);
        }
    }

    fn apply_sort(&mut self, page: i32) {
        self.save_settings();
        self.show_sort();
        match page {
            0 => {
                self.sort_albums();
                let albums = self.albums.clone();
                let items: Vec<AlbumItem> = albums.iter().map(|a| self.album_item(a)).collect();
                if let Some(ui) = self.ui() {
                    ui.set_albums(model(items));
                }
                self.sync_thumbs();
            }
            1 => {
                self.sort_artists();
                let items = self.artist_items();
                if let Some(ui) = self.ui() {
                    ui.set_artists(model(items));
                }
                self.sync_thumbs();
            }
            _ => {
                self.sort_songs();
                self.show_songs();
            }
        }
    }

    fn show_songs(&mut self) {
        let items = self.song_items();
        if let Some(ui) = self.ui() {
            ui.set_songs(model(items));
        }
    }

    fn on_server_search(&mut self, request: u64, tracks: Vec<Track>) {
        if request != self.search_request.load(Ordering::SeqCst) || tracks.is_empty() {
            return;
        }
        // Saved songs are already listed; add only what is new.
        let known: HashSet<PathBuf> = self.songs.iter().map(|t| t.path.clone()).collect();
        self.songs.extend(tracks.into_iter().filter(|t| !known.contains(&t.path)));
        self.sort_songs();
        self.show_songs();
        self.update_search_hits();
    }

    /// The suggestions under the search box: a few artists, albums and songs
    /// matching the search (names that match first), and "Show all".
    fn update_search_hits(&mut self) {
        const ARTISTS: usize = 3;
        const ALBUMS: usize = 4;
        const SONGS: usize = 5;
        let mut hits: Vec<SearchHit> = Vec::new();
        let q = self.query.to_lowercase();
        if !q.is_empty() {
            let header = |title: &str| SearchHit { kind: -1, index: -1, title: title.into(), subtitle: "".into() };
            // Indexes whose own name matches come first, then the rest
            // (e.g. songs found by their album or artist).
            let pick = |names: Vec<String>, max: usize| -> Vec<usize> {
                let (mut first, rest): (Vec<usize>, Vec<usize>) =
                    (0..names.len()).partition(|&i| names[i].to_lowercase().contains(q.as_str()));
                first.extend(rest);
                first.truncate(max);
                first
            };
            let artists = pick(self.artists.iter().map(|a| a.name.clone()).collect(), ARTISTS);
            if !artists.is_empty() {
                hits.push(header("ARTISTS"));
                for i in artists {
                    let a = &self.artists[i];
                    hits.push(SearchHit {
                        kind: 0,
                        index: i as i32,
                        title: a.name.as_str().into(),
                        subtitle: plural(a.album_count as usize, "album", "albums").into(),
                    });
                }
            }
            let albums = pick(self.albums.iter().map(|a| a.title.clone()).collect(), ALBUMS);
            if !albums.is_empty() {
                hits.push(header("ALBUMS"));
                for i in albums {
                    let a = &self.albums[i];
                    // The same album can be on the computer and on a server.
                    let badge = self.album_origins.get(i).map(|o| self.source_badge(o)).unwrap_or_default();
                    let subtitle = if badge.is_empty() { a.artist.clone() } else { format!("{} · {badge}", a.artist) };
                    hits.push(SearchHit { kind: 1, index: i as i32, title: a.title.as_str().into(), subtitle: subtitle.into() });
                }
            }
            let songs = pick(self.songs.iter().map(|t| t.title.clone()).collect(), SONGS);
            if !songs.is_empty() {
                hits.push(header("SONGS"));
                for i in songs {
                    let t = &self.songs[i];
                    let mut subtitle = if t.album.is_empty() { t.artist.clone() } else { format!("{} — {}", t.artist, t.album) };
                    if t.is_remote() && !matches!(self.music_source, MusicSource::Server(_)) {
                        if let Some(cfg) = self.settings.servers.iter().find(|c| servers::owns_track(c, &t.path)) {
                            subtitle = format!("{subtitle} · {}", cfg.kind.label());
                        }
                    }
                    hits.push(SearchHit { kind: 2, index: i as i32, title: t.title.as_str().into(), subtitle: subtitle.into() });
                }
                hits.push(SearchHit {
                    kind: 3,
                    index: -1,
                    title: format!("Show all {}", plural(self.songs.len(), "song", "songs")).into(),
                    subtitle: "".into(),
                });
            }
        }
        if let Some(ui) = self.ui() {
            ui.set_search_hits(model(hits));
        }
    }

    /// A search suggestion was clicked: open the artist or album, or play
    /// the song (with the other matching songs after it), and clear the
    /// search. "Show all" keeps the search and shows the Songs page.
    pub fn search_pick(&mut self, kind: i32, index: usize) {
        match kind {
            0 => {
                let Some(artist) = self.artists.get(index).cloned() else { return };
                self.clear_search();
                self.show_artist(artist);
            }
            1 => {
                self.open_album(index);
                self.clear_search();
            }
            2 => {
                self.play_song(index);
                self.clear_search();
            }
            _ => {}
        }
    }

    fn clear_search(&mut self) {
        self.query.clear();
        // Server searches still under way are no longer wanted.
        self.search_request.fetch_add(1, Ordering::SeqCst);
        self.reload_library();
        if let Some(ui) = self.ui() {
            ui.set_library_query("".into());
            ui.set_search_hits(model(Vec::new()));
        }
    }

    pub fn open_album(&mut self, index: usize) {
        if let Some(Some((key, sa))) = self.album_origins.get(index).cloned() {
            let cfg = self.all_sources().find(|c| server_key(c) == key).cloned();
            if let Some(cfg) = cfg {
                let in_library = !cfg.kind.is_catalog();
                self.load_server_album(cfg, sa, in_library);
            }
            return;
        }
        let Some(album) = self.albums.get(index).cloned() else { return };
        self.show_album(album);
    }

    fn show_album(&mut self, album: Album) {
        let mut tracks = self.library.album_tracks(&album.artist, &album.title).unwrap_or_default();
        if tracks.is_empty() {
            // An album that is only on the phone as downloaded songs.
            tracks = self.downloaded_album_tracks(&album);
        }
        self.set_album_from_server(false);
        self.show_album_tracks(album, tracks);
    }

    fn set_album_from_server(&mut self, remote: bool) {
        self.album_from_server = remote;
        self.album_from_downloads = false;
        if let Some(ui) = self.ui() {
            ui.set_album_from_downloads(false);
        }
        if !remote {
            self.album_in_library = false;
            self.open_server_key = None;
        }
        let in_library = self.album_in_library;
        if let Some(ui) = self.ui() {
            ui.set_album_from_server(remote);
            ui.set_album_in_library(in_library);
        }
    }

    fn show_album_tracks(&mut self, album: Album, tracks: Vec<Track>) {
        self.open_album = Some(album.clone());
        self.album_tracks = tracks;
        let item = self.album_item(&album);
        let total: u64 = self.album_tracks.iter().map(|t| t.duration_ms).sum();
        let info = format!("{} • {}", plural(self.album_tracks.len(), "song", "songs"), long_duration(total));
        let genre = unitn_core::model::album_genre(&self.album_tracks);
        let tracks: Vec<TrackItem> = self
            .album_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let n = if t.track_no > 0 { t.track_no as usize } else { i + 1 };
                self.track_item(t, n.to_string())
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_album(item);
            ui.set_album_genre(genre.into());
            ui.set_album_info(info.into());
            ui.set_album_tracks(model(tracks));
        }
        self.sync_thumbs();
    }

    pub fn open_artist(&mut self, index: usize) {
        let Some(artist) = self.artists.get(index).cloned() else { return };
        self.show_artist(artist);
    }

    /// The artist's page: their picture, name and Play/Shuffle, and their
    /// albums below.
    fn show_artist(&mut self, artist: Artist) {
        self.artist_filter = Some(artist.name.clone());
        self.open_artist = Some(artist.clone());
        self.reload_library();
        let (image, has_image) = self.thumb(&self.artist_picture(&artist));
        if let Some(ui) = self.ui() {
            ui.set_artist_name(artist.name.as_str().into());
            ui.set_artist_image(image);
            ui.set_artist_has_image(has_image);
        }
        self.artist_info = None;
        self.show_artist_details();
        self.sync_thumbs();
        self.load_artist_info(&artist.name);
    }

    /// The line under the artist's name (genre, country, albums, songs) and
    /// their biography.
    fn show_artist_details(&self) {
        let songs = self.artist_songs().len();
        let mut parts: Vec<String> = Vec::new();
        if let Some(i) = &self.artist_info {
            parts.extend([i.genre.clone(), i.country.clone()].into_iter().filter(|s| !s.is_empty()));
        }
        parts.push(plural(self.albums.len(), "album", "albums"));
        if songs > 0 {
            parts.push(plural(songs, "song", "songs"));
        }
        let (bio, langs, lang) = match &self.artist_info {
            Some(info) => {
                let index = info.bio_index(&bio_languages(&self.settings.bio_language));
                let bio = index.and_then(|i| info.bios.get(i)).map(|(_, b)| b.clone()).unwrap_or_default();
                let langs: Vec<SharedString> = info.bios.iter().map(|(s, _)| artistinfo::language_name(s).into()).collect();
                (bio, langs, index.map_or(-1, |i| i as i32))
            }
            None => (String::new(), Vec::new(), -1),
        };
        let Some(ui) = self.ui() else { return };
        ui.set_artist_info(parts.join(" • ").into());
        ui.set_artist_bio(bio.into());
        ui.set_artist_bio_languages(model(langs));
        ui.set_artist_bio_language(lang);
    }

    /// TheAudioDB's biography for the artist page: from the library's cache,
    /// else looked up in the background.
    fn load_artist_info(&mut self, name: &str) {
        if let Some(ui) = self.ui() {
            ui.set_artist_bio_loading(false);
        }
        if !self.settings.artist_info_online {
            return;
        }
        if let Ok(Some(cached)) = self.library.cached_artist_info(name, unix_now()) {
            self.on_artist_info(name, cached);
            return;
        }
        if artistinfo::candidates(name).is_empty() {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.set_artist_bio_loading(true);
        }
        let (db, tx, name) = (self.paths.database.clone(), self.bg_tx.clone(), name.to_string());
        thread::spawn(move || {
            let info = Library::open(&db).ok().and_then(|library| artist_info_cached(&library, &name, &mut ArtFetcher::new()));
            let _ = tx.send(Bg::ArtistInfo { name, info });
        });
    }

    fn on_artist_info(&mut self, name: &str, info: Option<artistinfo::ArtistInfo>) {
        if self.open_artist.as_ref().map(|a| a.name.as_str()) != Some(name) {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.set_artist_bio_loading(false);
        }
        // No photo of the artist yet: TheAudioDB's square one.
        let thumb = info.as_ref().and_then(|i| i.thumb.clone());
        if let Some(url) = thumb.filter(|_| self.settings.download_art && !self.artist_photos.contains_key(name)) {
            let local = self.open_artist.as_ref().and_then(|a| a.sample.clone()).and_then(|s| scanner::local_artist_image(&s));
            if local.is_none() && !self.artist_image_pending.contains(name) {
                let (db, dir, tx, name) = (self.paths.database.clone(), self.paths.artists.clone(), self.bg_tx.clone(), name.to_string());
                thread::spawn(move || {
                    let Some(data) = artistinfo::download(&url).ok().flatten() else { return };
                    let Some(path) = scanner::save_artist_photo(&data, &dir, &name) else { return };
                    if let Ok(library) = Library::open(&db) {
                        let _ = library.set_artist_image(&name, Some(&path));
                    }
                    let _ = tx.send(Bg::ArtistPhotos(vec![(name, path)]));
                });
            }
        }
        self.artist_info = info;
        self.show_artist_details();
    }

    /// "Change picture…" on an artist's page: the chosen image becomes the
    /// artist's picture (copied into Unitn's artists folder).
    pub fn set_own_artist_photo(&mut self, file: PathBuf) {
        let Some(name) = self.open_artist.as_ref().map(|a| a.name.clone()) else { return };
        let saved = std::fs::read(&file).ok().and_then(|data| scanner::save_own_artist_photo(&data, &self.paths.artists, &name));
        let Some(path) = saved else {
            self.show_toast("That file isn't a JPEG or PNG picture");
            return;
        };
        if let Err(e) = self.library.set_artist_image(&name, Some(&path)) {
            log(format!("artist picture: {e:#}"));
        }
        // Forget the old picture (and a decoded copy of this path).
        self.thumbs.remove(&path);
        if let Some(old) = self.artist_photos.insert(name.clone(), path) {
            self.thumbs.remove(&old);
        }
        if let Some(ui) = self.ui() {
            ui.set_artist_has_image(false);
        }
        self.refresh_artist(&name);
        self.sync_thumbs();
        self.show_toast(&format!("New picture for {name}"));
    }

    /// A language picked under the biography: used for every artist.
    pub fn pick_bio_language(&mut self, index: usize) {
        let Some(suffix) = self.artist_info.as_ref().and_then(|i| i.bios.get(index)).map(|(s, _)| s.clone()) else { return };
        self.settings.bio_language = suffix;
        self.save_settings();
        self.show_artist_details();
    }

    pub fn set_artist_info_online(&mut self, on: bool) {
        self.settings.artist_info_online = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_artist_info_online(on);
        }
        if !on {
            self.artist_info = None;
            self.show_artist_details();
        } else if let Some(name) = self.open_artist.as_ref().map(|a| a.name.clone()) {
            self.load_artist_info(&name);
        }
    }

    /// The songs of the artist whose page is open, album by album as shown.
    fn artist_songs(&self) -> Vec<Track> {
        let mut out = Vec::new();
        for (album, origin) in self.albums.iter().zip(self.album_origins.iter()) {
            let mut tracks: Vec<Track> = if origin.is_none() {
                self.library.album_tracks(&album.artist, &album.title).unwrap_or_default()
            } else {
                // Server albums: the songs the library has saved for them.
                let (title, artist) = (album.title.to_lowercase(), album.artist.to_lowercase());
                let mut t: Vec<Track> = self
                    .songs
                    .iter()
                    .filter(|t| t.is_remote() && t.album.to_lowercase() == title && t.grouping_artist().to_lowercase() == artist)
                    .cloned()
                    .collect();
                t.sort_by_key(|t| (t.disc_no, t.track_no));
                t
            };
            out.append(&mut tracks);
        }
        out
    }

    /// Play or Shuffle on an artist's page.
    pub fn play_artist(&mut self, shuffle: bool) {
        let songs = self.artist_songs();
        if songs.is_empty() {
            self.show_toast("No songs to play for this artist");
            return;
        }
        self.play_tracks(songs, 0, shuffle);
    }

    pub fn show_all_albums(&mut self) {
        self.artist_filter = None;
        self.open_artist = None;
        self.reload_library();
        self.sync_thumbs();
    }

    // ------------------------------------------------------------------
    // Playlists
    // ------------------------------------------------------------------

    fn refresh_playlists(&mut self) {
        self.playlists = self.library.playlists().unwrap_or_default();
        let items: Vec<PlaylistItem> = self
            .playlists
            .iter()
            .map(|p| PlaylistItem {
                name: p.name.as_str().into(),
                info: if p.podcast {
                    plural(p.track_count as usize, "episode", "episodes")
                } else {
                    plural(p.track_count as usize, "song", "songs")
                }
                .into(),
                podcast: p.podcast,
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_playlists(model(items));
        }
        self.update_liked();
    }

    // ------------------------------------------------------------------
    // Likes: the heart on Now Playing adds the song to the "Likes"
    // playlist (made on the first like) and takes it out again.
    // ------------------------------------------------------------------

    /// The playing song, if it is one that can be liked (not a radio
    /// station or a podcast episode).
    fn likeable_track(&self) -> Option<Track> {
        match self.current_item()? {
            Item::Track(t) if !t.path.to_string_lossy().starts_with("podcast://") => Some(t.clone()),
            _ => None,
        }
    }

    fn likes_playlist_id(&self) -> Option<i64> {
        let music = || self.playlists.iter().filter(|p| !p.podcast);
        let exact = music().find(|p| p.name == LIKES_PLAYLIST);
        exact.or_else(|| music().find(|p| p.name.eq_ignore_ascii_case(LIKES_PLAYLIST))).map(|p| p.id)
    }

    /// Shows whether the playing song is liked.
    fn update_liked(&self) {
        let track = self.likeable_track();
        let liked = match (&track, self.likes_playlist_id()) {
            (Some(t), Some(id)) => self.library.playlist_paths(id).map(|paths| paths.contains(&t.path)).unwrap_or(false),
            _ => false,
        };
        if let Some(ui) = self.ui() {
            ui.set_np_can_like(track.is_some());
            ui.set_np_liked(liked);
        }
    }

    /// Likes the playing song, or takes the like back.
    pub fn toggle_like(&mut self) {
        let Some(track) = self.likeable_track() else { return };
        let result = match self.likes_playlist_id() {
            Some(id) => {
                let paths = self.library.playlist_paths(id).unwrap_or_default();
                if paths.contains(&track.path) {
                    let kept: Vec<PathBuf> = paths.into_iter().filter(|p| *p != track.path).collect();
                    self.library.set_playlist_paths(id, &kept).map(|_| (id, false))
                } else {
                    self.remember_server_songs(std::slice::from_ref(&track));
                    self.library.add_to_playlist(id, std::slice::from_ref(&track.path)).map(|_| (id, true))
                }
            }
            None => {
                self.remember_server_songs(std::slice::from_ref(&track));
                self.library
                    .create_playlist(LIKES_PLAYLIST)
                    .and_then(|id| self.library.add_to_playlist(id, std::slice::from_ref(&track.path)).map(|_| (id, true)))
            }
        };
        match result {
            Ok((id, liked)) => {
                log(format!("likes: {} {}", if liked { "added" } else { "removed" }, track.path.display()));
                self.show_toast(&if liked {
                    format!("Added \"{}\" to {LIKES_PLAYLIST}", track.title)
                } else {
                    format!("Removed \"{}\" from {LIKES_PLAYLIST}", track.title)
                });
                let open = self.current_playlist_id() == Some(id);
                self.refresh_playlists();
                if open {
                    self.open_playlist_id(id);
                }
            }
            Err(e) => {
                log(format!("likes: could not save: {e:#}"));
                self.show_toast(&format!("Could not save the like: {e}"));
            }
        }
    }

    fn current_playlist_id(&self) -> Option<i64> {
        self.current_playlist.and_then(|i| self.playlists.get(i)).map(|p| p.id)
    }

    /// Picks "New Playlist", "New Playlist 2", … whichever is free.
    fn unique_playlist_name(&self, base: &str) -> String {
        let taken = |n: &str| self.playlists.iter().any(|p| p.name.eq_ignore_ascii_case(n));
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
    }

    fn open_playlist_id(&mut self, id: i64) {
        self.refresh_playlists();
        if let Some(i) = self.playlists.iter().position(|p| p.id == id) {
            self.open_playlist(i);
        }
    }

    /// Saves what's needed to show and play server songs from a playlist
    /// later (no credentials: those come from the server settings).
    fn remember_server_songs(&self, tracks: &[Track]) {
        let remote: Vec<(Track, String)> = tracks
            .iter()
            .filter(|t| t.is_remote())
            .filter_map(|t| {
                // Podcast episodes: the audio address is public, keep it as is.
                if is_episode(t) {
                    return Some((t.clone(), t.stream_url.clone()?));
                }
                let cfg = self.all_sources().find(|c| servers::owns_track(c, &t.path))?;
                let stream_ref = servers::stream_ref(cfg, t.stream_url.as_deref()?)?;
                Some((t.clone(), stream_ref))
            })
            .collect();
        if !remote.is_empty() {
            if let Err(e) = self.library.remember_remote_tracks(&remote) {
                log(format!("playlists: could not save server songs: {e:#}"));
            }
        }
    }

    /// Gives playlist songs from music servers their stream address.
    fn resolve_server_songs(&self, tracks: &mut [Track]) {
        for t in tracks.iter_mut().filter(|t| t.stream_url.is_none()) {
            if is_episode(t) {
                t.stream_url = self.library.remote_stream_ref(&t.path).ok().flatten();
                continue;
            }
            let Some(cfg) = self.all_sources().find(|c| servers::owns_track(c, &t.path)) else { continue };
            if let Ok(Some(stream_ref)) = self.library.remote_stream_ref(&t.path) {
                t.stream_url = Some(servers::stream_url(cfg, &stream_ref));
            }
        }
    }

    pub fn open_playlist(&mut self, index: usize) {
        let Some(pl) = self.playlists.get(index).cloned() else { return };
        self.current_playlist = Some(index);
        let mut tracks = self.library.playlist_tracks(pl.id).unwrap_or_default();
        self.resolve_server_songs(&mut tracks);
        if pl.podcast {
            self.link_playlist_episodes(&mut tracks);
        }
        self.playlist_tracks = tracks;
        let total: u64 = self.playlist_tracks.iter().map(|t| t.duration_ms).sum();
        let (one, many) = if pl.podcast { ("episode", "episodes") } else { ("song", "songs") };
        let info = format!("{} • {}", plural(self.playlist_tracks.len(), one, many), long_duration(total));
        let items: Vec<TrackItem> = self
            .playlist_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| self.track_item(t, (i + 1).to_string()))
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_current_playlist(index as i32);
            ui.set_playlist_name(pl.name.as_str().into());
            ui.set_playlist_podcast(pl.podcast);
            ui.set_playlist_info(info.into());
            ui.set_playlist_tracks(model(items));
        }
    }

    /// Episodes of a podcast playlist: known again as episodes of their
    /// show, so they continue where they were left, are marked as played,
    /// and show the show's cover.
    fn link_playlist_episodes(&mut self, tracks: &mut [Track]) {
        if !tracks.iter().any(|t| is_episode(t) && !self.episode_keys.contains_key(&t.path)) {
            return;
        }
        let feeds: Vec<String> = self.podcasts.iter().map(|p| p.show.feed_url.clone()).collect();
        let mut found: HashMap<PathBuf, Track> = HashMap::new();
        for feed in feeds {
            for state in self.library.episodes(&feed).unwrap_or_default() {
                if let Some(t) = self.episode_track(&feed, &state) {
                    found.insert(t.path.clone(), t);
                }
            }
        }
        for t in tracks.iter_mut().filter(|t| is_episode(t)) {
            if let Some(ep) = found.remove(&t.path) {
                *t = ep;
            }
        }
    }

    /// Moves a song of the open playlist to another position and saves it.
    pub fn move_playlist_track(&mut self, from: usize, to: usize) {
        let Some(id) = self.current_playlist_id() else { return };
        if from == to || from >= self.playlist_tracks.len() || to >= self.playlist_tracks.len() {
            return;
        }
        if let Err(e) = self.library.move_in_playlist(id, from, to) {
            self.show_toast(&format!("Could not move the song: {e}"));
        }
        self.open_playlist_id(id);
    }

    fn create_playlist_with(&mut self, base: &str, paths: &[PathBuf]) -> Option<i64> {
        self.create_playlist_of(base, paths, false)
    }

    /// A new music or podcast playlist holding `paths`.
    fn create_playlist_of(&mut self, base: &str, paths: &[PathBuf], podcast: bool) -> Option<i64> {
        let name = self.unique_playlist_name(base);
        match self.library.create_playlist_of(&name, podcast).and_then(|id| self.library.add_to_playlist(id, paths).map(|_| id)) {
            Ok(id) => {
                self.refresh_playlists();
                Some(id)
            }
            Err(e) => {
                self.show_toast(&format!("Could not create the playlist: {e}"));
                None
            }
        }
    }

    pub fn new_playlist(&mut self) {
        if let Some(id) = self.create_playlist_with("New Playlist", &[]) {
            self.open_playlist_id(id);
        }
    }

    pub fn rename_playlist(&mut self, name: &str) {
        let (Some(id), name) = (self.current_playlist_id(), name.trim()) else { return };
        if name.is_empty() {
            return;
        }
        if let Err(e) = self.library.rename_playlist(id, name) {
            self.show_toast(&format!("Could not rename: {e}"));
        }
        self.open_playlist_id(id);
    }

    pub fn delete_playlist(&mut self) {
        let Some(id) = self.current_playlist_id() else { return };
        let name = self.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        if let Err(e) = self.library.delete_playlist(id) {
            self.show_toast(&format!("Could not delete: {e}"));
            return;
        }
        self.current_playlist = None;
        self.refresh_playlists();
        if let Some(ui) = self.ui() {
            ui.set_current_playlist(-1);
            ui.set_page(0);
        }
        self.show_toast(&format!("Deleted \"{name}\""));
    }

    pub fn export_playlist(&mut self, path: PathBuf) {
        match m3u::write(&path, &self.playlist_tracks) {
            Ok(()) => self.show_toast(&format!("Exported to {}", path.display())),
            Err(e) => self.show_toast(&format!("Export failed: {e}")),
        }
    }

    pub fn import_playlist(&mut self, path: PathBuf) {
        let paths: Vec<PathBuf> = match m3u::read(&path) {
            Ok(p) => p.into_iter().filter(|p| p.is_file()).collect(),
            Err(e) => {
                self.show_toast(&format!("Could not read the playlist: {e}"));
                return;
            }
        };
        if paths.is_empty() {
            self.show_toast("No playable files found in that playlist");
            return;
        }
        let base = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Imported".into());
        if let Some(id) = self.create_playlist_with(&base, &paths) {
            self.open_playlist_id(id);
            if let Some(ui) = self.ui() {
                ui.set_page(8);
            }
            self.show_toast(&format!("Imported {}", plural(paths.len(), "song", "songs")));
        }
    }

    pub fn play_playlist(&mut self, shuffle: bool) {
        self.play_tracks(self.playlist_tracks.clone(), 0, shuffle);
    }

    pub fn play_playlist_track(&mut self, index: usize) {
        self.play_tracks(self.playlist_tracks.clone(), index, false);
    }

    pub fn save_queue_as_playlist(&mut self) {
        let tracks: Vec<Track> = self
            .queue
            .iter()
            .filter_map(|i| match i {
                Item::Track(t) => Some(t.clone()),
                Item::Station(_) => None,
            })
            .collect();
        self.remember_server_songs(&tracks);
        let paths: Vec<PathBuf> = tracks.into_iter().map(|t| t.path).collect();
        if paths.is_empty() {
            self.show_toast("The queue has no songs to save");
            return;
        }
        if let Some(id) = self.create_playlist_with("Saved Queue", &paths) {
            self.open_playlist_id(id);
            if let Some(ui) = self.ui() {
                ui.set_page(8);
            }
        }
    }

    // ------------------------------------------------------------------
    // Music servers (Jellyfin, Plex, OpenSubsonic)
    // ------------------------------------------------------------------

    fn refresh_servers(&mut self) {
        let items: Vec<ServerItem> = self
            .settings
            .servers
            .iter()
            .map(|s| ServerItem {
                name: s.name.as_str().into(),
                info: format!("{} • {}{}", s.kind.label(), s.url, if s.user.is_empty() { String::new() } else { format!(" • {}", s.user) }).into(),
                kind: badge_kind(s),
            })
            .collect();
        let catalogs: Vec<ServerItem> = self
            .settings
            .catalogs
            .iter()
            .map(|c| ServerItem {
                name: c.name.as_str().into(),
                info: match c.kind {
                    ServerKind::Jamendo => "Creative Commons music".into(),
                    _ => "Open music platform".into(),
                },
                kind: badge_kind(c),
            })
            .collect();
        let jamendo = self.settings.catalogs.iter().find(|c| c.kind == ServerKind::Jamendo).map(|c| c.token.clone());
        let audius = self.settings.catalogs.iter().find(|c| c.kind == ServerKind::Audius).map(|c| c.token.clone());
        if let Some(ui) = self.ui() {
            ui.set_servers(model(items));
            ui.set_current_server(self.server.index.filter(|_| !self.server.catalog).map(|i| i as i32).unwrap_or(-1));
            ui.set_catalogs(model(catalogs));
            ui.set_current_catalog(self.server.index.filter(|_| self.server.catalog).map(|i| i as i32).unwrap_or(-1));
            ui.set_jamendo_on(jamendo.is_some());
            ui.set_jamendo_key(jamendo.unwrap_or_default().into());
            ui.set_audius_on(audius.is_some());
            ui.set_audius_key(audius.unwrap_or_default().into());
        }
        self.refresh_source_chips();
    }

    // ------------------------------------------------------------------
    // Online catalogs (Jamendo, Audius): the user's own keys
    // ------------------------------------------------------------------

    /// The open server or catalog.
    fn open_cfg(&self) -> Option<ServerConfig> {
        let list = if self.server.catalog { &self.settings.catalogs } else { &self.settings.servers };
        self.server.index.and_then(|i| list.get(i)).cloned()
    }

    /// Servers and online catalogs: where a saved song can come from.
    fn all_sources(&self) -> impl Iterator<Item = &ServerConfig> {
        self.settings.servers.iter().chain(self.settings.catalogs.iter())
    }

    /// Settings: turn on a catalog with the user's key (Jamendo: required,
    /// Audius: may be empty). The key is checked first.
    pub fn connect_catalog(&mut self, jamendo: bool, key: String) {
        let kind = if jamendo { ServerKind::Jamendo } else { ServerKind::Audius };
        if let Some(ui) = self.ui() {
            ui.set_catalog_busy(true);
            ui.set_catalog_status_jamendo(jamendo);
            ui.set_catalog_error(false);
            ui.set_catalog_status(format!("Checking {}…", kind.label()).into());
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = servers::connect(kind, "", "", &key).map_err(|e| {
                log(format!("catalogs: {} failed: {e:#}", kind.label()));
                format!("{e:#}")
            });
            let _ = tx.send(Bg::CatalogConnected(result));
        });
    }

    fn on_catalog_connected(&mut self, result: Result<ServerConfig, String>) {
        if let Some(ui) = self.ui() {
            ui.set_catalog_busy(false);
        }
        match result {
            Ok(cfg) => {
                log(format!("catalogs: {} is on", cfg.name));
                let key = server_key(&cfg);
                match self.settings.catalogs.iter().position(|c| c.kind == cfg.kind) {
                    Some(i) => self.settings.catalogs[i] = cfg.clone(),
                    None => self.settings.catalogs.push(cfg.clone()),
                }
                self.server.cache.remove(&key);
                self.save_settings();
                self.refresh_servers();
                if let Some(ui) = self.ui() {
                    ui.set_catalog_status(format!("{} is ready — find it in the sidebar under Online.", cfg.name).into());
                }
                self.show_toast(&format!("{} is ready", cfg.name));
            }
            Err(e) => {
                if let Some(ui) = self.ui() {
                    ui.set_catalog_error(true);
                    ui.set_catalog_status(e.into());
                }
            }
        }
    }

    /// Settings: turn a catalog off (and forget its key).
    pub fn remove_catalog(&mut self, jamendo: bool) {
        let kind = if jamendo { ServerKind::Jamendo } else { ServerKind::Audius };
        let Some(index) = self.settings.catalogs.iter().position(|c| c.kind == kind) else { return };
        let removed = self.settings.catalogs.remove(index);
        self.server.cache.remove(&server_key(&removed));
        if self.music_source == MusicSource::Server(server_key(&removed)) {
            self.music_source = MusicSource::All;
            self.reload_library();
        }
        if self.server.catalog {
            match self.server.index {
                Some(i) if i == index => {
                    self.server.index = None;
                    self.server.catalog = false;
                    if let Some(ui) = self.ui() {
                        if ui.get_page() == 9 || (ui.get_page() == 5 && self.album_from_server) {
                            ui.set_page(0);
                        }
                    }
                }
                Some(i) if i > index => self.server.index = Some(i - 1),
                _ => {}
            }
        }
        self.save_settings();
        self.refresh_servers();
        if let Some(ui) = self.ui() {
            ui.set_catalog_status(SharedString::new());
        }
        self.show_toast(&format!("{} is off", removed.name));
    }

    pub fn open_catalog(&mut self, index: usize) {
        let Some(cfg) = self.settings.catalogs.get(index).cloned() else { return };
        self.server.index = Some(index);
        self.server.catalog = true;
        if let Some(ui) = self.ui() {
            ui.set_server_name(cfg.name.as_str().into());
            ui.set_current_server(-1);
            ui.set_current_catalog(index as i32);
            ui.set_server_catalog(true);
        }
        if self.server.cache.contains_key(&server_key(&cfg)) {
            self.show_server_albums();
        } else {
            self.load_server_albums(cfg);
        }
    }

    /// The search field of an online catalog: albums and songs matching
    /// `query` (empty: back to what's popular).
    pub fn search_catalog(&mut self, query: String) {
        let Some(cfg) = self.open_cfg().filter(|c| c.kind.is_catalog()) else { return };
        if query.trim().is_empty() {
            self.show_server_albums();
            return;
        }
        let request = self.server_request.fetch_add(1, Ordering::Relaxed) + 1;
        self.server.shown.clear();
        self.server.model = None;
        if let Some(ui) = self.ui() {
            ui.set_server_albums(ModelRc::default());
            ui.set_server_loading(true);
            ui.set_server_status(format!("Searching {}…", cfg.name).into());
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = unitn_core::catalogs::search(&cfg, &query).map_err(|e| {
                log(format!("catalogs: searching {} failed: {e:#}", cfg.name));
                format!("{e:#}")
            });
            let _ = tx.send(Bg::CatalogSearch { request, result });
        });
    }

    pub fn connect_server(&mut self, kind: i32, url: String, user: String, secret: String) {
        if kind == 1 {
            self.sign_in_with_plex(url);
            return;
        }
        if url.trim().is_empty() {
            if let Some(ui) = self.ui() {
                ui.set_server_dialog_status("Enter the server's address.".into());
            }
            return;
        }
        let kind = if kind == 2 { ServerKind::Subsonic } else { ServerKind::Jellyfin };
        if let Some(ui) = self.ui() {
            ui.set_server_connecting(true);
            ui.set_server_dialog_status(format!("Connecting to {}…", kind.label()).into());
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = servers::connect(kind, &url, &user, &secret).map_err(|e| {
                log(format!("servers: connecting to {} failed: {e:#}", kind.label()));
                format!("{e:#}")
            });
            let _ = tx.send(Bg::ServerConnected(result));
        });
    }

    /// Plex: sign in on plex.tv in the browser (works with two-factor
    /// sign-in), then connect with the token. The address is optional.
    fn sign_in_with_plex(&mut self, url: String) {
        let login = self.plex_login.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(ui) = self.ui() {
            ui.set_server_connecting(true);
            let status = if url.trim().is_empty() { "Opening the Plex sign-in page…" } else { "Connecting to Plex…" };
            ui.set_server_dialog_status(status.into());
        }
        let (tx, current) = (self.bg_tx.clone(), self.plex_login.clone());
        thread::spawn(move || {
            let alive = || current.load(Ordering::SeqCst) == login;
            let result = (|| -> anyhow::Result<Option<ServerConfig>> {
                // With an address, first try without signing in: Plex can let
                // the home network in without one.
                let mut url = url;
                let candidates = if url.trim().is_empty() {
                    // No address: look on the local network first (GDM).
                    let _ = tx.send(Bg::PlexStatus { login, text: "Looking for Plex servers on your network…".into() });
                    servers::plex_discover(Duration::from_secs(3)).into_iter().map(|f| f.url).collect()
                } else {
                    vec![url.clone()]
                };
                for candidate in &candidates {
                    if !alive() {
                        return Ok(None);
                    }
                    match servers::plex_connect_open(candidate) {
                        Ok(cfg) => {
                            log("servers: Plex lets us in without signing in");
                            return Ok(Some(cfg));
                        }
                        Err(e) => log(format!("servers: Plex without sign-in at {candidate}: {e:#}")),
                    }
                }
                if !alive() {
                    return Ok(None);
                }
                // Signing in is needed: use the server found nearby, if any.
                if url.trim().is_empty() {
                    if let Some(first) = candidates.first() {
                        url = first.clone();
                    }
                }
                let pin = servers::plex_pin_start()?;
                let opened = open_in_browser(&pin.auth_url);
                let _ = tx.send(Bg::PlexWaiting { login, code: pin.link_code.clone(), opened });
                let deadline = std::time::Instant::now() + Duration::from_secs(15 * 60);
                let mut last_err = None;
                let token = loop {
                    thread::sleep(Duration::from_secs(2));
                    if !alive() {
                        return Ok(None);
                    }
                    if std::time::Instant::now() > deadline {
                        return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("The Plex sign-in timed out. Please try again.")));
                    }
                    match servers::plex_pin_token(&pin) {
                        Ok(Some(token)) => break token,
                        Ok(None) => {}
                        Err(e) if e.to_string().contains("expired") => return Err(e),
                        // While the browser is in front, Android may cut this
                        // app off the network (data saver, battery saving):
                        // keep asking until the user comes back.
                        Err(e) => {
                            log(format!("servers: Plex sign-in check failed, retrying: {e:#}"));
                            last_err = Some(e);
                        }
                    }
                };
                log("servers: Plex sign-in approved, connecting");
                let _ = tx.send(Bg::PlexApproved { login });
                Ok(Some(servers::plex_connect_account(&url, &token, pin.device_id)?))
            })();
            if !alive() {
                return;
            }
            let result = match result {
                Ok(Some(cfg)) => Ok(cfg),
                Ok(None) => return,
                Err(e) => {
                    log(format!("servers: Plex sign-in failed: {e:#}"));
                    Err(format!("{e:#}"))
                }
            };
            let _ = tx.send(Bg::ServerConnected(result));
        });
    }

    fn on_plex_waiting(&mut self, login: u64, code: Option<String>, opened: bool) {
        if login != self.plex_login.load(Ordering::SeqCst) {
            return;
        }
        let text = match (opened, code) {
            (true, Some(code)) => format!(
                "Finish signing in to Plex in your browser. If no page opened, go to plex.tv/link and enter the code {code}."
            ),
            (true, None) => "Finish signing in to Plex in your browser.".to_string(),
            (false, Some(code)) => format!("Go to plex.tv/link in your browser and enter the code {code}."),
            (false, None) => "Couldn't open your browser. Please try again.".to_string(),
        };
        if let Some(ui) = self.ui() {
            ui.set_server_dialog_status(text.into());
        }
    }

    /// The "Add server" dialog was closed: stop waiting for a Plex sign-in.
    pub fn close_server_dialog(&mut self) {
        self.plex_login.fetch_add(1, Ordering::SeqCst);
        self.plex_find += 1;
        self.plex_found.clear();
        if let Some(ui) = self.ui() {
            ui.set_plex_searching(false);
            ui.set_plex_found(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
            ui.set_server_url_text(SharedString::new());
            ui.set_server_dialog(false);
            ui.set_server_connecting(false);
            ui.set_server_dialog_status(SharedString::new());
        }
    }

    /// The Add server dialog switched to Plex: look for servers on the
    /// network in the background. The address box stays usable meanwhile.
    pub fn find_plex(&mut self) {
        self.plex_find += 1;
        let request = self.plex_find;
        if let Some(ui) = self.ui() {
            ui.set_plex_searching(true);
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let found = servers::plex_discover(Duration::from_secs(4));
            let _ = tx.send(Bg::PlexFound { request, found });
        });
    }

    fn on_plex_found(&mut self, request: u64, found: Vec<servers::FoundPlex>) {
        if request != self.plex_find {
            return;
        }
        let Some(ui) = self.ui() else { return };
        ui.set_plex_searching(false);
        let labels: Vec<SharedString> = found
            .iter()
            .map(|f| format!("{} · {}", f.name, f.url.trim_start_matches("http://")).into())
            .collect();
        ui.set_plex_found(ModelRc::new(VecModel::from(labels)));
        // One server and nothing typed yet: fill it in.
        if found.len() == 1 && ui.get_server_url_text().trim().is_empty() {
            ui.set_server_url_text(found[0].url.clone().into());
        }
        self.plex_found = found;
    }

    pub fn pick_plex(&mut self, i: usize) {
        if let (Some(f), Some(ui)) = (self.plex_found.get(i), self.ui()) {
            ui.set_server_url_text(f.url.clone().into());
        }
    }

    fn on_server_connected(&mut self, result: Result<ServerConfig, String>) {
        if let Some(ui) = self.ui() {
            ui.set_server_connecting(false);
        }
        match result {
            Ok(cfg) => {
                log(format!("servers: connected to {} ({})", cfg.name, cfg.kind.label()));
                let key = server_key(&cfg);
                let index = match self.settings.servers.iter().position(|s| server_key(s) == key) {
                    Some(i) => {
                        self.settings.servers[i] = cfg.clone();
                        i
                    }
                    None => {
                        self.settings.servers.push(cfg.clone());
                        self.settings.servers.len() - 1
                    }
                };
                self.server.cache.remove(&key);
                self.save_settings();
                self.refresh_servers();
                self.show_toast(&format!("Connected to {}", cfg.name));
                if let Some(ui) = self.ui() {
                    ui.set_server_dialog(false);
                    ui.set_server_dialog_status(SharedString::new());
                    ui.set_page(9);
                }
                self.open_server(index);
            }
            Err(e) => {
                if let Some(ui) = self.ui() {
                    ui.set_server_dialog_status(e.into());
                }
            }
        }
    }

    pub fn remove_server(&mut self, index: usize) {
        if index >= self.settings.servers.len() {
            return;
        }
        let removed = self.settings.servers.remove(index);
        self.server.cache.remove(&server_key(&removed));
        if let Err(e) = self.library.forget_server(&server_key(&removed)) {
            log(format!("servers: could not forget albums: {e:#}"));
        }
        if self.music_source == MusicSource::Server(server_key(&removed)) {
            self.music_source = MusicSource::All;
        }
        if self.album_from_server && self.open_server_key.as_deref() == Some(server_key(&removed).as_str()) {
            if let Some(ui) = self.ui() {
                if ui.get_page() == 5 {
                    ui.set_page(0);
                }
            }
        }
        match self.server.index.filter(|_| !self.server.catalog) {
            Some(i) if i == index => {
                self.server.index = None;
                if let Some(ui) = self.ui() {
                    if ui.get_page() == 9 || (ui.get_page() == 5 && self.album_from_server) {
                        ui.set_page(0);
                    }
                }
            }
            Some(i) if i > index => self.server.index = Some(i - 1),
            _ => {}
        }
        self.save_settings();
        self.refresh_servers();
        self.reload_library();
        self.show_toast(&format!("Removed {}", removed.name));
    }

    pub fn open_server(&mut self, index: usize) {
        let Some(cfg) = self.settings.servers.get(index).cloned() else { return };
        self.server.index = Some(index);
        self.server.catalog = false;
        if let Some(ui) = self.ui() {
            ui.set_server_name(cfg.name.as_str().into());
            ui.set_current_server(index as i32);
            ui.set_current_catalog(-1);
            ui.set_server_catalog(false);
        }
        let key = server_key(&cfg);
        if !self.server.cache.contains_key(&key) && self.library.server_synced(&key).ok().flatten().is_some() {
            // What the library saved, sorted like the server sends it.
            let mut saved: Vec<ServerAlbum> =
                self.library.server_albums(Some(&key), None, None).unwrap_or_default().into_iter().map(|(_, a)| a).collect();
            if !saved.is_empty() {
                saved.sort_by_cached_key(|a| (a.artist.to_lowercase(), a.title.to_lowercase()));
                self.server.cache.insert(key.clone(), saved);
            }
        }
        if self.server.cache.contains_key(&key) {
            self.show_server_albums();
        } else {
            self.load_server_albums(cfg);
        }
    }

    pub fn refresh_server(&mut self) {
        let Some(cfg) = self.open_cfg() else { return };
        self.server.cache.remove(&server_key(&cfg));
        self.load_server_albums(cfg);
    }

    fn load_server_albums(&mut self, cfg: ServerConfig) {
        let request = self.server_request.fetch_add(1, Ordering::Relaxed) + 1;
        self.server.shown.clear();
        self.server.model = None;
        if let Some(ui) = self.ui() {
            ui.set_server_albums(ModelRc::default());
            ui.set_server_loading(true);
            ui.set_server_status(format!("Loading albums from {}…", cfg.name).into());
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = servers::albums(&cfg).map_err(|e| {
                log(format!("servers: albums from {} failed: {e:#}", cfg.name));
                format!("{e:#}")
            });
            let _ = tx.send(Bg::ServerAlbums { request, key: server_key(&cfg), result });
        });
    }

    /// Shows the albums of the open server; covers follow the scrolling.
    fn show_server_albums(&mut self) {
        let Some(cfg) = self.open_cfg() else { return };
        let key = server_key(&cfg);
        let all = self.server.cache.get(&key).cloned().unwrap_or_default();
        let status = match cfg.kind {
            ServerKind::Jamendo => "Popular this week · free music under Creative Commons licences".to_string(),
            ServerKind::Audius => "Trending this week on Audius".to_string(),
            _ => plural(all.len(), "album", "albums"),
        };
        self.show_album_cards(all, status);
    }

    /// Shows album cards on the server page (a server's albums, or what
    /// an online catalog found).
    fn show_album_cards(&mut self, all: Vec<ServerAlbum>, status: String) {
        let items: Vec<AlbumItem> = all
            .iter()
            .map(|a| {
                let album = Album {
                    title: a.title.clone(),
                    artist: a.artist.clone(),
                    year: a.year,
                    ..Default::default()
                };
                self.album_item_lazy(&album)
            })
            .collect();
        self.server.shown = all;
        let model = Rc::new(VecModel::from(items));
        self.server.model = Some(model.clone());
        if let Some(ui) = self.ui() {
            ui.set_server_albums(ModelRc::from(model));
            ui.set_server_loading(false);
            ui.set_server_status(status.into());
        }
        self.server_albums_visible(0, 23);
    }

    // ------------------------------------------------------------------
    // Server albums in the library, and their covers
    // ------------------------------------------------------------------

    /// Fetches the album lists of the servers for the library: all of them
    /// (`force`), or those not fetched for a while.
    pub fn sync_servers(&mut self, force: bool) {
        let now = unix_now();
        for cfg in self.settings.servers.clone() {
            let key = server_key(&cfg);
            // Songs came later than albums: fetch servers without them too.
            let fresh = self.library.server_synced(&key).ok().flatten().is_some_and(|t| now - t < SERVER_SYNC_SECS)
                && self.library.server_has_tracks(&key).unwrap_or(false);
            if (fresh && !force) || self.server_syncing.contains(&key) {
                continue;
            }
            self.server_syncing.insert(key.clone());
            let tx = self.bg_tx.clone();
            thread::spawn(move || {
                let result = servers::albums(&cfg).map_err(|e| {
                    log(format!("servers: library sync of {} failed: {e:#}", cfg.name));
                    format!("{e:#}")
                });
                let albums = result.as_ref().ok().cloned();
                let _ = tx.send(Bg::ServerSynced { key: key.clone(), result });
                // Then the songs, so they can be searched and listed offline.
                let Some(albums) = albums else { return };
                match servers::all_tracks(&cfg, &albums) {
                    Ok(list) => {
                        let tracks = list
                            .into_iter()
                            .filter_map(|t| {
                                let r = servers::stream_ref(&cfg, t.stream_url.as_deref()?)?;
                                Some((Track { stream_url: None, ..t }, r))
                            })
                            .collect();
                        let _ = tx.send(Bg::ServerSongs { key, tracks });
                    }
                    Err(e) => log(format!("servers: song list of {} failed: {e:#}", cfg.name)),
                }
            });
        }
    }

    fn on_server_songs(&mut self, key: String, tracks: Vec<(Track, String)>) {
        if !self.settings.servers.iter().any(|c| server_key(c) == key) {
            return; // removed meanwhile
        }
        log(format!("servers: library has {} songs from {key}", tracks.len()));
        if let Err(e) = self.library.replace_server_tracks(&key, &tracks) {
            log(format!("servers: could not save songs: {e:#}"));
            return;
        }
        self.reload_library();
    }

    fn on_server_synced(&mut self, key: String, result: Result<Vec<ServerAlbum>, String>) {
        self.server_syncing.remove(&key);
        let Ok(list) = result else { return };
        if !self.settings.servers.iter().any(|c| server_key(c) == key) {
            return; // removed meanwhile
        }
        log(format!("servers: library has {} albums from {key}", list.len()));
        if let Err(e) = self.library.replace_server_albums(&key, &list, unix_now()) {
            log(format!("servers: could not save albums: {e:#}"));
            return;
        }
        self.server.cache.insert(key, list);
        self.reload_library();
    }

    /// The library's album covers from `first` to `last` are on screen:
    /// shows the server covers that are saved and fetches missing ones.
    pub fn albums_visible(&mut self, first: usize, last: usize) {
        let Some(model) = self.albums_model.clone() else { return };
        let end = last.min(self.album_origins.len().saturating_sub(1));
        let mut found_any = false;
        for i in first..=end {
            let Some(Some((key, sa))) = self.album_origins.get(i).cloned() else { continue };
            if self.albums.get(i).is_some_and(|a| a.cover.is_some()) {
                continue;
            }
            match scanner::cached_cover(&self.paths.covers.join("servers"), &server_cover_key(&key, &sa.id)) {
                // Saved before: shown as a small copy like every other cover
                // on screen (see `sync_thumbs`).
                Some(c) => {
                    if let Some(album) = self.albums.get_mut(i) {
                        album.cover = Some(c);
                        found_any = true;
                    }
                }
                None => self.show_or_fetch_cover(&model, i, &key, &sa, None),
            }
        }
        if found_any {
            self.sync_thumbs();
        }
    }

    /// Same for the albums page of one server.
    pub fn server_albums_visible(&mut self, first: usize, last: usize) {
        let Some(model) = self.server.model.clone() else { return };
        let Some(key) = self.open_cfg().map(|c| server_key(&c)) else { return };
        let covers_dir = self.paths.covers.join("servers");
        let end = last.min(self.server.shown.len().saturating_sub(1));
        for i in first..=end {
            let Some(sa) = self.server.shown.get(i).cloned() else { continue };
            let cover = scanner::cached_cover(&covers_dir, &server_cover_key(&key, &sa.id));
            self.show_or_fetch_cover(&model, i, &key, &sa, cover);
        }
    }

    fn show_or_fetch_cover(
        &mut self,
        model: &Rc<VecModel<AlbumItem>>,
        row: usize,
        key: &str,
        sa: &ServerAlbum,
        cover: Option<PathBuf>,
    ) {
        let Some(mut item) = model.row_data(row) else { return };
        if item.has_cover {
            return;
        }
        if cover.is_some() {
            let (image, has) = self.cover(&cover);
            if has {
                item.cover = image;
                item.has_cover = true;
                model.set_row_data(row, item);
            }
            return;
        }
        let Some(url) = sa.image_url.clone() else { return };
        let cover_key = server_cover_key(key, &sa.id);
        if !self.covers_requested.insert(cover_key) {
            return;
        }
        let (start, dropped) = {
            let mut jobs = self.cover_jobs.lock().unwrap();
            jobs.queue.push((key.to_string(), sa.id.clone(), url));
            // Covers scrolled past long ago wait for the next time they show.
            let extra = jobs.queue.len().saturating_sub(MAX_COVER_JOBS);
            let dropped: Vec<_> = jobs.queue.drain(..extra).collect();
            let start = jobs.running < COVER_WORKERS && jobs.running < jobs.queue.len();
            if start {
                jobs.running += 1;
            }
            (start, dropped)
        };
        for (k, id, _) in dropped {
            self.covers_requested.remove(&server_cover_key(&k, &id));
        }
        if start {
            self.start_cover_worker();
        }
    }

    /// One of the cover download threads: takes the latest wish first (what
    /// was scrolled to last), until the queue is empty.
    fn start_cover_worker(&self) {
        let (jobs, tx) = (self.cover_jobs.clone(), self.bg_tx.clone());
        let covers_dir = self.paths.covers.join("servers");
        thread::spawn(move || {
            let _ = std::fs::create_dir_all(&covers_dir);
            loop {
                let next = {
                    let mut j = jobs.lock().unwrap();
                    match j.queue.pop() {
                        Some(job) => job,
                        None => {
                            j.running -= 1;
                            return;
                        }
                    }
                };
                let (key, id, url) = next;
                match servers::fetch_image(&url) {
                    Ok(data) => {
                        if let Some(path) = scanner::save_cover(&data, &covers_dir, &server_cover_key(&key, &id)) {
                            let _ = tx.send(Bg::ServerCover { key, id, path });
                        }
                    }
                    Err(e) => log(format!("servers: cover of {id} failed: {e:#}")),
                }
            }
        });
    }

    fn on_server_cover(&mut self, key: String, id: String, path: PathBuf) {
        // In the library grid the cover is shown as a small copy, like every
        // other cover on screen (see `sync_thumbs`).
        let mut in_library = false;
        for (i, o) in self.album_origins.iter().enumerate() {
            if matches!(o, Some((k, a)) if *k == key && a.id == id) {
                if let Some(album) = self.albums.get_mut(i) {
                    album.cover = Some(path.clone());
                    in_library = true;
                }
            }
        }
        if in_library {
            self.sync_thumbs();
        }
        // The server's own page.
        let open = self.open_cfg().map(|c| server_key(&c));
        if let (Some(model), Some(true)) = (self.server.model.clone(), open.map(|k| k == key)) {
            if let Some(i) = self.server.shown.iter().position(|a| a.id == id) {
                let (image, has) = self.cover(&Some(path));
                if let (true, Some(mut row)) = (has, model.row_data(i)) {
                    row.cover = image;
                    row.has_cover = true;
                    model.set_row_data(i, row);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Source chips (All / Phone / each server)
    // ------------------------------------------------------------------

    fn refresh_source_chips(&mut self) {
        // Servers, then the online catalogs (Jamendo, Audius).
        let names: Vec<SharedString> = self.all_sources().map(|c| SharedString::from(c.name.as_str())).collect();
        let selected = match &self.music_source {
            MusicSource::All => 0,
            MusicSource::Phone => 1,
            MusicSource::Server(k) => self.all_sources().position(|c| &server_key(c) == k).map(|i| i as i32 + 2).unwrap_or(0),
        };
        let server_name = match &self.music_source {
            MusicSource::Server(k) => self.all_sources().find(|c| &server_key(c) == k).map(|c| c.name.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        if let Some(ui) = self.ui() {
            ui.set_source_names(model(names));
            ui.set_source_selected(selected);
            ui.set_source_server_name(server_name.into());
        }
    }

    /// A source chip was tapped: 0 = all, 1 = this device, 2.. = a server.
    pub fn select_source(&mut self, index: i32) {
        let source = match index {
            0 => MusicSource::All,
            1 => MusicSource::Phone,
            i => match self.all_sources().nth((i - 2) as usize) {
                Some(c) => MusicSource::Server(server_key(c)),
                None => MusicSource::All,
            },
        };
        if source == self.music_source {
            return;
        }
        self.music_source = source;
        self.catalog_view = None;
        let query = self.query.clone();
        self.search_library(&query);
    }

    /// The album header for a server album (with its cached cover).
    fn server_album(&self, album: &ServerAlbum, tracks: &[Track]) -> Album {
        Album {
            title: album.title.clone(),
            artist: album.artist.clone(),
            year: album.year,
            track_count: tracks.len() as u32,
            duration_ms: tracks.iter().map(|t| t.duration_ms).sum(),
            cover: tracks.first().and_then(|t| t.cover.clone()).or_else(|| self.server_cover_of(album)),
            added: 0,
        }
    }

    fn server_cover_of(&self, album: &ServerAlbum) -> Option<PathBuf> {
        let key = self.open_server_key.as_ref()?;
        scanner::cached_cover(&self.paths.covers.join("servers"), &server_cover_key(key, &album.id))
    }

    pub fn open_server_album(&mut self, index: usize) {
        let Some(album) = self.server.shown.get(index).cloned() else { return };
        let Some(cfg) = self.open_cfg() else { return };
        self.load_server_album(cfg, album, false);
    }

    /// Opens a server album and fetches its songs. `in_library`: opened
    /// from the library's Albums (Back returns there).
    fn load_server_album(&mut self, cfg: ServerConfig, album: ServerAlbum, in_library: bool) {
        self.album_in_library = in_library;
        self.open_server_key = Some(server_key(&cfg));
        self.set_album_from_server(true);
        let header = self.server_album(&album, &[]);
        self.show_album_tracks(header, Vec::new());
        if let Some(ui) = self.ui() {
            ui.set_album_info("Loading songs…".into());
        }
        let request = self.server_request.load(Ordering::Relaxed);
        // A catalog's song list holds songs from many albums: its card's
        // cover belongs to the first song only.
        let cover = if album.id.starts_with('@') { None } else { self.server_cover_of(&album) };
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = servers::album_tracks(&cfg, &album)
                .map(|mut tracks| {
                    for t in &mut tracks {
                        t.cover = cover.clone();
                    }
                    tracks
                })
                .map_err(|e| {
                    log(format!("servers: songs of {} failed: {e:#}", album.title));
                    format!("{e:#}")
                });
            let _ = tx.send(Bg::ServerTracks { request, album, result });
        });
    }

    // ------------------------------------------------------------------
    // "Fix album info"
    // ------------------------------------------------------------------

    fn open_fix_dialog(&mut self) {
        if self.album_from_server {
            return;
        }
        let Some(album) = self.open_album.clone() else { return };
        self.fix = FixState { target: Some((album.artist.clone(), album.title.clone())), ..Default::default() };
        let (image, has) = self.cover(&album.cover);
        if let Some(ui) = self.ui() {
            ui.set_fix_artist(album.artist.as_str().into());
            ui.set_fix_album(album.title.as_str().into());
            ui.set_fix_selected(-1);
            ui.set_fix_busy(false);
            ui.set_fix_status(SharedString::new());
            ui.set_fix_preview(image);
            ui.set_fix_has_preview(has);
            ui.set_fix_visible(true);
        }
        self.push_fix_rows();
        let artist = if album.artist == "Unknown Artist" { String::new() } else { album.artist };
        self.fix_search(artist, album.title);
    }

    pub fn close_fix_dialog(&mut self) {
        self.fix_request.fetch_add(1, Ordering::Relaxed); // stop thumbnail downloads
        self.fix = FixState::default();
        if let Some(ui) = self.ui() {
            ui.set_fix_visible(false);
        }
    }

    fn push_fix_rows(&mut self) {
        let rows = self.fix.rows.clone();
        if let Some(ui) = self.ui() {
            ui.set_fix_candidates(model(rows));
        }
    }

    fn set_fix_preview(&mut self, path: Option<PathBuf>) {
        let (image, has) = self.cover(&path);
        if let Some(ui) = self.ui() {
            ui.set_fix_preview(image);
            ui.set_fix_has_preview(has);
        }
    }

    pub fn fix_search(&mut self, artist: String, album: String) {
        if artist.trim().is_empty() && album.trim().is_empty() {
            return;
        }
        let request = self.fix_request.fetch_add(1, Ordering::Relaxed) + 1;
        self.fix.candidates.clear();
        self.fix.rows.clear();
        self.fix.selected = None;
        self.push_fix_rows();
        if let Some(ui) = self.ui() {
            ui.set_fix_selected(-1);
            ui.set_fix_busy(true);
            ui.set_fix_status("Searching MusicBrainz…".into());
        }
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = ArtFetcher::new().search_albums(&artist, &album).map_err(|e| {
                log(format!("fix: search failed: {e:#}"));
                "Search failed — are you online?".to_string()
            });
            let _ = tx.send(Bg::FixResults { request, result });
        });
    }

    fn on_fix_results(&mut self, request: u64, result: Result<Vec<AlbumCandidate>, String>) {
        if request != self.fix_request.load(Ordering::Relaxed) || self.fix.target.is_none() {
            return;
        }
        let status = match &result {
            Ok(list) if list.is_empty() => "Nothing found. Try fewer or different words.".to_string(),
            Ok(list) => format!("{} — pick the right one, then Save.", plural(list.len(), "match", "matches")),
            Err(e) => e.clone(),
        };
        let list = result.unwrap_or_default();
        self.fix.rows = list
            .iter()
            .map(|c| {
                let mut info = vec![c.artist.clone()];
                if c.year > 0 {
                    info.push(c.year.to_string());
                }
                if !c.kind.is_empty() {
                    info.push(c.kind.clone());
                }
                FixCandidate {
                    title: c.title.as_str().into(),
                    info: info.join(" • ").into(),
                    thumb: Image::default(),
                    has_thumb: false,
                }
            })
            .collect();
        self.fix.candidates = list.clone();
        self.push_fix_rows();
        if let Some(ui) = self.ui() {
            ui.set_fix_busy(false);
            ui.set_fix_status(status.into());
        }
        // Thumbnails, one after another; stops when a new search starts.
        let (current, tx, dir) = (self.fix_request.clone(), self.bg_tx.clone(), self.paths.covers.join("thumbs"));
        thread::spawn(move || {
            let _ = std::fs::create_dir_all(&dir);
            let fetcher = ArtFetcher::new();
            for (index, c) in list.iter().enumerate() {
                if current.load(Ordering::Relaxed) != request {
                    return;
                }
                if let Ok(Some(data)) = fetcher.cover_for(&c.id, 250) {
                    if let Some(path) = scanner::save_cover(&data, &dir, &format!("thumb\u{1f}{}", c.id)) {
                        let _ = tx.send(Bg::FixThumb { request, index, path });
                    }
                }
            }
        });
    }

    pub fn fix_select(&mut self, index: usize) {
        let Some(c) = self.fix.candidates.get(index).cloned() else { return };
        self.fix.selected = Some(index);
        self.fix.local_cover = None;
        let has_thumb = self.fix.rows.get(index).map(|r| r.has_thumb).unwrap_or(false);
        if let Some(ui) = self.ui() {
            ui.set_fix_selected(index as i32);
            ui.set_fix_artist(c.artist.as_str().into());
            ui.set_fix_album(c.title.as_str().into());
            ui.set_fix_status(if has_thumb { "The cover shown will be downloaded when you save." } else { "No cover found for this one (yet) — you can choose your own image." }.into());
            if has_thumb {
                let image = self.fix.rows[index].thumb.clone();
                ui.set_fix_preview(image);
                ui.set_fix_has_preview(true);
            }
        }
    }

    pub fn fix_set_local_image(&mut self, path: PathBuf) {
        if Image::load_from_path(&path).is_err() {
            self.show_toast("That image could not be opened");
            return;
        }
        self.fix.local_cover = Some(path.clone());
        self.set_fix_preview(Some(path));
        if let Some(ui) = self.ui() {
            ui.set_fix_status("Your image will be used as the cover.".into());
        }
    }

    pub fn fix_save(&mut self, artist: String, album: String) {
        let Some((old_artist, old_album)) = self.fix.target.clone() else { return };
        if self.fix.saving {
            return;
        }
        let (artist, album) = (artist.trim().to_string(), album.trim().to_string());
        if artist.is_empty() || album.is_empty() {
            if let Some(ui) = self.ui() {
                ui.set_fix_status("Artist and album can't be empty.".into());
            }
            return;
        }
        let selected = self.fix.selected.and_then(|i| self.fix.candidates.get(i).cloned());
        let year = selected.as_ref().map(|c| c.year).unwrap_or(0);
        let download = selected.filter(|_| self.fix.local_cover.is_none()).map(|c| c.id);
        let local = self.fix.local_cover.clone();
        self.fix.saving = true;
        if let Some(ui) = self.ui() {
            ui.set_fix_busy(true);
            ui.set_fix_status(if download.is_some() { "Downloading the cover…" } else { "Saving…" }.into());
        }
        let (db, covers, tx) = (self.paths.database.clone(), self.paths.covers.clone(), self.bg_tx.clone());
        thread::spawn(move || {
            let result = (|| -> anyhow::Result<(String, String, bool)> {
                let key = format!("fixed\u{1f}{}", scanner::album_key(&artist, &album));
                let data = match (&local, &download) {
                    (Some(file), _) => Some(std::fs::read(file)?),
                    (None, Some(id)) => ArtFetcher::new().cover_for(id, 500)?,
                    _ => None,
                };
                let cover = match data {
                    Some(d) => {
                        // Keyed by content, so choosing a different image takes effect.
                        let key = format!("{key}\u{1f}{}", d.len());
                        Some(scanner::save_cover(&d, &covers, &key).ok_or_else(|| anyhow::anyhow!("the image must be a JPEG or PNG"))?)
                    }
                    None => None,
                };
                Library::open(&db)?.fix_album(&old_artist, &old_album, &artist, &album, year, cover.as_deref())?;
                log(format!("fix: {old_artist} / {old_album} -> {artist} / {album} (cover: {})", cover.is_some()));
                Ok((artist, album, cover.is_some()))
            })();
            let _ = tx.send(Bg::FixSaved(result.map_err(|e| format!("{e:#}"))));
        });
    }

    pub fn track_menu_requested(&mut self, context: i32, index: i32) {
        self.menu_target = (context, index);
        // Episodes: the podcast playlists; songs: the music ones.
        self.menu_episode = None;
        if context == 6 {
            let feed = self.podcast_feed.clone();
            let state = self.podcast_episodes.get(index.max(0) as usize).cloned();
            if let (Some(feed), Some(state)) = (feed, state) {
                self.menu_episode = self.episode_track(&feed, &state);
            }
        }
        let podcast = context == 6 || {
            let tracks = if context == 4 { Vec::new() } else { self.list_tracks(context, index) };
            !tracks.is_empty() && tracks.iter().all(is_episode)
        };
        self.menu_playlists =
            self.playlists.iter().enumerate().filter(|(_, p)| p.podcast == podcast).map(|(i, _)| i).collect();
        let items: Vec<PlaylistItem> = self
            .menu_playlists
            .iter()
            .filter_map(|&i| self.playlists.get(i))
            .map(|p| PlaylistItem { name: p.name.as_str().into(), info: SharedString::new(), podcast: p.podcast })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_menu_playlists(model(items));
            ui.set_menu_podcast(podcast);
        }
        // The menu's download line: 0 none, 1 download, 2 delete the
        // download, 3 stop downloading.
        let tracks = if context == 4 { Vec::new() } else { self.list_tracks(context, index) };
        let state = if tracks.iter().any(|t| self.song_downloads.contains_key(&t.path)) {
            3
        } else if tracks.iter().any(|t| !self.is_downloaded(t) && self.can_download(t)) {
            1
        } else if tracks.iter().any(|t| self.is_downloaded(t)) {
            2
        } else {
            0
        };
        if let Some(ui) = self.ui() {
            ui.set_menu_download(state);
        }
    }

    // -----------------------------------------------------------------------
    // Downloaded songs (listening offline)
    // -----------------------------------------------------------------------

    fn is_downloaded(&self, t: &Track) -> bool {
        song_stem(&t.path).is_some_and(|s| self.downloaded_songs.contains(&s))
    }

    /// Where a song can be downloaded from: a server song from its server,
    /// an online song only if its artist allows downloads.
    fn download_source(&self, t: &Track) -> Option<String> {
        if is_episode(t) {
            return None;
        }
        let mut t = t.clone();
        self.resolve_server_songs(std::slice::from_mut(&mut t));
        downloads::source(&t)
    }

    fn can_download(&self, t: &Track) -> bool {
        !is_episode(t) && (t.download_url.is_some() || self.download_source(t).is_some())
    }

    /// 0 nothing, 1 downloading, 2 downloaded (the mark in song lists).
    fn offline_state(&self, t: &Track) -> i32 {
        if self.song_downloads.contains_key(&t.path) {
            1
        } else if self.is_downloaded(t) {
            2
        } else {
            0
        }
    }

    /// The song menu's download line, for the songs it refers to.
    fn menu_download(&mut self) {
        let (context, index) = self.menu_target;
        if context == 4 {
            return;
        }
        let tracks = self.list_tracks(context, index);
        if tracks.iter().any(|t| self.song_downloads.contains_key(&t.path)) {
            // Stop: every batch these songs are in.
            for t in &tracks {
                if let Some(cancel) = self.song_downloads.get(&t.path) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            self.show_toast("Stopping the download");
            return;
        }
        let wanted: Vec<(Track, String)> = tracks
            .iter()
            .filter(|t| !self.is_downloaded(t))
            .filter_map(|t| self.download_source(t).map(|url| (t.clone(), url)))
            .collect();
        if wanted.is_empty() {
            let mut deleted = 0;
            for t in &tracks {
                if downloads::delete(&self.paths.songs, &t.path) {
                    deleted += 1;
                }
                if let Some(stem) = song_stem(&t.path) {
                    self.downloaded_songs.remove(&stem);
                }
            }
            let keys: Vec<&Path> = tracks.iter().map(|t| t.path.as_path()).collect();
            if let Err(e) = downloads::forget(&self.paths.songs, &keys) {
                log(format!("downloads: index: {e:#}"));
            }
            self.show_toast(&match deleted {
                0 => "Nothing to delete".to_string(),
                1 => "Download deleted".to_string(),
                n => format!("Deleted {n} downloads"),
            });
            self.refresh_song_rows();
            self.show_song_downloads_size();
            self.refresh_downloads_page();
            return;
        }
        self.download_songs(wanted);
    }

    /// Downloads songs one after the other in the background.
    fn download_songs(&mut self, songs: Vec<(Track, String)>) {
        let cancel = Arc::new(AtomicBool::new(false));
        for (t, _) in &songs {
            self.song_downloads.insert(t.path.clone(), cancel.clone());
        }
        self.song_batch = (songs.len(), 0, 0);
        self.show_toast(&if songs.len() == 1 {
            format!("Downloading \"{}\"", songs[0].0.title)
        } else {
            format!("Downloading {} songs", songs.len())
        });
        self.refresh_song_rows();
        let (tx, dir, music) = (self.bg_tx.clone(), self.paths.songs.clone(), self.paths.music_downloads.clone());
        thread::spawn(move || {
            for (mut t, url) in songs {
                let result = if cancel.load(Ordering::Relaxed) {
                    Err("cancelled".to_string())
                } else {
                    log(format!("downloads: {} ({})", t.title, t.path.display()));
                    downloads::download(&url, &dir, &music, &t, t.stream_ext.as_deref(), &cancel, |_| {})
                        .map_err(|e| format!("{e:#}"))
                };
                // Its cover too, so it shows offline.
                if result.is_ok() {
                    if let Some(cover) = downloads::save_cover(&dir, &t) {
                        t.cover = Some(cover);
                    }
                }
                let _ = tx.send(Bg::SongDownloaded { track: t, result });
            }
        });
    }

    fn on_song_downloaded(&mut self, track: Track, result: Result<(PathBuf, u64), String>) {
        let key = track.path.clone();
        let Some(cancel) = self.song_downloads.remove(&key) else { return };
        self.song_batch.1 += 1;
        match result {
            Ok((file, bytes)) => {
                log(format!("downloads: saved {} as {} ({bytes} bytes)", key.display(), file.display()));
                if let Some(stem) = song_stem(&key) {
                    self.downloaded_songs.insert(stem);
                }
                if let Err(e) = downloads::remember(&self.paths.songs, &track, &file) {
                    log(format!("downloads: index: {e:#}"));
                }
            }
            Err(_) if cancel.load(Ordering::Relaxed) => {}
            Err(e) => {
                log(format!("downloads: {} failed: {e}", key.display()));
                self.song_batch.2 += 1;
                if self.song_batch.0 == 1 {
                    self.show_toast(&format!("Download failed: {e}"));
                }
            }
        }
        let (total, done, failed) = self.song_batch;
        if done >= total && total > 1 {
            if cancel.load(Ordering::Relaxed) {
                self.show_toast("Download stopped");
            } else if failed > 0 {
                self.show_toast(&format!("Downloaded {} of {total} songs; {failed} failed", total - failed));
            } else {
                self.show_toast(&format!("Downloaded {total} songs"));
            }
        } else if total == 1 && failed == 0 && !cancel.load(Ordering::Relaxed) {
            self.show_toast("Downloaded: it plays without the internet now");
        }
        self.refresh_song_rows();
        self.show_song_downloads_size();
        self.refresh_downloads_page();
    }

    /// Redraws the download marks of the open album, playlist and Songs page.
    fn refresh_song_rows(&self) {
        let Some(ui) = self.ui() else { return };
        let update = |rows: ModelRc<TrackItem>, tracks: &[Track]| {
            for (i, t) in tracks.iter().enumerate().take(rows.row_count()) {
                let state = self.offline_state(t);
                if let Some(mut row) = rows.row_data(i) {
                    if row.offline != state {
                        row.offline = state;
                        rows.set_row_data(i, row);
                    }
                }
            }
        };
        update(ui.get_album_tracks(), &self.album_tracks);
        update(ui.get_playlist_tracks(), &self.playlist_tracks);
        update(ui.get_songs(), &self.songs);
    }

    /// Settings: how many songs are downloaded and how much space they take.
    fn show_song_downloads_size(&self) {
        let (count, bytes) = downloads::size(&self.paths.songs);
        let text = if count == 0 {
            "No songs are downloaded.".to_string()
        } else {
            format!("{} downloaded, {}.", plural(count, "song", "songs"), format_bytes(bytes))
        };
        if let Some(ui) = self.ui() {
            ui.set_song_downloads(text.into());
        }
    }

    /// Settings: deletes every downloaded song (stops running downloads first).
    pub fn delete_song_downloads(&mut self) {
        for cancel in self.song_downloads.values() {
            cancel.store(true, Ordering::Relaxed);
        }
        let deleted = downloads::delete_all(&self.paths.songs);
        self.downloaded_songs.clear();
        self.show_toast(&match deleted {
            0 => "There were no downloads to delete".to_string(),
            n => format!("Deleted {}", plural(n, "downloaded song", "downloaded songs")),
        });
        self.show_song_downloads_size();
        self.refresh_song_rows();
        self.refresh_downloads_page();
    }

    /// The Downloads page: every downloaded song, newest first. Songs
    /// downloaded before the list was kept are found in the library.
    fn show_downloads(&mut self) {
        let mut tracks = downloads::load_index(&self.paths.songs);
        let listed: HashSet<PathBuf> = tracks.iter().map(|t| t.path.clone()).collect();
        tracks.extend(self.songs.iter().filter(|t| self.is_downloaded(t) && !listed.contains(&t.path)).cloned());
        // Newest first, but an album's songs stay together, in album order.
        let mut groups: Vec<((String, String), Vec<Track>)> = Vec::new();
        for t in tracks {
            let who = if t.album_artist.is_empty() { &t.artist } else { &t.album_artist };
            let key = (who.clone(), t.album.clone());
            match groups.iter_mut().find(|(k, _)| !key.1.is_empty() && *k == key) {
                Some((_, list)) => list.push(t),
                None => groups.push((key, vec![t])),
            }
        }
        let tracks: Vec<Track> = groups
            .into_iter()
            .flat_map(|(_, mut list)| {
                list.sort_by_key(|t| (t.disc_no, t.track_no));
                list
            })
            .collect();
        self.download_tracks = tracks;
        // The Albums view: one card per album, songs in album order.
        let mut albums: Vec<(Album, Vec<Track>)> = Vec::new();
        for t in &self.download_tracks {
            let who = if t.album_artist.is_empty() { &t.artist } else { &t.album_artist };
            let title = if t.album.is_empty() { "Other songs" } else { t.album.as_str() };
            match albums.iter_mut().find(|(a, _)| a.title == title && a.artist == *who) {
                Some((a, list)) => {
                    list.push(t.clone());
                    if a.cover.is_none() {
                        a.cover = t.cover.clone();
                    }
                }
                None => albums.push((
                    Album { title: title.to_string(), artist: who.clone(), year: t.year, cover: t.cover.clone(), ..Default::default() },
                    vec![t.clone()],
                )),
            }
        }
        for (a, list) in &mut albums {
            a.track_count = list.len() as u32;
            a.duration_ms = list.iter().map(|t| t.duration_ms).sum();
        }
        // The Artists view: by name, each with all their downloaded songs.
        let mut artists: Vec<(String, Vec<Track>)> = Vec::new();
        for t in &self.download_tracks {
            let who = if t.album_artist.is_empty() { &t.artist } else { &t.album_artist };
            match artists.iter_mut().find(|(n, _)| n == who) {
                Some((_, list)) => list.push(t.clone()),
                None => artists.push((who.clone(), vec![t.clone()])),
            }
        }
        artists.sort_by_key(|(n, _)| n.to_lowercase());
        self.download_albums = albums;
        self.download_artists = artists;
        let (count, bytes) = downloads::size(&self.paths.songs);
        self.download_info = if count == 0 {
            String::new()
        } else {
            let total: u64 = self.download_tracks.iter().map(|t| t.duration_ms).sum();
            format!("{} • {} • {}", plural(count, "song", "songs"), long_duration(total), format_bytes(bytes))
        };
        // Covers come in through the picture loader (`on_thumbs`).
        self.sync_thumbs();
        self.render_downloads();
    }

    /// Fills the Downloads page's three views (again when covers arrive).
    fn render_downloads(&mut self) {
        let albums: Vec<Album> = self.download_albums.iter().map(|(a, _)| a.clone()).collect();
        let album_items: Vec<AlbumItem> = albums.iter().map(|a| self.album_item(a)).collect();
        let artist_info: Vec<(String, Option<PathBuf>, usize, usize)> = self
            .download_artists
            .iter()
            .map(|(name, list)| {
                let albums: HashSet<&str> = list.iter().map(|t| t.album.as_str()).collect();
                (name.clone(), list.iter().find_map(|t| t.cover.clone()), albums.len(), list.len())
            })
            .collect();
        let artist_items: Vec<ArtistItem> = artist_info
            .into_iter()
            .map(|(name, cover, albums, songs)| {
                let (image, has_image) = self.thumb(&cover);
                ArtistItem {
                    info: format!("{} • {}", plural(albums, "album", "albums"), plural(songs, "song", "songs")).into(),
                    initial: initial(&name),
                    name: name.into(),
                    image,
                    has_image,
                    pending: false,
                }
            })
            .collect();
        let items: Vec<TrackItem> = self
            .download_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let (art, has_art) = match t.cover.as_ref().and_then(|p| self.thumbs.get(p)) {
                    Some(Some(img)) => (img.clone(), true),
                    _ => (Image::default(), false),
                };
                TrackItem { art, has_art, ..self.track_item(t, (i + 1).to_string()) }
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_download_info(self.download_info.as_str().into());
            ui.set_download_tracks(model(items));
            ui.set_download_albums(model(album_items));
            ui.set_download_artists(model(artist_items));
        }
    }

    /// Downloads → an album (or an artist's songs) on the album page; its
    /// Back returns to Downloads.
    fn open_downloaded(&mut self, album: Album, tracks: Vec<Track>) {
        self.set_album_from_server(true);
        self.album_from_downloads = true;
        if let Some(ui) = self.ui() {
            ui.set_album_from_downloads(true);
        }
        self.show_album_tracks(album, tracks);
        if let Some(ui) = self.ui() {
            ui.set_page(5);
        }
    }

    pub fn open_download_album(&mut self, index: usize) {
        let Some((album, tracks)) = self.download_albums.get(index).cloned() else { return };
        self.open_downloaded(album, tracks);
    }

    pub fn open_download_artist(&mut self, index: usize) {
        let Some((name, tracks)) = self.download_artists.get(index).cloned() else { return };
        let album = Album {
            title: name,
            artist: "Downloaded songs".to_string(),
            cover: tracks.iter().find_map(|t| t.cover.clone()),
            track_count: tracks.len() as u32,
            duration_ms: tracks.iter().map(|t| t.duration_ms).sum(),
            ..Default::default()
        };
        self.open_downloaded(album, tracks);
    }

    /// Once per run: finds the covers of downloaded songs that have none
    /// (downloaded before covers were kept): from the library, or asked
    /// again from Jamendo / Audius.
    fn backfill_download_covers(&mut self) {
        if self.covers_backfilled {
            return;
        }
        self.covers_backfilled = true;
        let missing: Vec<(Track, Option<ServerConfig>)> = downloads::load_index(&self.paths.songs)
            .into_iter()
            .filter(|t| !t.cover.as_ref().is_some_and(|p| p.is_file()))
            .map(|mut t| {
                if let Some(cover) = self.songs.iter().find(|s| s.path == t.path).and_then(|s| s.cover.clone()) {
                    t.cover = Some(cover);
                }
                let key = t.path.to_string_lossy().into_owned();
                let cfg = self
                    .settings
                    .catalogs
                    .iter()
                    .find(|c| {
                        (key.starts_with("jamendo://") && matches!(c.kind, ServerKind::Jamendo))
                            || (key.starts_with("audius://") && matches!(c.kind, ServerKind::Audius))
                    })
                    .cloned();
                (t, cfg)
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        let (tx, dir) = (self.bg_tx.clone(), self.paths.songs.clone());
        thread::spawn(move || {
            let mut found = 0;
            for (mut t, cfg) in missing {
                if t.cover.is_none() && t.art_url.is_none() {
                    if let Some(cfg) = &cfg {
                        t.art_url = unitn_core::catalogs::cover_url(cfg, &t.path).ok().flatten();
                    }
                }
                if let Some(cover) = downloads::save_cover(&dir, &t) {
                    if downloads::set_cover(&dir, &t.path, &cover).is_ok() {
                        found += 1;
                    }
                }
            }
            log(format!("downloads: found {found} missing covers"));
            if found > 0 {
                let _ = tx.send(Bg::DownloadCovers);
            }
        });
    }

    fn refresh_downloads_page(&mut self) {
        if self.page == PAGE_DOWNLOADS {
            self.show_downloads();
        }
    }

    pub fn play_downloads(&mut self, shuffle: bool) {
        self.play_tracks(self.download_tracks.clone(), 0, shuffle);
    }

    pub fn play_download_track(&mut self, index: usize) {
        self.play_tracks(self.download_tracks.clone(), index, false);
    }

    /// Songs the open menu refers to.
    fn menu_tracks(&self) -> Vec<Track> {
        let (context, index) = self.menu_target;
        self.list_tracks(context, index)
    }

    /// Song `index` of a song list (0 album, 1 songs, 2 playlist), or the
    /// whole open album (3).
    fn list_tracks(&self, context: i32, index: i32) -> Vec<Track> {
        let pick = |list: &Vec<Track>| list.get(index.max(0) as usize).cloned().into_iter().collect::<Vec<_>>();
        match context {
            0 => pick(&self.album_tracks),
            1 => pick(&self.songs),
            2 => pick(&self.playlist_tracks),
            3 => self.album_tracks.clone(),
            4 => self.song_selection.clone(),
            5 => pick(&self.download_tracks),
            6 => self.menu_episode.clone().into_iter().collect(),
            7 => self.artists.get(index.max(0) as usize).map(|a| self.songs_of_artist(&a.name)).unwrap_or_default(),
            8 => self.grid_album_tracks(index.max(0) as usize),
            _ => Vec::new(),
        }
    }

    /// The songs of album `index` of the Albums grid (long press), without
    /// opening it.
    fn grid_album_tracks(&self, index: usize) -> Vec<Track> {
        let Some(album) = self.albums.get(index) else { return Vec::new() };
        match self.album_origins.get(index) {
            Some(Some(_)) => self.saved_server_album_songs(album),
            _ => self.library.album_tracks(&album.artist, &album.title).unwrap_or_default(),
        }
    }

    /// The songs of a server album that the library has saved.
    fn saved_server_album_songs(&self, album: &Album) -> Vec<Track> {
        let (title, artist) = (album.title.to_lowercase(), album.artist.to_lowercase());
        let mut t: Vec<Track> = self
            .songs
            .iter()
            .filter(|t| t.is_remote() && t.album.to_lowercase() == title && t.grouping_artist().to_lowercase() == artist)
            .cloned()
            .collect();
        t.sort_by_key(|t| (t.disc_no, t.track_no));
        t
    }

    /// All songs of an artist (long press on Artists): their albums in the
    /// library, then their songs from music servers.
    fn songs_of_artist(&self, name: &str) -> Vec<Track> {
        let mut out = Vec::new();
        for album in self.library.albums(Some(name)).unwrap_or_default() {
            out.extend(self.library.album_tracks(&album.artist, &album.title).unwrap_or_default());
        }
        let seen: HashSet<PathBuf> = out.iter().map(|t| t.path.clone()).collect();
        let lower = name.to_lowercase();
        let mut remote: Vec<Track> = self
            .songs
            .iter()
            .filter(|t| t.is_remote() && !seen.contains(&t.path) && t.grouping_artist().to_lowercase() == lower)
            .cloned()
            .collect();
        remote.sort_by(|a, b| a.album.cmp(&b.album).then((a.disc_no, a.track_no).cmp(&(b.disc_no, b.track_no))));
        out.append(&mut remote);
        out
    }

    /// 0 play next, 1 add to queue, 2 add to playlist `playlist`,
    /// 3 new playlist, 4 remove from the open playlist.
    pub fn track_menu_action(&mut self, action: i32, playlist: i32) {
        if action == 5 {
            return self.open_fix_dialog();
        }
        if action == 8 {
            return self.menu_download();
        }
        if action == 9 {
            // "Select" (Songs on a phone): start picking songs.
            let index = self.menu_target.1;
            if index >= 0 {
                self.toggle_song_selected(index as usize);
            }
            return;
        }
        // The menu lists only the playlists of the right kind.
        let playlist = if action == 2 {
            match self.menu_playlists.get(playlist.max(0) as usize) {
                Some(&i) => i as i32,
                None => return,
            }
        } else {
            playlist
        };
        let tracks = self.menu_tracks();
        if action == 6 || action == 7 {
            let index = self.menu_target.1.max(0) as usize;
            let to = if action == 6 { 0 } else { self.playlist_tracks.len().saturating_sub(1) };
            return self.move_playlist_track(index, to);
        }
        if action == 4 {
            let (Some(id), index) = (self.current_playlist_id(), self.menu_target.1) else { return };
            if let Err(e) = self.library.remove_from_playlist(id, index.max(0) as usize) {
                self.show_toast(&format!("Could not remove: {e}"));
            }
            self.open_playlist_id(id);
            return;
        }
        self.add_tracks(tracks, action, playlist);
    }

    /// 0 play next, 1 add to the queue, 2 add to playlist `playlist`,
    /// 3 make a new playlist of them.
    fn add_tracks(&mut self, tracks: Vec<Track>, action: i32, playlist: i32) {
        if tracks.is_empty() {
            return;
        }
        // Podcast playlists take episodes only, music playlists songs only.
        let target_podcast = match action {
            2 => match self.playlists.get(playlist.max(0) as usize) {
                Some(pl) => Some(pl.podcast),
                None => return,
            },
            3 => Some(tracks.iter().all(is_episode)),
            _ => None,
        };
        let tracks: Vec<Track> = match target_podcast {
            Some(podcast) => {
                let kept: Vec<Track> = tracks.into_iter().filter(|t| is_episode(t) == podcast).collect();
                if kept.is_empty() {
                    self.show_toast(if podcast {
                        "Podcast playlists take podcast episodes only"
                    } else {
                        "Podcast episodes go in podcast playlists"
                    });
                    return;
                }
                kept
            }
            None => tracks,
        };
        if matches!(action, 2 | 3) {
            self.remember_server_songs(&tracks);
        }
        let what = if tracks.len() == 1 {
            format!("\"{}\"", tracks[0].title)
        } else if tracks.iter().all(is_episode) {
            plural(tracks.len(), "episode", "episodes")
        } else {
            plural(tracks.len(), "song", "songs")
        };
        let paths: Vec<PathBuf> = tracks.iter().map(|t| t.path.clone()).collect();
        let from_selection = self.menu_target.0 == 4;
        match action {
            0 | 1 => {
                if let Some(message) = self.enqueue(tracks, action == 0) {
                    self.show_toast(&message);
                }
            }
            2 => {
                let Some(pl) = self.playlists.get(playlist.max(0) as usize).cloned() else { return };
                match self.library.add_to_playlist(pl.id, &paths) {
                    Ok(()) => {
                        if from_selection {
                            self.clear_song_selection();
                        }
                        self.show_toast(&format!("Added {what} to \"{}\"", pl.name));
                        let open = self.current_playlist_id() == Some(pl.id);
                        self.refresh_playlists();
                        if open {
                            self.open_playlist_id(pl.id);
                        }
                    }
                    Err(e) => self.show_toast(&format!("Could not add: {e}")),
                }
            }
            3 if target_podcast == Some(true) => {
                if let Some(id) = self.create_playlist_of("Listen Later", &paths, true) {
                    let name = self.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                    self.show_toast(&format!("Saved {what} to \"{name}\""));
                }
            }
            3 => {
                if let Some(id) = self.create_playlist_with("New Playlist", &paths) {
                    if from_selection {
                        self.clear_song_selection();
                    }
                    let name = self.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                    self.show_toast(&format!("Created \"{name}\" with {what}"));
                }
            }
            _ => {}
        }
    }

    /// Puts songs into the queue: after the song playing now (`next`) or at
    /// the end. Starts playing when nothing was queued. Returns what to tell
    /// the user, or None when playback started (that is visible anyway).
    fn enqueue(&mut self, tracks: Vec<Track>, next: bool) -> Option<String> {
        if tracks.is_empty() {
            return None;
        }
        let what = if tracks.len() == 1 { format!("\"{}\"", tracks[0].title) } else { plural(tracks.len(), "song", "songs") };
        let count = tracks.len();
        let was_empty = self.queue.is_empty();
        let at = if next { self.current.map(|c| c + 1).unwrap_or(0) } else { self.queue.len() };
        for (k, t) in tracks.into_iter().enumerate() {
            self.queue.insert(at + k, Item::Track(t));
        }
        if let Some(c) = self.current {
            if at <= c {
                self.current = Some(c + count);
            }
        }
        self.history.clear();
        self.rebuild_queue_model();
        self.update_next();
        log(format!("queue: {count} added {}", if next { "next" } else { "at the end" }));
        if was_empty || self.state == PlayState::Stopped && self.current.is_none() {
            self.play_index(at);
            None
        } else if next {
            Some(format!("{what} will play next"))
        } else {
            Some(format!("Added {what} to the end of the queue"))
        }
    }

    // ------------------------------------------------------------------
    // Songs page: picking songs and swiping them into the queue
    // ------------------------------------------------------------------

    fn show_song_selection(&mut self) {
        let count = self.song_selection.len() as i32;
        if let Some(ui) = self.ui() {
            ui.set_song_selection_count(count);
        }
    }

    /// Long press (or a tap while songs are picked): picks the song or
    /// lets it go again.
    pub fn toggle_song_selected(&mut self, index: usize) {
        let Some(track) = self.songs.get(index).cloned() else { return };
        let selected = if let Some(k) = self.song_selection.iter().position(|s| s.path == track.path) {
            self.song_selection.remove(k);
            false
        } else {
            self.song_selection.push(track);
            true
        };
        log(format!("songs: {} picked", self.song_selection.len()));
        if let Some(ui) = self.ui() {
            let m = ui.get_songs();
            if let Some(mut item) = m.row_data(index) {
                item.selected = selected;
                m.set_row_data(index, item);
            }
        }
        self.show_song_selection();
    }

    pub fn clear_song_selection(&mut self) {
        if self.song_selection.is_empty() {
            return;
        }
        self.song_selection.clear();
        if let Some(ui) = self.ui() {
            let m = ui.get_songs();
            for i in 0..m.row_count() {
                if let Some(mut item) = m.row_data(i) {
                    if item.selected {
                        item.selected = false;
                        m.set_row_data(i, item);
                    }
                }
            }
        }
        self.show_song_selection();
    }

    /// A song row was swiped: right puts it after the song playing now,
    /// left at the end of the queue. A picked song takes all picked songs
    /// with it (and the picking ends). Returns the text for the bubble.
    pub fn song_swiped(&mut self, index: usize, next: bool) -> String {
        let Some(track) = self.songs.get(index).cloned() else { return String::new() };
        let tracks = if self.is_song_selected(&track) {
            let picked = self.song_selection.clone();
            self.clear_song_selection();
            picked
        } else {
            vec![track]
        };
        let first = tracks[0].title.clone();
        let count = tracks.len();
        log(format!("songs: swiped {} with {count} song(s)", if next { "right" } else { "left" }));
        match self.enqueue(tracks, next) {
            Some(message) => message,
            None if count == 1 => format!("Playing \"{first}\""),
            None => format!("Playing {}", plural(count, "song", "songs")),
        }
    }

    // ------------------------------------------------------------------
    // Drag and drop (desktop): songs, albums, artists and podcasts dragged
    // onto a sidebar playlist or the queue. A drag carries
    // "unitn:<what>", where <what> is set in the UI (see Dnd in widgets.slint).
    // ------------------------------------------------------------------

    /// The songs (or podcast episodes) a drag carries.
    fn dragged_tracks(&mut self, what: &str) -> Vec<Track> {
        let parts: Vec<&str> = what.split(':').collect();
        let num = |i: usize| parts.get(i).and_then(|p| p.parse::<i32>().ok()).unwrap_or(-1);
        match parts.first().copied().unwrap_or("") {
            "song" => self.list_tracks(num(1), num(2)),
            "album" => {
                let Some(album) = self.albums.get(num(1).max(0) as usize) else { return Vec::new() };
                self.library.album_tracks(&album.artist, &album.title).unwrap_or_default()
            }
            "artist" => {
                let Some(artist) = self.artists.get(num(1).max(0) as usize) else { return Vec::new() };
                let albums = self.library.albums(Some(&artist.name)).unwrap_or_default();
                albums.iter().flat_map(|a| self.library.album_tracks(&a.artist, &a.title).unwrap_or_default()).collect()
            }
            "show" => {
                // A whole show: its unplayed episodes, newest first (as listed).
                let Some(feed) = self.podcasts.get(num(1).max(0) as usize).map(|p| p.show.feed_url.clone()) else {
                    return Vec::new();
                };
                let episodes = self.library.episodes(&feed).unwrap_or_default();
                episodes.iter().filter(|e| !e.played).take(50).filter_map(|e| self.episode_track(&feed, e)).collect()
            }
            "episode" => {
                let Some(feed) = self.podcast_feed.clone() else { return Vec::new() };
                let Some(state) = self.podcast_episodes.get(num(1).max(0) as usize).cloned() else { return Vec::new() };
                self.episode_track(&feed, &state).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    /// Something was dropped on the queue (-1), the "new playlist" button
    /// (-2) or sidebar playlist `target`.
    pub fn drop_items(&mut self, payload: &str, target: i32) {
        let Some(what) = payload.strip_prefix(DRAG_PREFIX) else { return };
        let tracks = self.dragged_tracks(what);
        log(format!("ui: dragged {what} ({} songs) to {target}", tracks.len()));
        if tracks.is_empty() {
            self.show_toast("Nothing to add");
            return;
        }
        match target {
            -1 => self.add_tracks(tracks, 1, -1),
            -2 => self.add_tracks(tracks, 3, -1),
            i => self.add_tracks(tracks, 2, i),
        }
    }

    // ------------------------------------------------------------------
    // Radio
    // ------------------------------------------------------------------

    fn station_items(&mut self) -> Vec<StationItem> {
        let stations = self.stations.clone();
        stations.iter().map(|s| self.station_item(s)).collect()
    }

    fn station_item(&mut self, s: &Station) -> StationItem {
        let logo = self.station_logo(s);
        let (logo, has_logo) = self.cover(&logo);
        StationItem {
            key: station_key(s).into(),
            name: s.name.as_str().into(),
            info: s.info().into(),
            initial: initial(&s.name),
            favorite: self.favorites.contains(&s.uuid),
            logo,
            has_logo,
        }
    }

    /// Where a station's logo is kept once downloaded.
    fn station_logo_file(&self, favicon: &str) -> PathBuf {
        let hash = unitn_core::util::md5_hex(favicon.trim().as_bytes());
        self.paths.covers.join("stations").join(format!("{hash}.png"))
    }

    /// The station's logo, if it has one and it's downloaded; otherwise
    /// asks for it (it shows up when ready, see `on_station_logo`).
    fn station_logo(&mut self, s: &Station) -> Option<PathBuf> {
        let url = s.favicon.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return None;
        }
        let file = self.station_logo_file(url);
        if file.exists() {
            return Some(file);
        }
        if self.logos_requested.insert(url.to_string()) {
            let start = {
                let mut jobs = self.logo_jobs.lock().unwrap();
                jobs.queue.push((url.to_string(), file));
                let start = jobs.running < COVER_WORKERS && jobs.running < jobs.queue.len();
                if start {
                    jobs.running += 1;
                }
                start
            };
            if start {
                self.start_logo_worker();
            }
        }
        None
    }

    /// One of the logo download threads: logos come in all formats and
    /// sizes, so each is stored as a PNG of at most 128 pixels.
    fn start_logo_worker(&self) {
        let (jobs, tx) = (self.logo_jobs.clone(), self.bg_tx.clone());
        thread::spawn(move || loop {
            let next = {
                let mut j = jobs.lock().unwrap();
                match j.queue.pop() {
                    Some(job) => job,
                    None => {
                        j.running -= 1;
                        return;
                    }
                }
            };
            let (url, file) = next;
            match save_station_logo(&url, &file) {
                Ok(()) => {
                    let _ = tx.send(Bg::StationLogo { url });
                }
                Err(e) => log(format!("radio: logo {url}: {e:#}")),
            }
        });
    }

    fn on_station_logo(&mut self, url: String) {
        let rows: Vec<usize> =
            self.stations.iter().enumerate().filter(|(_, s)| s.favicon.trim() == url).map(|(i, _)| i).collect();
        for i in rows {
            let Some(s) = self.stations.get(i).cloned() else { continue };
            let item = self.station_item(&s);
            if let Some(ui) = self.ui() {
                let model = ui.get_stations();
                if i < model.row_count() {
                    model.set_row_data(i, item);
                }
            }
        }
        if matches!(self.current_item(), Some(Item::Station(s)) if s.favicon.trim() == url) {
            self.refresh_now_playing();
        }
    }

    fn set_stations(&mut self, list: Vec<Station>, status: String) {
        self.stations = list;
        let items = self.station_items();
        if let Some(ui) = self.ui() {
            ui.set_stations(model(items));
            ui.set_radio_loading(false);
            ui.set_radio_status(status.into());
        }
    }

    /// The Popular and Favorites chips. Popular clears every filter;
    /// Favorites switches on and off.
    pub fn load_radio_tab(&mut self, tab: i32) {
        match tab {
            RADIO_TAB_FAVORITES => self.radio_favorites = !self.radio_favorites,
            _ => {
                self.radio_favorites = false;
                self.radio_genres = [false; RADIO_GENRES.len()];
                self.radio_country = None;
                self.radio_language = None;
                self.radio_tag = None;
                self.radio_codec = None;
                self.radio_bitrate = 0;
                self.radio_query.clear();
            }
        }
        self.refresh_radio();
    }

    /// The filters of the Radio page as a directory search.
    fn radio_filter(&self) -> unitn_core::radio::Filter {
        let mut tags = self.selected_genres();
        if let Some((tag, _)) = &self.radio_tag {
            // A picked tag narrows the genre chips: with both, look for the tag.
            tags = vec![tag.clone()];
        }
        unitn_core::radio::Filter {
            name: self.radio_query.clone(),
            tags,
            country: self.radio_country.as_ref().map(|(v, _)| v.clone()),
            language: self.radio_language.as_ref().map(|(v, _)| v.clone()),
            codec: self.radio_codec.as_ref().map(|(v, _)| v.clone()),
            bitrate_min: self.radio_bitrate,
        }
    }

    /// Labels of the browse buttons ("Country" or the picked one) and which
    /// of them have something picked.
    fn radio_filter_labels(&self) -> (Vec<SharedString>, Vec<bool>) {
        let picked = [&self.radio_country, &self.radio_language, &self.radio_tag, &self.radio_codec];
        let mut labels = Vec::new();
        let mut active = Vec::new();
        for (i, name) in RADIO_FILTER_NAMES.iter().enumerate() {
            let label = match picked.get(i) {
                Some(Some((_, shown))) => Some(shown.clone()),
                Some(None) => None,
                None if self.radio_bitrate > 0 => Some(format!("{}+ kbps", self.radio_bitrate)),
                None => None,
            };
            active.push(label.is_some());
            labels.push(label.unwrap_or_else(|| name.to_string()).into());
        }
        (labels, active)
    }

    /// Opens a browse list: loads it from the directory the first time.
    pub fn radio_open_picker(&mut self, which: i32) {
        self.radio_picker = which;
        self.radio_picker_query.clear();
        if let Some(ui) = self.ui() {
            ui.set_radio_picker_title(RADIO_FILTER_NAMES.get(which.max(0) as usize).copied().unwrap_or("").into());
            ui.set_radio_picker_query("".into());
        }
        if let Some(kind) = facet_kind(which) {
            let slot = which as usize;
            if self.radio_facets[slot].is_none() {
                if let Some(ui) = self.ui() {
                    ui.set_radio_picker_loading(true);
                    ui.set_radio_picker_items(model(Vec::new()));
                }
                let radio = self.radio.clone();
                let tx = self.bg_tx.clone();
                thread::spawn(move || {
                    let result = radio.facets(kind).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Bg::RadioFacets { kind, result });
                });
                return;
            }
        }
        self.fill_radio_picker();
    }

    /// Narrows the open browse list to what's typed in its search box.
    pub fn radio_picker_search(&mut self, text: &str) {
        self.radio_picker_query = text.trim().to_lowercase();
        self.fill_radio_picker();
    }

    /// Shows the rows of the open browse list: "Any" first, then the
    /// countries (or languages…) with the most stations.
    fn fill_radio_picker(&mut self) {
        let which = self.radio_picker;
        let mut rows: Vec<Option<(String, String)>> = vec![None];
        let mut items: Vec<SharedString> = vec!["Any".into()];
        if which == RADIO_PICK_BITRATE {
            for kbps in RADIO_BITRATES.iter().skip(1) {
                rows.push(Some((kbps.to_string(), format!("{kbps}+ kbps"))));
                items.push(format!("{kbps} kbps or better").into());
            }
        } else if let Some(Some(facets)) = self.radio_facets.get(which.max(0) as usize) {
            let query = &self.radio_picker_query;
            for f in facets.iter().filter(|f| query.is_empty() || f.name.to_lowercase().contains(query.as_str())).take(RADIO_PICKER_ROWS) {
                rows.push(Some((f.value.clone(), f.name.clone())));
                items.push(format!("{}  ·  {}", f.name, f.stations).into());
            }
        }
        self.radio_picker_rows = rows;
        if let Some(ui) = self.ui() {
            ui.set_radio_picker_loading(false);
            ui.set_radio_picker_items(model(items));
        }
    }

    /// A browse list arrived from the directory.
    fn radio_facets_loaded(&mut self, kind: unitn_core::radio::FacetKind, result: Result<Vec<unitn_core::radio::Facet>, String>) {
        let slot = facet_slot(kind);
        match result {
            Ok(list) => self.radio_facets[slot] = Some(list),
            Err(e) => {
                self.show_toast(&format!("Could not load the list: {e}"));
                if let Some(ui) = self.ui() {
                    ui.set_radio_picker_loading(false);
                }
                return;
            }
        }
        if self.radio_picker == slot as i32 {
            self.fill_radio_picker();
        }
    }

    /// A row of the open browse list was picked.
    pub fn radio_picker_pick(&mut self, index: usize) {
        let Some(row) = self.radio_picker_rows.get(index).cloned() else { return };
        match self.radio_picker {
            RADIO_PICK_COUNTRY => self.radio_country = row,
            RADIO_PICK_LANGUAGE => self.radio_language = row,
            RADIO_PICK_TAG => self.radio_tag = row,
            RADIO_PICK_CODEC => self.radio_codec = row,
            RADIO_PICK_BITRATE => self.radio_bitrate = row.and_then(|(v, _)| v.parse().ok()).unwrap_or(0),
            _ => return,
        }
        self.radio_picker = -1;
        self.refresh_radio();
    }

    fn selected_genres(&self) -> Vec<String> {
        RADIO_GENRES.iter().zip(self.radio_genres).filter(|(_, on)| *on).map(|(g, _)| g.to_string()).collect()
    }

    /// Shows the stations for the current filters. Selected genres combine
    /// with OR (jazz or rock), the other filters with AND (German and jazz
    /// or rock, among the favorites, matching the search).
    fn refresh_radio(&mut self) {
        let mut filter = self.radio_filter();
        filter.name.clear();
        let filtered = !filter.is_empty();
        let (labels, active) = self.radio_filter_labels();
        self.radio_tab = if self.radio_favorites {
            RADIO_TAB_FAVORITES
        } else if filtered || !self.radio_query.is_empty() {
            RADIO_TAB_OTHER
        } else {
            RADIO_TAB_POPULAR
        };
        if let Some(ui) = self.ui() {
            ui.set_radio_tab(self.radio_tab);
            ui.set_radio_filter_labels(model(labels));
            ui.set_radio_filter_active(model(active));
            ui.set_radio_filtered(filtered);
            ui.set_radio_genres(model(self.radio_genres.to_vec()));
        }
        if self.radio_favorites {
            self.radio_request += 1; // cancel pending network results
            // Saved favorites know their country by name, not by code, and
            // don't know their language.
            let country = self.radio_country.as_ref().map(|(_, name)| name.clone());
            let favorites: Vec<Station> = self
                .library
                .favorite_stations()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| country.as_ref().map_or(true, |c| s.country.eq_ignore_ascii_case(c)))
                .filter(|s| filter.tags.is_empty() || filter.tags.iter().any(|g| s.has_tag(g)))
                .filter(|s| filter.codec.as_ref().map_or(true, |c| s.codec.eq_ignore_ascii_case(c)))
                .filter(|s| s.bitrate >= filter.bitrate_min)
                .collect();
            let status = if favorites.is_empty() && filtered {
                "No favorites match these filters".to_string()
            } else {
                plural(favorites.len(), "favorite", "favorites")
            };
            self.set_stations(favorites, status);
        } else if self.radio_tab == RADIO_TAB_POPULAR {
            self.fetch_stations(StationQuery::Top);
        } else {
            self.fetch_stations(StationQuery::Filtered(self.radio_filter()));
        }
    }

    fn fetch_stations(&mut self, query: StationQuery) {
        self.radio_request += 1;
        let request = self.radio_request;
        let radio = self.radio.clone();
        let tx = self.bg_tx.clone();
        if let Some(ui) = self.ui() {
            ui.set_radio_loading(true);
            ui.set_radio_status("Loading stations…".into());
        }
        thread::spawn(move || {
            let result = match query {
                StationQuery::Top => radio.top(RADIO_LIMIT),
                StationQuery::Filtered(filter) => {
                    // A whole country or language fits in one longer list.
                    let limit = if filter.tags.is_empty() && filter.name.is_empty() { 300 } else { RADIO_LIMIT };
                    radio.filtered(&filter, limit)
                }
            }
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Bg::Stations { request, result });
        });
    }

    /// Searches the directory by name, within the selected filters.
    pub fn radio_search(&mut self, query: &str) {
        self.radio_query = query.trim().to_string();
        if !self.radio_query.is_empty() {
            self.radio_favorites = false;
        }
        self.refresh_radio();
    }

    /// Switches a genre chip on or off.
    pub fn radio_genre(&mut self, index: usize) {
        if let Some(on) = self.radio_genres.get_mut(index) {
            *on = !*on;
            self.refresh_radio();
        }
    }

    pub fn toggle_favorite(&mut self, index: usize) {
        let Some(station) = self.stations.get(index).cloned() else { return };
        let result = if self.favorites.remove(&station.uuid) {
            self.library.remove_favorite_station(&station.uuid)
        } else {
            self.favorites.insert(station.uuid.clone());
            self.library.add_favorite_station(&station)
        };
        if let Err(e) = result {
            self.show_toast(&format!("Could not update favorites: {e}"));
        }
        if self.radio_favorites {
            self.refresh_radio();
        } else {
            let items = self.station_items();
            if let Some(ui) = self.ui() {
                ui.set_stations(model(items));
            }
        }
    }

    /// Saves a station from a URL the user entered (shown under Favorites).
    pub fn add_custom_stream(&mut self, name: &str, url: &str) {
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            self.show_toast("Please enter a stream address starting with http:// or https://");
            return;
        }
        let name = if name.trim().is_empty() { url.to_string() } else { name.trim().to_string() };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&url, &mut h);
        let station = Station {
            uuid: format!("custom-{:016x}", std::hash::Hasher::finish(&h)),
            name: name.clone(),
            url: url.to_string(),
            tags: "custom".into(),
            ..Default::default()
        };
        match self.library.add_favorite_station(&station) {
            Ok(()) => {
                self.favorites.insert(station.uuid.clone());
                self.show_toast(&format!("Added \"{name}\" to Favorites"));
                self.radio_favorites = true;
                self.refresh_radio();
            }
            Err(e) => self.show_toast(&format!("Could not add the stream: {e}")),
        }
    }

    pub fn play_station(&mut self, index: usize) {
        if index >= self.stations.len() {
            return;
        }
        self.set_queue(self.stations.iter().cloned().map(Item::Station).collect());
        self.play_index(index);
    }

    // ------------------------------------------------------------------
    // Queue & transport
    // ------------------------------------------------------------------

    fn current_item(&self) -> Option<&Item> {
        self.current.and_then(|i| self.queue.get(i))
    }

    fn queue_entry(&self, index: usize, item: &Item) -> QueueEntry {
        let current = self.current == Some(index);
        match item {
            Item::Track(t) => QueueEntry {
                title: t.title.as_str().into(),
                subtitle: format!("{} — {}", t.artist, t.album).into(),
                duration: if t.duration_ms > 0 { format_time(t.duration_secs()).into() } else { SharedString::new() },
                current,
                radio: false,
            },
            Item::Station(s) => QueueEntry {
                title: s.name.as_str().into(),
                subtitle: s.info().into(),
                duration: "LIVE".into(),
                current,
                radio: true,
            },
        }
    }

    fn set_queue(&mut self, items: Vec<Item>) {
        self.queue = items;
        self.current = None;
        self.history.clear();
        self.rebuild_queue_model();
    }

    fn rebuild_queue_model(&self) {
        let entries: Vec<QueueEntry> = self.queue.iter().enumerate().map(|(i, it)| self.queue_entry(i, it)).collect();
        self.queue_model.set_vec(entries);
    }

    /// Updates the `current` flag of two queue rows without rebuilding the model.
    fn mark_current(&mut self, new: Option<usize>) {
        let old = self.current;
        self.current = new;
        for i in [old, new].into_iter().flatten() {
            if i < self.queue_model.row_count() {
                let entry = self.queue_entry(i, &self.queue[i]);
                self.queue_model.set_row_data(i, entry);
            }
        }
    }

    fn play_tracks(&mut self, tracks: Vec<Track>, start: usize, shuffle: bool) {
        if tracks.is_empty() {
            return;
        }
        self.remember_play_origin();
        let n = tracks.len();
        self.set_queue(tracks.into_iter().map(Item::Track).collect());
        let start = if shuffle {
            self.settings.shuffle = true;
            if let Some(ui) = self.ui() {
                ui.set_shuffle(true);
            }
            (self.rand() % n as u64) as usize
        } else {
            start.min(n - 1)
        };
        self.play_index(start);
    }

    /// Notes the page the songs are started from (Now Playing's back button).
    fn remember_play_origin(&mut self) {
        let Some(page) = self.ui().map(|ui| ui.get_page()) else { return };
        self.play_origin = match page {
            // Started from Now Playing or the queue: still the same songs.
            4 | 6 => return,
            5 => self.open_album.clone().map(|album| PlayOrigin::Album {
                album,
                tracks: self.album_tracks.clone(),
                from_server: self.album_from_server,
                in_library: self.album_in_library,
                server_key: self.open_server_key.clone(),
                from_downloads: self.album_from_downloads,
            }),
            8 => self.current_playlist_id().map(PlayOrigin::Playlist),
            p => Some(PlayOrigin::Page(p)),
        };
    }

    /// Now Playing's back button: to the album, playlist or page the music
    /// playing now was started from (radio: the Radio page).
    pub fn now_playing_back(&mut self) {
        let Some(ui) = self.ui() else { return };
        let fallback = match ui.get_before_player() {
            6 => 0,
            p => p,
        };
        if matches!(self.current_item(), Some(Item::Station(_))) {
            ui.set_page(3);
            return;
        }
        match self.play_origin.clone() {
            Some(PlayOrigin::Album { album, tracks, from_server, in_library, server_key, from_downloads }) => {
                // Shown again as it was, without loading it again.
                self.set_album_from_server(from_server);
                if from_server {
                    self.album_in_library = in_library;
                    self.open_server_key = server_key;
                    ui.set_album_in_library(in_library);
                }
                if from_downloads {
                    self.album_from_downloads = true;
                    ui.set_album_from_downloads(true);
                }
                self.show_album_tracks(album, tracks);
                ui.set_page(5);
            }
            Some(PlayOrigin::Playlist(id)) if self.playlists.iter().any(|p| p.id == id) => {
                self.open_playlist_id(id);
                ui.set_page(8);
            }
            Some(PlayOrigin::Page(p)) if p != 6 => ui.set_page(p),
            _ => ui.set_page(fallback),
        }
    }

    pub fn play_album(&mut self, shuffle: bool) {
        self.play_tracks(self.album_tracks.clone(), 0, shuffle);
    }

    pub fn play_album_track(&mut self, index: usize) {
        self.play_tracks(self.album_tracks.clone(), index, false);
    }

    pub fn play_song(&mut self, index: usize) {
        self.play_tracks(self.songs.clone(), index, false);
    }

    /// Plays a file path or a stream URL immediately (used by the test hook).
    pub fn autoplay(&mut self, target: &str) {
        log(format!("ui: autoplay {target}"));
        if target.starts_with("http://") || target.starts_with("https://") {
            let station = Station { uuid: "autoplay".into(), name: "Test stream".into(), url: target.into(), ..Default::default() };
            self.set_queue(vec![Item::Station(station)]);
        } else {
            // "a.wav,b.wav" queues several files (used to test gapless playback).
            let tracks: Vec<Item> = target
                .split(',')
                .map(|p| Item::Track(scanner::read_track(&PathBuf::from(p.trim()), &self.paths.covers)))
                .collect();
            self.set_queue(tracks);
        }
        self.play_index(0);
    }

    fn play_index(&mut self, index: usize) {
        let Some(item) = self.queue.get(index).cloned() else { return };
        self.logged_second = -1;
        self.start_listen(&item);
        self.mark_current(Some(index));
        self.position = 0.0;
        self.stream_title.clear();
        match &item {
            Item::Track(t) => {
                self.duration = Some(t.duration_secs()).filter(|d| *d > 0.0);
                let source = self.track_source(t);
                self.player.load(source);
                if is_episode(t) {
                    let key = t.path.clone();
                    self.clean_played_downloads(Some(key.as_path()));
                }
            }
            Item::Station(s) => {
                self.duration = None;
                self.player.load(Source::Url(s.url.clone()));
                let radio = self.radio.clone();
                let uuid = s.uuid.clone();
                thread::spawn(move || radio.count_click(&uuid));
            }
        }
        self.refresh_now_playing();
        self.refresh_position();
        self.update_next();
        self.save_session();
    }

    /// Files or folders dropped on the window: audio files play right away,
    /// folders are added to the library (and played), M3U files are imported.
    pub fn handle_drop(&mut self, paths: Vec<PathBuf>) {
        log(format!("ui: dropped {} item(s)", paths.len()));
        let mut files: Vec<PathBuf> = Vec::new();
        let mut added_folders = 0;
        for path in paths {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if path.is_dir() {
                files.extend(scanner::audio_files_in(&path));
                if self.library.add_folder(&path).is_ok() {
                    added_folders += 1;
                }
            } else if ext == "m3u" || ext == "m3u8" {
                self.import_playlist(path);
            } else if scanner::is_audio(&path) {
                files.push(path);
            }
        }
        if added_folders > 0 {
            self.refresh_folders();
            self.start_scan();
        }
        if files.is_empty() {
            if added_folders == 0 {
                self.show_toast("No music files in what was dropped");
            }
            return;
        }
        files.truncate(2000);
        let tracks: Vec<Track> = files.iter().map(|f| scanner::read_track(f, &self.paths.covers)).collect();
        let n = tracks.len();
        self.play_tracks(tracks, 0, false);
        self.show_toast(&format!("Playing {}", plural(n, "dropped song", "dropped songs")));
    }

    /// Drag & drop reordering in the queue.
    pub fn move_queue_item(&mut self, from: usize, to: usize) {
        if from >= self.queue.len() || to >= self.queue.len() || from == to {
            return;
        }
        let item = self.queue.remove(from);
        self.queue.insert(to, item);
        if let Some(c) = self.current {
            self.current = Some(if c == from {
                to
            } else if from < c && c <= to {
                c - 1
            } else if to <= c && c < from {
                c + 1
            } else {
                c
            });
        }
        self.history.clear();
        self.rebuild_queue_model();
        self.update_next();
    }

    /// Decides which queue entry follows the current one and lets the engine
    /// prepare it, so the switch happens without a gap.
    fn update_next(&mut self) {
        let next = match self.current {
            // The sleep timer stops after this song: nothing to prepare.
            _ if self.sleep == Sleep::EndOfSong => None,
            Some(cur) if matches!(self.queue.get(cur), Some(Item::Track(_))) => {
                let n = self.queue.len();
                if self.settings.repeat == 2 {
                    Some(cur)
                } else if self.settings.shuffle && n > 1 {
                    let mut r = (self.rand() % n as u64) as usize;
                    if r == cur {
                        r = (r + 1) % n;
                    }
                    Some(r)
                } else if cur + 1 < n {
                    Some(cur + 1)
                } else if self.settings.repeat == 1 {
                    Some(0)
                } else {
                    None
                }
            }
            _ => None,
        };
        let source = next.and_then(|i| match self.queue.get(i) {
            Some(Item::Track(t)) => Some(self.track_source(t)),
            _ => None,
        });
        self.planned_next = if source.is_some() { next } else { None };
        // Optionally keep songs of the same album gapless (live albums, DJ mixes).
        let same_album = self.settings.gapless_albums && match (self.current.and_then(|c| self.queue.get(c)), next.and_then(|i| self.queue.get(i))) {
            (Some(Item::Track(a)), Some(Item::Track(b))) => {
                !a.album.is_empty() && a.album == b.album && a.grouping_artist() == b.grouping_artist()
            }
            _ => false,
        };
        let fade = if same_album { 0.0 } else { self.settings.crossfade.max(0) as f64 };
        if self.settings.crossfade > 0 && source.is_some() {
            log(format!("crossfade into the next song: {fade} s{}", if same_album { " (same album: gapless)" } else { "" }));
        }
        self.player.set_crossfade(fade);
        self.player.set_next(source);
        self.update_peek();
    }

    pub fn play_queue_index(&mut self, index: usize) {
        if let Some(cur) = self.current {
            self.history.push(cur);
        }
        self.play_index(index);
    }

    pub fn remove_queue_index(&mut self, index: usize) {
        if index >= self.queue.len() {
            return;
        }
        self.queue.remove(index);
        self.history.clear();
        match self.current {
            Some(c) if c == index => {
                self.current = None;
                self.rebuild_queue_model();
                if index < self.queue.len() && self.state != PlayState::Stopped {
                    self.play_index(index);
                } else {
                    self.player.stop();
                    self.refresh_now_playing();
                }
                return;
            }
            Some(c) if c > index => self.current = Some(c - 1),
            _ => {}
        }
        self.rebuild_queue_model();
        self.update_next();
    }

    pub fn clear_queue(&mut self) {
        self.player.stop();
        self.set_queue(Vec::new());
        self.duration = None;
        self.position = 0.0;
        self.refresh_now_playing();
        self.refresh_position();
    }

    pub fn toggle_play(&mut self) {
        let is_radio = matches!(self.current_item(), Some(Item::Station(_)));
        match self.state {
            PlayState::Playing | PlayState::Buffering => {
                if is_radio {
                    self.player.stop(); // live streams resume from "now"
                } else {
                    self.player.pause();
                }
            }
            PlayState::Paused => self.player.play(),
            PlayState::Stopped => {
                if let Some(i) = self.current {
                    self.play_index(i);
                } else if !self.queue.is_empty() {
                    self.play_index(0);
                } else if !self.songs.is_empty() {
                    self.play_tracks(self.songs.clone(), 0, self.settings.shuffle);
                }
            }
        }
    }

    pub fn next(&mut self, automatic: bool) {
        let n = self.queue.len();
        if n == 0 {
            return;
        }
        let Some(cur) = self.current else {
            self.play_index(0);
            return;
        };
        if automatic && self.settings.repeat == 2 {
            self.play_index(cur);
            return;
        }
        let next = if self.settings.shuffle && n > 1 {
            // The song already picked (and shown when swiping), else a new pick.
            match self.planned_next.filter(|&p| p != cur && p < n) {
                Some(p) => Some(p),
                None => {
                    let mut r = (self.rand() % n as u64) as usize;
                    if r == cur {
                        r = (r + 1) % n;
                    }
                    Some(r)
                }
            }
        } else if cur + 1 < n {
            Some(cur + 1)
        } else if self.settings.repeat == 1 {
            Some(0)
        } else {
            None
        };
        match next {
            Some(i) => {
                self.history.push(cur);
                self.play_index(i);
            }
            None if automatic => {
                // End of the queue.
                self.state = PlayState::Stopped;
                self.position = 0.0;
                self.refresh_play_state();
                self.refresh_position();
            }
            None => {}
        }
    }

    pub fn previous(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let is_track = matches!(self.current_item(), Some(Item::Track(_)));
        if is_track && self.position > 3.0 {
            self.player.seek(0.0);
            return;
        }
        let Some(cur) = self.current else {
            self.play_index(0);
            return;
        };
        let prev = if self.settings.shuffle {
            self.history.pop()
        } else if cur > 0 {
            Some(cur - 1)
        } else {
            None
        };
        match prev {
            Some(i) => self.play_index(i),
            None if is_track => self.player.seek(0.0),
            None => self.play_index(cur),
        }
    }

    /// A swipe to the right on Now Playing: the song before this one, even
    /// after the first 3 seconds (the previous button restarts the song then).
    pub fn previous_song(&mut self) {
        match self.peek_previous_index() {
            Some(i) => {
                if self.settings.shuffle {
                    self.history.pop();
                }
                self.play_index(i);
            }
            None => self.previous(),
        }
    }

    /// The queue entry a manual "next" goes to (see `next`).
    fn peek_next_index(&self) -> Option<usize> {
        let cur = self.current?;
        let n = self.queue.len();
        if self.settings.shuffle && n > 1 {
            self.planned_next.filter(|&p| p != cur && p < n)
        } else if cur + 1 < n {
            Some(cur + 1)
        } else if self.settings.repeat == 1 && n > 1 {
            Some(0)
        } else {
            None
        }
    }

    /// The queue entry a swipe to the previous song goes to.
    fn peek_previous_index(&self) -> Option<usize> {
        let cur = self.current?;
        if self.settings.shuffle {
            self.history.last().copied().filter(|&i| i < self.queue.len())
        } else {
            cur.checked_sub(1)
        }
    }

    /// Now Playing's preview of the next and previous songs, which slide in
    /// with a sideways swipe.
    fn update_peek(&mut self) {
        let current = self.current_item().cloned();
        let side = |app: &mut Self, index: Option<usize>| -> (bool, String, String, Image, bool, bool) {
            match index.and_then(|i| app.queue.get(i)).cloned() {
                Some(Item::Track(t)) => {
                    let (cover, has_cover) = app.cover(&t.cover);
                    let subtitle = if t.album.is_empty() || t.album == t.artist {
                        t.artist.clone()
                    } else {
                        format!("{} — {}", t.artist, t.album)
                    };
                    let same = match &current {
                        Some(Item::Track(c)) => {
                            !c.album.is_empty() && c.album == t.album && c.grouping_artist() == t.grouping_artist()
                        }
                        _ => false,
                    };
                    (true, t.title.clone(), subtitle, cover, has_cover, same)
                }
                Some(Item::Station(st)) => {
                    let info = st.info();
                    (true, st.name.clone(), if info.is_empty() { "Internet radio".into() } else { info }, Image::default(), false, false)
                }
                None => (false, String::new(), String::new(), Image::default(), false, false),
            }
        };
        let next = side(self, self.peek_next_index());
        let prev = side(self, self.peek_previous_index());
        let Some(ui) = self.ui() else { return };
        ui.set_peek_has_next(next.0);
        ui.set_peek_next_title(next.1.into());
        ui.set_peek_next_subtitle(next.2.into());
        ui.set_peek_next_cover(next.3);
        ui.set_peek_next_has_cover(next.4);
        ui.set_peek_next_same_album(next.5);
        ui.set_peek_has_prev(prev.0);
        ui.set_peek_prev_title(prev.1.into());
        ui.set_peek_prev_subtitle(prev.2.into());
        ui.set_peek_prev_cover(prev.3);
        ui.set_peek_prev_has_cover(prev.4);
        ui.set_peek_prev_same_album(prev.5);
    }

    pub fn seek_fraction(&mut self, fraction: f32) {
        if !matches!(self.current_item(), Some(Item::Track(_))) {
            return;
        }
        if let Some(d) = self.duration {
            let target = fraction.clamp(0.0, 1.0) as f64 * d;
            self.player.seek(target);
            self.position = target;
            self.refresh_position();
        }
    }

    pub fn seek_relative(&mut self, delta: f64) {
        if !matches!(self.current_item(), Some(Item::Track(_))) {
            return;
        }
        let duration = self.duration.unwrap_or(f64::MAX);
        let target = (self.position + delta).clamp(0.0, (duration - 0.5).max(0.0));
        self.player.seek(target);
        self.position = target;
        self.refresh_position();
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.settings.volume = volume.clamp(0.0, 1.0);
        self.player.set_volume(self.settings.volume);
    }

    pub fn toggle_shuffle(&mut self) {
        self.settings.shuffle = !self.settings.shuffle;
        self.history.clear();
        self.update_next();
        if let Some(ui) = self.ui() {
            ui.set_shuffle(self.settings.shuffle);
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.settings.repeat = (self.settings.repeat + 1) % 3;
        self.update_next();
        if let Some(ui) = self.ui() {
            ui.set_repeat_mode(self.settings.repeat);
        }
        let label = ["Repeat off", "Repeat all", "Repeat one"][self.settings.repeat as usize];
        self.show_toast(label);
    }

    pub fn set_theme(&mut self, mode: i32) {
        self.settings.theme = mode;
        self.save_settings();
    }

    // ------------------------------------------------------------------
    // UI refresh helpers
    // ------------------------------------------------------------------

    fn refresh_play_state(&mut self) {
        let playing = matches!(self.state, PlayState::Playing | PlayState::Buffering);
        self.update_awake();
        if let Some(ui) = self.ui() {
            ui.set_playing(playing);
            ui.set_buffering(self.state == PlayState::Buffering);
        }
        self.media.set_state(playing, self.state == PlayState::Paused, self.position);
    }

    fn refresh_position(&mut self) {
        let (fraction, pos, dur, seekable) = match (self.current_item(), self.duration) {
            (Some(Item::Station(_)), _) => (0.0, format_time(self.position), "LIVE".to_string(), false),
            (Some(Item::Track(_)), Some(d)) if d > 0.0 => {
                ((self.position / d).clamp(0.0, 1.0) as f32, format_time(self.position), format_time(d), true)
            }
            (Some(Item::Track(_)), _) => (0.0, format_time(self.position), "--:--".to_string(), false),
            (None, _) => (0.0, "0:00".to_string(), "0:00".to_string(), false),
        };
        if let Some(ui) = self.ui() {
            ui.set_position(fraction);
            ui.set_position_text(pos.into());
            ui.set_duration_text(dur.into());
            ui.set_seekable(seekable);
        }
        // Android: keeps the progress on the lock screen right after a seek.
        #[cfg(target_os = "android")]
        {
            self.media.set_position(self.position);
        }
    }

    fn refresh_now_playing(&mut self) {
        let Some(ui) = self.ui() else { return };
        match self.current_item().cloned() {
            Some(Item::Track(t)) => {
                let (cover, has_cover) = self.cover(&t.cover);
                ui.set_np_title(t.title.as_str().into());
                // Podcast episodes: the show is both "artist" and "album".
                let subtitle = if t.album.is_empty() || t.album == t.artist {
                    t.artist.clone()
                } else {
                    format!("{} — {}", t.artist, t.album)
                };
                ui.set_np_subtitle(subtitle.into());
                ui.set_np_cover(cover);
                ui.set_np_has_cover(has_cover);
                ui.set_is_radio(false);
                ui.set_is_podcast(is_episode(&t));
                ui.set_has_track(true);
                ui.set_current_key(track_key(&t).into());
                // Podcast episodes aren't albums.
                let album = if t.path.to_string_lossy().starts_with("podcast://") {
                    String::new()
                } else {
                    album_key(t.grouping_artist(), &t.album)
                };
                ui.set_playing_album(album.into());
                self.media.set_metadata(&t.title, &t.artist, &t.album, t.cover.as_deref(), self.duration);
                let song = (!t.is_remote()).then(|| t.path.clone());
                self.update_backdrop(t.grouping_artist(), song.as_deref());
            }
            Some(Item::Station(s)) => {
                let (title, subtitle) = if self.stream_title.is_empty() {
                    let info = s.info();
                    (s.name.clone(), if info.is_empty() { "Internet radio".to_string() } else { info })
                } else {
                    (self.stream_title.clone(), s.name.clone())
                };
                let logo = self.station_logo(&s);
                let (cover, has_cover) = self.cover(&logo);
                let Some(ui) = self.ui() else { return };
                ui.set_np_title(title.as_str().into());
                ui.set_np_subtitle(subtitle.into());
                ui.set_np_cover(cover);
                ui.set_np_has_cover(has_cover);
                ui.set_is_radio(true);
                ui.set_is_podcast(false);
                ui.set_has_track(true);
                ui.set_current_key(station_key(&s).into());
                ui.set_playing_album(SharedString::new());
                self.media.set_metadata(&title, &s.name, "", logo.as_deref(), None);
                self.show_backdrop(None);
            }
            None => {
                ui.set_np_title("Not playing".into());
                ui.set_np_subtitle(SharedString::new());
                ui.set_np_cover(Image::default());
                ui.set_np_has_cover(false);
                ui.set_is_radio(false);
                ui.set_is_podcast(false);
                ui.set_has_track(false);
                ui.set_current_key(SharedString::new());
                ui.set_playing_album(SharedString::new());
            }
        }
        self.update_liked();
        self.load_lyrics();
        self.update_peek();
    }

    // ------------------------------------------------------------------
    // Sleep timer
    // ------------------------------------------------------------------

    /// The sleep timer menu: 0 off, -1 at the end of this song, else minutes.
    pub fn sleep_timer(&mut self, choice: i32) {
        let sleep = match choice {
            0 => Sleep::Off,
            -1 => Sleep::EndOfSong,
            m => Sleep::At(std::time::Instant::now() + Duration::from_secs(m.max(1) as u64 * 60)),
        };
        log(format!("sleep timer: {sleep:?}"));
        self.set_sleep(sleep);
        self.show_toast(&match sleep {
            Sleep::Off => "Sleep timer off".to_string(),
            Sleep::EndOfSong => "Playback stops at the end of this song".to_string(),
            Sleep::At(_) => format!("Playback stops in {}", plural(choice as usize, "minute", "minutes")),
        });
    }

    fn set_sleep(&mut self, sleep: Sleep) {
        let was_fading = matches!(self.sleep, Sleep::At(_));
        self.sleep = sleep;
        if was_fading {
            self.player.set_volume(self.settings.volume);
        }
        // "End of this song": don't run into the next one (gapless, crossfade).
        self.update_next();
        self.sleep_label.clear();
        self.tick_sleep_timer();
        if let Some(ui) = self.ui() {
            ui.set_sleep_on(sleep != Sleep::Off);
            ui.set_sleep_end_of_song(sleep == Sleep::EndOfSong);
        }
    }

    /// Fades out over the last seconds, pauses when the time is up, and keeps
    /// the "stops in …" text current.
    fn tick_sleep_timer(&mut self) {
        let label = match self.sleep {
            Sleep::Off => String::new(),
            Sleep::EndOfSong => "Stops after this song".to_string(),
            Sleep::At(at) => {
                let left = at.saturating_duration_since(std::time::Instant::now()).as_secs_f32();
                if left <= 0.0 {
                    log("sleep timer: time is up, pausing");
                    self.set_sleep(Sleep::Off);
                    if matches!(self.state, PlayState::Playing | PlayState::Buffering) {
                        self.toggle_play();
                    }
                    self.show_toast("Sleep timer: paused");
                    return;
                }
                const FADE: f32 = 10.0;
                if left < FADE {
                    self.player.set_volume(self.settings.volume * left / FADE);
                }
                let minutes = (left / 60.0).ceil() as usize;
                if left < 60.0 {
                    "Stops in less than a minute".to_string()
                } else {
                    format!("Stops in {}", plural(minutes, "minute", "minutes"))
                }
            }
        };
        if label != self.sleep_label {
            self.sleep_label = label.clone();
            if let Some(ui) = self.ui() {
                ui.set_sleep_label(label.into());
            }
        }
    }

    // ------------------------------------------------------------------
    // Crossfade and lyrics
    // ------------------------------------------------------------------

    pub fn set_crossfade(&mut self, seconds: i32) {
        self.settings.crossfade = seconds.clamp(0, 12);
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_crossfade(self.settings.crossfade);
        }
        self.update_next();
    }

    pub fn set_gapless_albums(&mut self, on: bool) {
        self.settings.gapless_albums = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_gapless_albums(on);
        }
        self.update_next();
    }

    pub fn set_double_click_play(&mut self, on: bool) {
        self.settings.double_click_play = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_double_click_play(on);
            ui.global::<Theme>().set_double_click_play(on);
            ui.global::<Theme>().set_clicked_row("".into());
        }
    }

    /// Settings → Appearance: the accent colour (the UI already shows it).
    pub fn set_accent(&mut self, index: i32) {
        self.settings.accent = index.clamp(0, 12);
        self.save_settings();
    }

    pub fn set_scroll_titles(&mut self, on: bool) {
        self.settings.scroll_titles = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_scroll_titles(on);
            ui.global::<Theme>().set_scroll_titles(on);
        }
    }

    // ------------------------------------------------------------------
    // Duplicates
    // ------------------------------------------------------------------

    /// The Duplicates page: songs that are in the library more than once
    /// (every source, whatever the search).
    pub fn find_duplicates(&mut self) {
        let query = std::mem::take(&mut self.query);
        let source = std::mem::replace(&mut self.music_source, MusicSource::All);
        let all = self.library_songs();
        self.query = query;
        self.music_source = source;
        let groups = unitn_core::duplicates::find(&all, copy_quality);
        let mut rows = Vec::new();
        let mut copies = Vec::new();
        let mut extra_bytes = 0u64;
        for g in &groups {
            let first = &g.tracks[0];
            // The plainest title ("Song" rather than "Song (Remastered)").
            let title = g.tracks.iter().map(|t| t.title.as_str()).min_by_key(|t| t.len()).unwrap_or("");
            rows.push(DupRow {
                header: true,
                title: title.into(),
                subtitle: format!("{} · {} copies", first.artist, g.tracks.len()).into(),
                ..Default::default()
            });
            for (i, t) in g.tracks.iter().enumerate() {
                let local = !t.is_remote();
                let size = if local { std::fs::metadata(&t.path).map(|m| m.len()).unwrap_or(0) } else { 0 };
                if i != g.best {
                    extra_bytes += size;
                }
                let format = unitn_core::duplicates::format_of(t).to_uppercase();
                let kbps = bitrate_kbps(t, size);
                let mut detail = if format.is_empty() { "Song".to_string() } else { format };
                if let Some(k) = kbps {
                    detail = format!("{detail} · {} kbps", grouped(u64::from(k)));
                }
                let place = if local {
                    t.path.display().to_string()
                } else {
                    self.settings
                        .servers
                        .iter()
                        .find(|c| servers::owns_track(c, &t.path))
                        .map(|c| if c.name.is_empty() { c.kind.label().to_string() } else { c.name.clone() })
                        .unwrap_or_else(|| "Music server".to_string())
                };
                let album = if t.album.is_empty() { String::new() } else { format!("{} · ", t.album) };
                rows.push(DupRow {
                    header: false,
                    title: t.title.as_str().into(),
                    subtitle: format!("{album}{} · {place}", format_duration(t.duration_ms)).into(),
                    detail: detail.into(),
                    best: i == g.best,
                    local,
                    index: copies.len() as i32,
                });
                copies.push(t.clone());
            }
        }
        let extra = copies.len() - groups.len();
        let summary = if groups.is_empty() {
            "No duplicates: every song is in your library once.".to_string()
        } else {
            let mut s = format!(
                "{} {} in your library more than once: {} you could do without",
                grouped(groups.len() as u64),
                if groups.len() == 1 { "song is" } else { "songs are" },
                plural(extra, "extra copy", "extra copies"),
            );
            if extra_bytes >= 1_000_000_000 {
                s.push_str(&format!(" ({:.1} GB of files on this computer)", extra_bytes as f64 / 1e9));
            } else if extra_bytes > 0 {
                s.push_str(&format!(" ({} MB of files on this computer)", (extra_bytes / 1_000_000).max(1)));
            }
            s.push('.');
            s
        };
        self.dup_copies = copies;
        if let Some(ui) = self.ui() {
            ui.set_dup_rows(model(rows));
            ui.set_dup_summary(summary.into());
            ui.set_dup_busy(false);
        }
    }

    pub fn play_duplicate(&mut self, index: usize) {
        if let Some(t) = self.dup_copies.get(index).cloned() {
            self.play_tracks(vec![t], 0, false);
        }
    }

    pub fn show_duplicate(&mut self, index: usize) {
        if let Some(t) = self.dup_copies.get(index).filter(|t| !t.is_remote()) {
            if let Err(e) = crate::system::show_in_folder(&t.path) {
                self.show_toast(&format!("Could not open the folder: {e}"));
            }
        }
    }

    pub fn set_hide_duplicates(&mut self, on: bool) {
        self.settings.hide_duplicates = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_dup_hide(on);
        }
        self.reload_library();
    }

    pub fn set_sidebar_collapsed(&mut self, on: bool) {
        self.settings.sidebar_collapsed = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_sidebar_collapsed(on);
        }
    }

    /// Phone: how Albums (`artists` false) or Artists show their items:
    /// 0 large covers, 1 medium covers, 2 a list.
    pub fn set_library_view(&mut self, artists: bool, mode: i32) {
        let mode = mode.clamp(0, 2);
        if artists {
            self.settings.artist_view = mode;
        } else {
            self.settings.album_view = mode;
        }
        self.save_settings();
        log(format!("view: {} {}", if artists { "artists" } else { "albums" }, ["large", "medium", "list"][mode as usize]));
        if let Some(ui) = self.ui() {
            if artists {
                ui.set_artist_view(mode);
            } else {
                ui.set_album_view(mode);
            }
        }
    }

    pub fn set_np_compact_card(&mut self, on: bool) {
        self.settings.np_compact_card = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_np_compact_card(on);
        }
    }

    /// Lyrics or visualizer in full screen.
    pub fn set_fullscreen_lyrics(&mut self, on: bool) {
        self.settings.fullscreen_lyrics = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_fullscreen_lyrics(on);
        }
        self.load_lyrics();
    }

    pub fn set_keep_awake(&mut self, on: bool) {
        self.settings.keep_awake = on;
        self.save_settings();
        self.update_awake();
        if let Some(ui) = self.ui() {
            ui.set_keep_awake(on);
        }
    }

    /// Awake while playing, when that's on in Settings.
    fn update_awake(&mut self) {
        let playing = matches!(self.state, PlayState::Playing | PlayState::Buffering);
        self.awake.set(self.settings.keep_awake && playing);
    }

    pub fn set_launch_at_startup(&mut self, on: bool) {
        if let Err(e) = crate::system::set_launch_at_login(on) {
            self.show_toast(&format!("Could not change it: {e}"));
        }
        if let Some(ui) = self.ui() {
            ui.set_launch_at_startup(crate::system::launch_at_login());
        }
    }

    pub fn set_resume_session(&mut self, on: bool) {
        self.settings.resume_session = on;
        self.save_settings();
        self.save_session();
        if let Some(ui) = self.ui() {
            ui.set_resume_session(on);
        }
    }

    /// Saves the queue, the current song and the position for the next start
    /// (or removes the saved one when "Continue where I left off" is off).
    // ------------------------------------------------------------------
    // Statistics
    // ------------------------------------------------------------------

    /// A new song starts: the one before is written down if it was heard
    /// long enough. Radio and podcast episodes aren't counted.
    fn start_listen(&mut self, item: &Item) {
        self.finish_listen();
        self.listen = match item {
            Item::Track(t) if !is_episode(t) => Some(Listen { track: t.clone(), heard: 0.0, last: 0.0 }),
            _ => None,
        };
    }

    /// The playback position moved: time played on (not jumps) is heard.
    fn note_listening(&mut self, position: f64) {
        let playing = self.state == PlayState::Playing;
        if let Some(l) = self.listen.as_mut() {
            let step = position - l.last;
            if playing && step > 0.0 && step <= 2.5 {
                l.heard += step;
            }
            l.last = position;
        }
    }

    /// Writes down the current song as played if it was heard for 30
    /// seconds (half of a short song). Also called when the app closes.
    pub fn finish_listen(&mut self) {
        let Some(l) = self.listen.take() else { return };
        if l.heard < unitn_core::library::count_threshold(l.track.duration_secs()) {
            return;
        }
        if let Err(e) = self.library.record_play(&l.track, l.heard, unix_now()) {
            log(&format!("statistics: could not record a play: {e:#}"));
        }
        if self.page == PAGE_STATS {
            self.refresh_stats();
        }
    }

    pub fn set_stats_period(&mut self, period: i32) {
        self.stats_period = period;
        self.refresh_stats();
    }

    /// Fills the Statistics page.
    fn refresh_stats(&mut self) {
        let now = unix_now();
        let since = if self.stats_period == 0 { now - i64::from(STATS_DAYS) * 86_400 } else { 0 };
        let stats = self.library.play_stats(since, STATS_TOP).unwrap_or_default();
        let totals = self.library.library_totals().unwrap_or_default();
        let days = self.library.listening_per_day(STATS_DAYS, now).unwrap_or_default();
        let empty = self.library.play_count().unwrap_or(0) == 0;

        let tile = |value: String, label: &str| StatTile { value: value.into(), label: label.into() };
        let first = |rows: &[unitn_core::library::Ranked]| rows.first().map(|r| r.name.clone()).unwrap_or_else(|| "—".into());
        let tiles = vec![
            tile(grouped(stats.plays), "Plays"),
            tile(long_time(stats.listened_secs), "Listening time"),
            tile(first(&stats.artists), "Top artist"),
            tile(first(&stats.genres), "Top genre"),
        ];
        let library = vec![
            tile(grouped(totals.songs), "Songs"),
            tile(grouped(totals.albums), "Albums"),
            tile(grouped(totals.artists), "Artists"),
            tile(grouped(totals.genres), "Genres"),
            tile(long_time(totals.duration_secs), "To listen to it all"),
        ];
        let rows = |list: &[unitn_core::library::Ranked]| -> Vec<StatRow> {
            let most = list.first().map_or(1, |r| r.plays.max(1)) as f32;
            list.iter()
                .map(|r| StatRow {
                    name: r.name.as_str().into(),
                    detail: r.detail.as_str().into(),
                    count: plural(r.plays as usize, "play", "plays").into(),
                    share: r.plays as f32 / most,
                })
                .collect()
        };
        let busiest = days.iter().map(|(_, s)| *s).max().unwrap_or(0).max(1) as f32;
        let days_total: u64 = days.iter().map(|(_, s)| *s).sum();
        let count = days.len();
        let bars: Vec<DayBar> = days
            .iter()
            .enumerate()
            .map(|(i, (day, secs))| {
                // "2026-11-25": label every fifth day and today.
                let day_no = day.get(8..10).unwrap_or("").trim_start_matches('0').to_string();
                let label = if i + 1 == count || (count - 1 - i) % 5 == 0 { day_no.clone() } else { String::new() };
                let tip = format!("{} · {}", short_date(day), if *secs > 0 { long_time(*secs) } else { "nothing".into() });
                DayBar { label: label.into(), share: *secs as f32 / busiest, tip: tip.into() }
            })
            .collect();

        let Some(ui) = self.ui() else { return };
        ui.set_stats_period(self.stats_period);
        ui.set_stats_tiles(model(tiles));
        ui.set_stats_library(model(library));
        ui.set_stats_days(model(bars));
        ui.set_stats_days_total(format!("{} in total", long_time(days_total)).into());
        ui.set_stats_songs(model(rows(&stats.songs)));
        ui.set_stats_artists(model(rows(&stats.artists)));
        ui.set_stats_albums(model(rows(&stats.albums)));
        ui.set_stats_genres(model(rows(&stats.genres)));
        ui.set_stats_empty(empty);
    }

    pub fn save_session(&self) {
        let path = &self.paths.session;
        if !self.settings.resume_session || self.current.is_none() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let session = Session { queue: self.queue.clone(), current: self.current, position: self.position };
        let Ok(json) = serde_json::to_vec(&session) else { return };
        // Write to a temporary file first, so a crash can't leave half a file.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// Puts the last session's song back on the player, paused; Play
    /// continues where it was.
    pub fn restore_session(&mut self) {
        if !self.settings.resume_session {
            return;
        }
        let Ok(data) = std::fs::read(&self.paths.session) else { return };
        let Ok(session) = serde_json::from_slice::<Session>(&data) else {
            log("session: could not read the saved session");
            return;
        };
        let Some(current) = session.current.filter(|&i| i < session.queue.len()) else { return };
        // A local song that's gone (moved or deleted) can't continue.
        if let Item::Track(t) = &session.queue[current] {
            if !t.is_remote() && !is_episode(t) && !t.path.is_file() {
                log("session: the last song's file is gone; not restoring");
                return;
            }
        }
        log(format!("session: restoring {} song(s), at {:.0} s", session.queue.len(), session.position));
        self.queue = session.queue;
        self.rebuild_queue_model();
        self.mark_current(Some(current));
        self.position = 0.0;
        if let Item::Track(t) = &self.queue[current] {
            self.duration = Some(t.duration_secs()).filter(|d| *d > 0.0);
            if session.position > 3.0 {
                self.position = session.position;
                self.resume_at = Some((t.path.clone(), session.position));
            }
        }
        self.refresh_now_playing();
        self.refresh_position();
        self.update_next();
    }

    pub fn set_startup_sound(&mut self, on: bool) {
        self.settings.startup_sound = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_startup_sound(on);
        }
    }

    pub fn set_lyrics_online(&mut self, on: bool) {
        self.settings.lyrics_online = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_lyrics_online(on);
        }
        // Look again with the new setting.
        self.lyrics_for = None;
        self.load_lyrics();
    }

    pub fn set_lyrics_open(&mut self, open: bool) {
        self.settings.lyrics_open = open;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_lyrics_open(open);
        }
        self.load_lyrics();
    }

    /// The current song, if it's a file on this computer (not a server
    /// song, a podcast episode or a radio station).
    fn current_local_song(&self) -> Option<PathBuf> {
        match self.current_item() {
            Some(Item::Track(t)) if !t.is_remote() && !is_episode(t) && t.path.is_file() => Some(t.path.clone()),
            _ => None,
        }
    }

    /// Saves the shown lyrics with the song: `kind` 0 as a file next to it
    /// (.lrc or .txt), 1 in the song's tags. `auto`: from the "Save lyrics
    /// found online" setting (only a short note when it worked).
    pub fn save_lyrics(&mut self, kind: i32, auto: bool) {
        let (Some(song), Some(found)) = (self.current_local_song(), self.lyrics.clone()) else { return };
        if found.instrumental || found.lines.is_empty() {
            return;
        }
        let result = if kind == 0 {
            lyrics::save_sidecar(&song, &found).map(|f| {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("Lyrics saved as {name}")
            })
        } else {
            lyrics::save_to_tags(&song, &found).map(|_| "Lyrics saved in the song".to_string())
        };
        match result {
            Ok(msg) => {
                log(format!("lyrics: {msg} ({})", song.display()));
                if !auto {
                    self.show_toast(&msg);
                }
            }
            Err(e) => {
                log(format!("lyrics: saving failed for {}: {e:#}", song.display()));
                self.show_toast(&format!("Couldn't save the lyrics: {e}"));
            }
        }
    }

    pub fn set_lyrics_autosave(&mut self, value: i32) {
        self.settings.lyrics_autosave = value.clamp(0, 3) as u8;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_lyrics_autosave(self.settings.lyrics_autosave as i32);
        }
    }

    fn show_lyrics(&mut self, lines: Vec<String>, synced: bool, source: &str, status: &str) {
        self.lyrics_line = None;
        if let Some(ui) = self.ui() {
            ui.set_lyrics_can_save(false);
            ui.set_lyrics_lines(model(lines.into_iter().map(SharedString::from).collect()));
            ui.set_lyrics_synced(synced);
            ui.set_lyrics_source(source.into());
            ui.set_lyrics_status(status.into());
            ui.set_lyrics_current(-1);
        }
        self.update_lyrics_line();
    }

    /// Finds lyrics for the current song when the lyrics panel is open.
    fn load_lyrics(&mut self) {
        if !self.lyrics_wanted() {
            return;
        }
        let track = match self.current_item().cloned() {
            Some(Item::Track(t)) => t,
            Some(Item::Station(_)) => {
                self.lyrics_for = None;
                self.lyrics = None;
                return self.show_lyrics(Vec::new(), false, "", "Lyrics aren't available for radio.");
            }
            None => {
                self.lyrics_for = None;
                self.lyrics = None;
                return self.show_lyrics(Vec::new(), false, "", "Play a song to see its lyrics here.");
            }
        };
        if self.lyrics_for.as_ref() == Some(&track.path) {
            return; // already shown or being looked up
        }
        self.lyrics_for = Some(track.path.clone());
        self.lyrics = None;
        if self.episode_keys.contains_key(&track.path) {
            return self.show_lyrics(Vec::new(), false, "", "Podcasts don't have lyrics.");
        }
        self.show_lyrics(Vec::new(), false, "", "Looking for lyrics…");
        let (tx, db, online) = (self.bg_tx.clone(), self.paths.database.clone(), self.settings.lyrics_online);
        thread::spawn(move || {
            let (lyrics, failed) = find_lyrics(&track, &db, online);
            let _ = tx.send(Bg::Lyrics { track: track.path, lyrics, failed });
        });
    }

    fn on_lyrics(&mut self, track: PathBuf, found: Option<Lyrics>, failed: bool) {
        if self.lyrics_for.as_ref() != Some(&track) {
            return;
        }
        match found {
            Some(l) if l.instrumental => {
                self.show_lyrics(Vec::new(), false, "", "♪  Instrumental  ♪");
            }
            Some(l) => {
                let lines: Vec<String> = l
                    .lines
                    .iter()
                    .map(|x| if x.text.is_empty() && l.synced { "♪".to_string() } else { x.text.clone() })
                    .collect();
                let (synced, source) = (l.synced, l.source.clone());
                self.lyrics = Some(l);
                self.show_lyrics(lines, synced, &source, "");
                // Lyrics from LRCLIB for a song on this computer can be kept with it.
                // (Not on Android: apps can't change the music files there.)
                let savable = source == "LRCLIB" && self.current_local_song().is_some() && !cfg!(target_os = "android");
                if let Some(ui) = self.ui() {
                    ui.set_lyrics_can_save(savable);
                }
                if savable {
                    match self.settings.lyrics_autosave {
                        1 => self.save_lyrics(0, true),
                        2 => self.save_lyrics(1, true),
                        3 => {
                            self.save_lyrics(0, true);
                            self.save_lyrics(1, true);
                        }
                        _ => {}
                    }
                }
            }
            None => {
                let status = if failed {
                    "Couldn't reach LRCLIB to look up lyrics. Check your internet connection."
                } else if self.settings.lyrics_online {
                    "No lyrics found for this song."
                } else {
                    "No lyrics found. Turn on \"Find lyrics online\" in Settings to look them up on LRCLIB."
                };
                self.show_lyrics(Vec::new(), false, "", status);
            }
        }
    }

    /// Highlights the line being sung.
    fn update_lyrics_line(&mut self) {
        let Some(l) = &self.lyrics else { return };
        // A little ahead, so the highlight doesn't lag behind the voice.
        let line = l.current_line(self.position + 0.2);
        if line != self.lyrics_line {
            self.lyrics_line = line;
            if let Some(ui) = self.ui() {
                ui.set_lyrics_current(line.map(|i| i as i32).unwrap_or(-1));
            }
        }
    }

    // ------------------------------------------------------------------
    // Podcasts
    // ------------------------------------------------------------------

    /// A show's cover at list size, decoded once (the small copy is kept on
    /// disk too).
    fn podcast_thumb(&mut self, cover: &Option<PathBuf>) -> (Image, bool) {
        let Some(path) = cover else { return (Image::default(), false) };
        if !self.podcast_thumbs.contains_key(path) {
            let img = decode_thumb(path, &self.paths.thumbs).map(Image::from_rgba8);
            self.podcast_thumbs.insert(path.clone(), img);
        }
        match self.podcast_thumbs.get(path) {
            Some(Some(img)) => (img.clone(), true),
            _ => (Image::default(), false),
        }
    }

    fn podcast_item(&mut self, show: &Show, cover: &Option<PathBuf>, info: String, subscribed: bool, favorite: bool) -> PodcastItem {
        let (image, has_image) = self.podcast_thumb(cover);
        PodcastItem {
            title: show.title.as_str().into(),
            author: show.author.as_str().into(),
            info: info.into(),
            image,
            has_image,
            subscribed,
            favorite,
        }
    }

    fn refresh_podcasts(&mut self) {
        self.podcasts = self.library.podcasts().unwrap_or_default();
        let list = self.podcasts.clone();
        let items: Vec<PodcastItem> = list
            .iter()
            .map(|p| {
                let info = match p.unplayed {
                    0 => String::new(),
                    n => plural(n, "unplayed episode", "unplayed episodes"),
                };
                self.podcast_item(&p.show, &p.cover, info, true, p.favorite)
            })
            .collect();
        if let Some(ui) = self.ui() {
            // The same shows: only their rows change, so a list being
            // scrolled isn't rebuilt (feeds refresh one by one at start).
            let rows = ui.get_podcast_shows();
            if rows.row_count() == items.len() && items.iter().enumerate().all(|(i, it)| rows.row_data(i).is_some_and(|r| r.title == it.title)) {
                for (i, it) in items.into_iter().enumerate() {
                    if rows.row_data(i).as_ref() != Some(&it) {
                        rows.set_row_data(i, it);
                    }
                }
            } else {
                ui.set_podcast_shows(model(items));
            }
        }
        self.show_podcast_results();
    }

    fn show_podcast_results(&mut self) {
        let results = self.podcast_results.clone();
        let items: Vec<PodcastItem> = results
            .iter()
            .map(|s| {
                let subscribed = self.podcasts.iter().any(|p| p.show.feed_url == s.feed_url);
                self.podcast_item(s, &None, s.description.clone(), subscribed, false)
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_podcast_results(model(items));
        }
    }

    fn set_podcast_status(&self, loading: bool, status: &str) {
        if let Some(ui) = self.ui() {
            ui.set_podcast_loading(loading);
            ui.set_podcast_status(status.into());
        }
    }

    /// Searches the podcast directory, or reads a pasted RSS link.
    pub fn podcast_search(&mut self, query: &str) {
        let query = query.trim().to_string();
        let request = self.podcast_request.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(ui) = self.ui() {
            ui.set_podcast_view(0);
            ui.set_podcast_searching(!query.is_empty());
        }
        self.podcast_feed = None;
        self.podcast_preview = None;
        if query.is_empty() {
            self.podcast_results.clear();
            self.show_podcast_results();
            return self.set_podcast_status(false, "");
        }
        let is_link = query.starts_with("http://") || query.starts_with("https://");
        self.set_podcast_status(true, if is_link { "Reading the feed…" } else { "Searching podcasts…" });
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = if is_link {
                podcasts::fetch(&query).map(|feed| vec![feed.show])
            } else {
                podcasts::search(&query)
            };
            let _ = tx.send(Bg::PodcastResults { request, result: result.map_err(|e| format!("{e:#}")) });
        });
    }

    fn on_podcast_results(&mut self, request: u64, result: Result<Vec<Show>, String>) {
        if request != self.podcast_request.load(Ordering::SeqCst) {
            return;
        }
        match result {
            Ok(shows) => {
                let status = if shows.is_empty() { String::new() } else { plural(shows.len(), "show", "shows") };
                self.podcast_results = shows;
                self.set_podcast_status(false, &status);
            }
            Err(e) => {
                log(format!("podcasts: search failed: {e}"));
                self.podcast_results.clear();
                self.set_podcast_status(false, &format!("Couldn't search: {e}"));
            }
        }
        self.show_podcast_results();
    }

    /// The Subscribe button of a search result: subscribes, or, when
    /// subscribed already, unsubscribes.
    pub fn podcast_subscribe(&mut self, index: usize) {
        let Some(show) = self.podcast_results.get(index).cloned() else { return };
        if self.podcasts.iter().any(|p| p.show.feed_url == show.feed_url) {
            self.unsubscribe_feed(&show.feed_url);
            return;
        }
        self.subscribe_show(show);
    }

    /// Tapping a search result opens the show without subscribing to it
    /// (a show subscribed to already opens as usual).
    pub fn podcast_open_result(&mut self, index: usize) {
        let Some(show) = self.podcast_results.get(index).cloned() else { return };
        if let Some(i) = self.podcasts.iter().position(|p| p.show.feed_url == show.feed_url) {
            self.podcast_open(i);
            return;
        }
        self.podcast_feed = Some(show.feed_url.clone());
        self.podcast_episodes.clear();
        if let Some(ui) = self.ui() {
            ui.set_podcast_title(show.title.as_str().into());
            ui.set_podcast_author(show.author.as_str().into());
            ui.set_podcast_description(show.description.as_str().into());
            ui.set_podcast_image(Image::default());
            ui.set_podcast_has_image(false);
            ui.set_podcast_favorite(false);
            ui.set_podcast_subscribed(false);
            ui.set_podcast_episodes(ModelRc::default());
            ui.set_podcast_view(1);
        }
        self.podcast_preview = Some(show);
        self.fetch_podcast_preview();
    }

    fn fetch_podcast_preview(&mut self) {
        let Some(show) = self.podcast_preview.clone() else { return };
        self.set_podcast_status(true, "Loading episodes…");
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = podcasts::fetch(&show.feed_url).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Bg::PodcastPreview { feed: show.feed_url, result });
        });
    }

    fn on_podcast_preview(&mut self, feed: String, result: Result<podcasts::Feed, String>) {
        if !self.podcast_preview.as_ref().is_some_and(|s| s.feed_url == feed) || self.podcast_feed.as_deref() != Some(feed.as_str()) {
            return;
        }
        match result {
            Ok(f) => {
                self.set_podcast_status(false, "");
                if let Some(show) = self.podcast_preview.as_mut() {
                    if show.description.is_empty() {
                        show.description = f.show.description.clone();
                    }
                }
                if let Some(ui) = self.ui() {
                    if ui.get_podcast_description().is_empty() {
                        ui.set_podcast_description(f.show.description.as_str().into());
                    }
                }
                self.podcast_episodes = f.episodes.into_iter().map(|episode| EpisodeState { episode, position: 0.0, played: false }).collect();
                self.reload_episodes();
            }
            Err(e) => self.set_podcast_status(false, &format!("Couldn't load the episodes: {e}")),
        }
    }

    /// The Subscribe / Unsubscribe button of the open show.
    pub fn podcast_toggle_subscription(&mut self) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        match self.podcast_preview.clone().filter(|s| s.feed_url == feed) {
            Some(show) => self.subscribe_show(show),
            None => self.unsubscribe_feed(&feed),
        }
    }

    fn subscribe_show(&mut self, show: Show) {
        self.set_podcast_status(true, &format!("Subscribing to {}…", show.title));
        let feed_url = show.feed_url.clone();
        let (tx, db, covers) = (self.bg_tx.clone(), self.paths.database.clone(), self.paths.covers.clone());
        thread::spawn(move || {
            let result = (|| -> anyhow::Result<String> {
                let feed = podcasts::fetch(&show.feed_url)?;
                let mut info = feed.show.clone();
                if info.image_url.is_none() {
                    info.image_url = show.image_url.clone();
                }
                let cover = info.image_url.as_deref().and_then(|url| save_podcast_cover(&covers, &info.feed_url, url));
                let lib = Library::open(&db)?;
                lib.subscribe_podcast(&info, cover.as_deref(), unix_now())?;
                lib.save_episodes(&info.feed_url, &feed.episodes)?;
                log(format!("podcasts: subscribed to {} ({} episodes)", info.title, feed.episodes.len()));
                Ok(info.title)
            })();
            let _ = tx.send(Bg::PodcastSubscribed { feed: feed_url, result: result.map_err(|e| format!("{e:#}")) });
        });
    }

    fn on_podcast_subscribed(&mut self, feed: String, result: Result<String, String>) {
        let ok = result.is_ok();
        match result {
            Ok(title) => {
                self.set_podcast_status(false, "");
                self.show_toast(&format!("Subscribed to {title}"));
            }
            Err(e) => {
                log(format!("podcasts: subscribe failed: {e}"));
                self.set_podcast_status(false, &format!("Couldn't subscribe: {e}"));
            }
        }
        self.refresh_podcasts();
        // The show is open: it is one of yours now.
        if ok && self.podcast_feed.as_deref() == Some(feed.as_str()) {
            self.podcast_preview = None;
            let cover = self.podcasts.iter().find(|p| p.show.feed_url == feed).map(|p| p.cover.clone()).unwrap_or_default();
            let (image, has_image) = self.podcast_thumb(&cover);
            if let Some(ui) = self.ui() {
                ui.set_podcast_subscribed(true);
                ui.set_podcast_image(image);
                ui.set_podcast_has_image(has_image);
            }
            self.reload_episodes();
        }
    }

    pub fn podcast_open(&mut self, index: usize) {
        let Some(p) = self.podcasts.get(index).cloned() else { return };
        self.podcast_feed = Some(p.show.feed_url.clone());
        self.podcast_preview = None;
        let (image, has_image) = self.podcast_thumb(&p.cover);
        if let Some(ui) = self.ui() {
            ui.set_podcast_subscribed(true);
            ui.set_podcast_title(p.show.title.as_str().into());
            ui.set_podcast_author(p.show.author.as_str().into());
            ui.set_podcast_description(p.show.description.as_str().into());
            ui.set_podcast_image(image);
            ui.set_podcast_has_image(has_image);
            ui.set_podcast_favorite(p.favorite);
            ui.set_podcast_view(1);
        }
        self.set_podcast_status(false, "");
        self.reload_episodes();
        self.podcast_refresh();
    }

    /// Marks a show in the list as a favourite (or not); favourites are listed first.
    pub fn podcast_toggle_favorite(&mut self, index: usize) {
        let Some(p) = self.podcasts.get(index).cloned() else { return };
        self.set_podcast_favorite(&p.show.feed_url, !p.favorite);
    }

    /// Same, for the show that is open.
    pub fn podcast_toggle_show_favorite(&mut self) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        let Some(p) = self.podcasts.iter().find(|p| p.show.feed_url == feed) else { return };
        let favorite = !p.favorite;
        self.set_podcast_favorite(&feed, favorite);
    }

    fn set_podcast_favorite(&mut self, feed: &str, favorite: bool) {
        if let Err(e) = self.library.set_podcast_favorite(feed, favorite) {
            return self.show_toast(&format!("Could not update favorites: {e}"));
        }
        self.refresh_podcasts();
        if self.podcast_feed.as_deref() == Some(feed) {
            if let Some(ui) = self.ui() {
                ui.set_podcast_favorite(favorite);
            }
        }
    }

    pub fn podcast_back(&mut self) {
        self.podcast_feed = None;
        self.podcast_preview = None;
        if let Some(ui) = self.ui() {
            ui.set_podcast_view(0);
        }
        self.set_podcast_status(false, "");
        self.refresh_podcasts();
    }

    /// The Podcasts menu button: always your shows (no search, no open show).
    pub fn podcast_home(&mut self) {
        self.podcast_request.fetch_add(1, Ordering::SeqCst);
        self.podcast_results.clear();
        self.show_podcast_results();
        if let Some(ui) = self.ui() {
            ui.set_podcast_searching(false);
        }
        self.podcast_back();
    }

    fn reload_episodes(&mut self) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        // A show not subscribed to keeps the episodes read from its feed.
        if !self.podcast_preview.as_ref().is_some_and(|s| s.feed_url == feed) {
            self.podcast_episodes = self.library.episodes(&feed).unwrap_or_default();
        }
        let items: Vec<EpisodeItem> = self.podcast_episodes.iter().map(|e| self.episode_item(&feed, e)).collect();
        if let Some(ui) = self.ui() {
            ui.set_podcast_episodes(model(items));
        }
    }

    fn episode_key(feed: &str, guid: &str) -> PathBuf {
        PathBuf::from(format!("podcast://{}", unitn_core::util::md5_hex(format!("{feed}\n{guid}").as_bytes())))
    }

    fn episode_item(&self, feed: &str, e: &EpisodeState) -> EpisodeItem {
        let ep = &e.episode;
        let key = Self::episode_key(feed, &ep.guid);
        let downloaded = podcasts::downloaded_file(&self.paths.podcasts, &key).is_some();
        let mut parts = Vec::new();
        let date = podcasts::format_date(ep.published);
        if !date.is_empty() {
            parts.push(date);
        }
        if ep.duration > 0 {
            parts.push(long_duration(ep.duration * 1000));
        }
        if e.played {
            parts.push("Played".into());
        } else if e.position > 0.0 && ep.duration > 0 {
            let left = (ep.duration as f64 - e.position).max(0.0);
            parts.push(format!("{} left", long_duration((left * 1000.0) as u64)));
        }
        if downloaded {
            parts.push("Downloaded".into());
        }
        EpisodeItem {
            key: key.to_string_lossy().as_ref().into(),
            title: ep.title.as_str().into(),
            info: parts.join(" • ").into(),
            played: e.played,
            progress: if ep.duration > 0 { (e.position / ep.duration as f64) as f32 } else { 0.0 },
            downloaded,
            download: self.downloads.get(&key).map_or(-2.0, |d| d.1),
        }
    }

    /// What the player opens for a song: a downloaded episode plays from its
    /// file, everything else as usual.
    fn track_source(&self, t: &Track) -> Source {
        if is_episode(t) {
            if let Some(file) = podcasts::downloaded_file(&self.paths.podcasts, &t.path) {
                return Source::File(file);
            }
        } else if self.is_downloaded(t) {
            if let Some(file) = downloads::file(&self.paths.songs, &t.path) {
                return Source::File(file);
            }
        }
        t.source()
    }

    /// The download button of an episode on the open show: downloads it,
    /// stops its download, or deletes the downloaded file.
    pub fn episode_download(&mut self, index: usize) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        let Some(state) = self.podcast_episodes.get(index).cloned() else { return };
        let key = Self::episode_key(&feed, &state.episode.guid);
        if let Some((cancel, _)) = self.downloads.get(&key) {
            cancel.store(true, Ordering::Relaxed);
            return;
        }
        if let Some(file) = podcasts::downloaded_file(&self.paths.podcasts, &key) {
            match std::fs::remove_file(&file) {
                Ok(()) => self.show_toast("Download deleted"),
                Err(e) => self.show_toast(&format!("Could not delete the download: {e}")),
            }
            self.update_episode_row(&key);
            self.show_downloads_size();
            return;
        }
        let Some(target) = podcasts::download_target(&self.paths.podcasts, &key, &state.episode) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.insert(key.clone(), (cancel.clone(), -1.0));
        self.update_episode_row(&key);
        log(format!("podcasts: downloading {}", state.episode.audio_url));
        let (tx, url) = (self.bg_tx.clone(), state.episode.audio_url.clone());
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_key = key.clone();
            let result = podcasts::download(&url, &target, &cancel, |progress| {
                let _ = progress_tx.send(Bg::EpisodeDownload { key: progress_key.clone(), progress });
            });
            let _ = tx.send(Bg::EpisodeDownloaded { key, result: result.map_err(|e| format!("{e:#}")) });
        });
    }

    fn on_episode_download(&mut self, key: PathBuf, progress: f32) {
        let Some(d) = self.downloads.get_mut(&key) else { return };
        d.1 = progress;
        self.update_episode_row(&key);
    }

    fn on_episode_downloaded(&mut self, key: PathBuf, result: Result<u64, String>) {
        let Some((cancel, _)) = self.downloads.remove(&key) else { return };
        match result {
            Ok(bytes) => log(format!("podcasts: downloaded {} ({bytes} bytes)", key.display())),
            Err(_) if cancel.load(Ordering::Relaxed) => {}
            Err(e) => {
                log(format!("podcasts: downloading {} failed: {e}", key.display()));
                self.show_toast(&format!("Download failed: {e}"));
            }
        }
        self.update_episode_row(&key);
        self.show_downloads_size();
    }

    /// Redraws one episode of the open show (its download state changed).
    fn update_episode_row(&self, key: &Path) {
        let Some(feed) = self.podcast_feed.as_deref() else { return };
        let Some(i) = self.podcast_episodes.iter().position(|e| Self::episode_key(feed, &e.episode.guid) == key) else {
            return;
        };
        let item = self.episode_item(feed, &self.podcast_episodes[i]);
        if let Some(ui) = self.ui() {
            let rows = ui.get_podcast_episodes();
            if i < rows.row_count() {
                rows.set_row_data(i, item);
            }
        }
    }

    /// Settings: how many episodes are downloaded and how much space they take.
    fn show_downloads_size(&self) {
        let (count, bytes) = podcasts::downloads_size(&self.paths.podcasts);
        let text = if count == 0 {
            "No episodes are downloaded.".to_string()
        } else {
            format!("{} downloaded, {}.", plural(count, "episode", "episodes"), format_bytes(bytes))
        };
        if let Some(ui) = self.ui() {
            ui.set_podcast_downloads(text.into());
        }
    }

    pub fn set_podcast_delete_played(&mut self, on: bool) {
        self.settings.podcast_delete_played = on;
        self.save_settings();
        if let Some(ui) = self.ui() {
            ui.set_podcast_delete_played(on);
        }
        if on {
            let playing = match self.current_item() {
                Some(Item::Track(t)) if is_episode(t) => Some(t.path.clone()),
                _ => None,
            };
            self.clean_played_downloads(playing.as_deref());
        }
    }

    /// Deletes every downloaded episode (Settings), except one downloading.
    pub fn delete_podcast_downloads(&mut self) {
        let mut deleted = 0;
        if let Ok(entries) = std::fs::read_dir(&self.paths.podcasts) {
            for e in entries.flatten() {
                let path = e.path();
                let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if podcasts::DOWNLOAD_TYPES.contains(&ext.as_str()) && std::fs::remove_file(&path).is_ok() {
                    deleted += 1;
                }
            }
        }
        self.show_toast(&match deleted {
            0 => "There were no downloads to delete".to_string(),
            n => format!("Deleted {}", plural(n, "download", "downloads")),
        });
        self.show_downloads_size();
        self.reload_episodes();
    }

    /// With "delete it after it's played" on: removes the downloads of played
    /// episodes, except `keep` (the one playing now).
    fn clean_played_downloads(&mut self, keep: Option<&Path>) {
        if !self.settings.podcast_delete_played || podcasts::downloads_size(&self.paths.podcasts).0 == 0 {
            return;
        }
        let feeds: Vec<String> = self.podcasts.iter().map(|p| p.show.feed_url.clone()).collect();
        let mut deleted = 0;
        for feed in feeds {
            for e in self.library.episodes(&feed).unwrap_or_default().iter().filter(|e| e.played) {
                let key = Self::episode_key(&feed, &e.episode.guid);
                if Some(key.as_path()) == keep || self.downloads.contains_key(&key) {
                    continue;
                }
                if let Some(file) = podcasts::downloaded_file(&self.paths.podcasts, &key) {
                    if std::fs::remove_file(&file).is_ok() {
                        deleted += 1;
                    }
                }
            }
        }
        if deleted > 0 {
            log(format!("podcasts: deleted {deleted} played downloads"));
            self.reload_episodes();
        }
    }

    /// Reloads the open show's feed.
    pub fn podcast_refresh(&mut self) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        if self.podcast_preview.as_ref().is_some_and(|s| s.feed_url == feed) {
            return self.fetch_podcast_preview();
        }
        self.set_podcast_status(true, "");
        let (tx, db) = (self.bg_tx.clone(), self.paths.database.clone());
        thread::spawn(move || {
            let result = refresh_feed(&db, &feed);
            let _ = tx.send(Bg::PodcastRefreshed { feed, result: result.map_err(|e| format!("{e:#}")) });
        });
    }

    /// Checks every subscription for new episodes (at startup).
    fn refresh_all_podcasts(&self) {
        let feeds: Vec<String> = self.podcasts.iter().map(|p| p.show.feed_url.clone()).collect();
        if feeds.is_empty() {
            return;
        }
        let (tx, db) = (self.bg_tx.clone(), self.paths.database.clone());
        thread::spawn(move || {
            for feed in feeds {
                let result = refresh_feed(&db, &feed);
                let _ = tx.send(Bg::PodcastRefreshed { feed, result: result.map_err(|e| format!("{e:#}")) });
            }
        });
    }

    fn on_podcast_refreshed(&mut self, feed: String, result: Result<(), String>) {
        let open = self.podcast_feed.as_deref() == Some(feed.as_str());
        if let Err(e) = &result {
            log(format!("podcasts: refreshing {feed} failed: {e}"));
        }
        if open {
            match result {
                Ok(()) => self.set_podcast_status(false, ""),
                Err(e) => self.set_podcast_status(false, &format!("Couldn't refresh: {e}")),
            }
            self.reload_episodes();
        } else {
            self.refresh_podcasts();
        }
    }

    /// Unsubscribes from a show. If it is open it stays open, with its
    /// episodes, and can be subscribed to again.
    fn unsubscribe_feed(&mut self, feed: &str) {
        let Some(show) = self.podcasts.iter().find(|p| p.show.feed_url == feed).map(|p| p.show.clone()) else { return };
        if let Err(e) = self.library.unsubscribe_podcast(feed) {
            return self.show_toast(&format!("Could not unsubscribe: {e}"));
        }
        self.show_toast(&format!("Unsubscribed from {}", show.title));
        if self.podcast_feed.as_deref() == Some(feed) {
            self.podcast_preview = Some(show);
            if let Some(ui) = self.ui() {
                ui.set_podcast_subscribed(false);
                ui.set_podcast_favorite(false);
            }
        }
        self.refresh_podcasts();
    }

    /// A podcast episode as something the player (and playlists) can take.
    fn episode_track(&mut self, feed: &str, state: &EpisodeState) -> Option<Track> {
        let (title, cover) = match self.podcasts.iter().find(|p| p.show.feed_url == feed) {
            Some(p) => (p.show.title.clone(), p.cover.clone()),
            // A show opened from the search results.
            None => (self.podcast_preview.as_ref().filter(|s| s.feed_url == feed)?.title.clone(), None),
        };
        let ep = &state.episode;
        let key = Self::episode_key(feed, &ep.guid);
        let track = Track {
            path: key.clone(),
            title: ep.title.clone(),
            artist: title.clone(),
            album: title.clone(),
            album_artist: title,
            duration_ms: ep.duration * 1000,
            cover,
            stream_url: Some(ep.audio_url.clone()),
            stream_ext: ep.extension(),
            ..Default::default()
        };
        self.episode_keys.insert(key, (feed.to_string(), ep.guid.clone()));
        Some(track)
    }

    pub fn podcast_play(&mut self, index: usize) {
        let Some(feed) = self.podcast_feed.clone() else { return };
        let Some(state) = self.podcast_episodes.get(index).cloned() else { return };
        let Some(track) = self.episode_track(&feed, &state) else { return };
        let key = track.path.clone();
        // Continue where it was left (unless it was finished).
        self.resume_at = (!state.played && state.position > 10.0).then(|| (key, state.position));
        self.episode_saved_at = if self.resume_at.is_some() { state.position } else { 0.0 };
        self.play_tracks(vec![track], 0, false);
    }

    /// Seeks to the saved position once a resumed episode is playing.
    fn resume_episode(&mut self) {
        let Some((key, position)) = self.resume_at.take() else { return };
        if matches!(self.current_item(), Some(Item::Track(t)) if t.path == key) {
            log(format!("podcasts: resuming at {position:.0} s"));
            self.player.seek(position);
            self.show_toast(&format!("Continuing at {}", format_time(position)));
        }
    }

    /// Remembers how far the current episode got (every 15 s and at the end).
    fn track_episode_progress(&mut self) {
        if self.resume_at.is_some() {
            return; // not at the saved position yet
        }
        let Some(Item::Track(t)) = self.current_item() else { return };
        let Some((feed, guid)) = self.episode_keys.get(&t.path).cloned() else { return };
        let duration = self.duration.unwrap_or(0.0);
        let played = duration > 60.0 && self.position >= duration - 30.0;
        if (self.position - self.episode_saved_at).abs() < 15.0 && !played {
            return;
        }
        if played && self.episode_saved_at >= duration - 30.0 {
            return; // already marked as played
        }
        self.episode_saved_at = self.position;
        if let Err(e) = self.library.set_episode_progress(&feed, &guid, self.position, played) {
            log(format!("podcasts: could not save progress: {e:#}"));
        }
        if self.podcast_feed.as_deref() == Some(feed.as_str()) {
            if let Some(i) = self.podcast_episodes.iter().position(|e| e.episode.guid == guid) {
                self.podcast_episodes[i].position = self.position;
                self.podcast_episodes[i].played = played;
                let item = self.episode_item(&feed, &self.podcast_episodes[i]);
                if let Some(ui) = self.ui() {
                    let m = ui.get_podcast_episodes();
                    if i < m.row_count() {
                        m.set_row_data(i, item);
                    }
                }
            }
        }
    }
}

/// Connects every UI callback to the application state.
pub fn connect(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    // Helper: run `f` with mutable access to the app.
    fn with(app: &Rc<RefCell<App>>, f: impl FnOnce(&mut App)) {
        if let Ok(mut a) = app.try_borrow_mut() {
            f(&mut a);
        }
    }

    macro_rules! on {
        ($setter:ident, |$a:ident $(, $arg:ident)*| $body:expr) => {{
            let app = app.clone();
            ui.$setter(move |$($arg),*| with(&app, |$a| $body));
        }};
    }

    // Drag and drop inside the window (songs etc. onto playlists and the queue).
    let dnd = ui.global::<Dnd>();
    dnd.on_payload(|what| slint::DataTransfer::from(SharedString::from(format!("{DRAG_PREFIX}{what}"))));
    dnd.on_ours(|data| data.plain_text().is_ok_and(|t| t.starts_with(DRAG_PREFIX)));
    {
        let app = app.clone();
        dnd.on_dropped(move |data, target| {
            let Ok(text) = data.plain_text() else { return };
            // Later, so the drag has fully ended before lists are rebuilt.
            let app = app.clone();
            slint::Timer::single_shot(Duration::ZERO, move || with(&app, |a| a.drop_items(&text, target)));
        });
    }

    on!(on_open_album, |a, i| a.open_album(i.max(0) as usize));
    on!(on_open_artist, |a, i| a.open_artist(i.max(0) as usize));
    on!(on_search_pick, |a, kind, i| a.search_pick(kind, i.max(0) as usize));
    on!(on_play_artist, |a, shuffled| a.play_artist(shuffled));
    on!(on_double_click_play_changed, |a, on| a.set_double_click_play(on));
    on!(on_scroll_titles_changed, |a, on| a.set_scroll_titles(on));
    on!(on_accent_changed, |a, i| a.set_accent(i));
    on!(on_keep_awake_changed, |a, on| a.set_keep_awake(on));
    on!(on_np_compact_card_changed, |a, on| a.set_np_compact_card(on));
    on!(on_album_view_changed, |a, mode| a.set_library_view(false, mode));
    on!(on_artist_view_changed, |a, mode| a.set_library_view(true, mode));
    on!(on_sidebar_collapsed_changed, |a, on| a.set_sidebar_collapsed(on));
    ui.on_open_link(|url| {
        // Only the app's own pages and the online services' key pages.
        const ALLOWED: [&str; 4] = [
            "https://github.com/boka89/",
            "https://unitn.bokors.net",
            unitn_core::catalogs::JAMENDO_KEY_PAGE,
            unitn_core::catalogs::AUDIUS_KEY_PAGE,
        ];
        if ALLOWED.iter().any(|p| url.starts_with(p)) {
            open_in_browser(url.as_str());
        }
    });
    on!(on_dup_open, |a| a.find_duplicates());
    on!(on_dup_play, |a, i| a.play_duplicate(i.max(0) as usize));
    on!(on_dup_show, |a, i| a.show_duplicate(i.max(0) as usize));
    on!(on_dup_hide_changed, |a, on| a.set_hide_duplicates(on));
    on!(on_fullscreen_lyrics_changed, |a, on| a.set_fullscreen_lyrics(on));
    on!(on_fullscreen_opened, |a| a.load_lyrics());
    on!(on_launch_at_startup_changed, |a, on| a.set_launch_at_startup(on));
    on!(on_pick_bio_language, |a, i| a.pick_bio_language(i.max(0) as usize));
    on!(on_artist_info_online_changed, |a, on| a.set_artist_info_online(on));
    on!(on_show_all_albums, |a| a.show_all_albums());
    on!(on_play_album, |a, shuffle| a.play_album(shuffle));
    on!(on_play_album_track, |a, i| a.play_album_track(i.max(0) as usize));
    on!(on_play_song, |a, i| a.play_song(i.max(0) as usize));
    on!(on_toggle_song_selected, |a, i| a.toggle_song_selected(i.max(0) as usize));
    on!(on_clear_song_selection, |a| a.clear_song_selection());
    {
        let app = app.clone();
        ui.on_song_swiped(move |i, next| {
            let mut text = String::new();
            with(&app, |a| text = a.song_swiped(i.max(0) as usize, next));
            text.into()
        });
    }
    on!(on_rescan, |a| a.start_scan());
    on!(on_radio_select_tab, |a, t| a.load_radio_tab(t));
    on!(on_radio_genre, |a, g| a.radio_genre(g.max(0) as usize));
    on!(on_radio_open_picker, |a, k| a.radio_open_picker(k));
    on!(on_radio_picker_pick, |a, i| a.radio_picker_pick(i.max(0) as usize));
    on!(on_radio_picker_search, |a, t| a.radio_picker_search(t.as_str()));
    on!(on_add_custom_stream, |a, name, url| a.add_custom_stream(name.as_str(), url.as_str()));
    on!(on_play_station, |a, i| a.play_station(i.max(0) as usize));
    on!(on_toggle_favorite, |a, i| a.toggle_favorite(i.max(0) as usize));
    on!(on_play_queue_index, |a, i| a.play_queue_index(i.max(0) as usize));
    on!(on_remove_queue_index, |a, i| a.remove_queue_index(i.max(0) as usize));
    on!(on_clear_queue, |a| a.clear_queue());
    on!(on_move_queue_index, |a, from, to| a.move_queue_item(from.max(0) as usize, to.max(0) as usize));
    on!(on_move_playlist_track, |a, from, to| a.move_playlist_track(from.max(0) as usize, to.max(0) as usize));
    on!(on_toggle_play, |a| a.toggle_play());
    on!(on_next, |a| {
        log("player: next song (asked)");
        a.next(false)
    });
    on!(on_previous, |a| {
        log("player: previous song (asked)");
        a.previous()
    });
    on!(on_previous_song, |a| {
        log("player: previous song (swiped)");
        a.previous_song()
    });
    on!(on_seek, |a, f| a.seek_fraction(f));
    on!(on_seek_relative, |a, d| a.seek_relative(d as f64));
    on!(on_volume_changed, |a, v| a.set_volume(v));
    on!(on_toggle_shuffle, |a| a.toggle_shuffle());
    on!(on_cycle_repeat, |a| a.cycle_repeat());
    on!(on_theme_selected, |a, m| a.set_theme(m));
    on!(on_opacity_changed, |a, v| a.set_opacity(v));
    on!(on_viz_style_changed, |a, s| a.set_viz_style(s));
    on!(on_density_changed, |a, c| a.set_compact_lists(c));
    on!(on_eq_toggle, |a, on| a.set_eq_enabled(on));
    on!(on_eq_preset_selected, |a, i| a.select_eq_preset(i));
    on!(on_eq_band_changed, |a, i, v| a.set_eq_band(i.max(0) as usize, v));
    on!(on_eq_preamp_changed, |a, v| a.set_eq_preamp(v));
    on!(on_eq_reset, |a| a.reset_eq());
    on!(on_glass_changed, |a, on| a.set_glass(on));
    on!(on_glass_keep, |a| a.keep_glass());
    on!(on_eq_curve_aspect, |a, aspect| a.set_eq_aspect(aspect));
    on!(on_eq_open_changed, |a, open| a.set_eq_open(open));
    on!(on_download_art_changed, |a, on| a.set_download_art(on));
    on!(on_open_playlist, |a, i| a.open_playlist(i.max(0) as usize));
    on!(on_new_playlist, |a| a.new_playlist());
    on!(on_rename_playlist, |a, name| a.rename_playlist(name.as_str()));
    on!(on_delete_playlist, |a| a.delete_playlist());
    on!(on_play_playlist, |a, shuffle| a.play_playlist(shuffle));
    on!(on_play_playlist_track, |a, i| a.play_playlist_track(i.max(0) as usize));
    on!(on_save_queue_as_playlist, |a| a.save_queue_as_playlist());
    on!(on_toggle_like, |a| a.toggle_like());
    on!(on_toggle_mini_player, |a| a.toggle_mini_player());
    on!(on_toggle_mini_lyrics, |a| a.toggle_mini_lyrics());
    on!(on_set_sort, |a, page, index| a.set_sort(page, index.max(0) as usize));
    on!(on_sort_ignore_articles_changed, |a, on| a.set_sort_ignore_articles(on));
    on!(on_page_changed, |a, page| a.page_changed(page));
    on!(on_stats_period_changed, |a, p| a.set_stats_period(p));
    on!(on_album_range, |a, first, last| a.set_album_range(first, last));
    on!(on_artist_range, |a, first, last| a.set_artist_range(first, last));
    on!(on_flip_sort, |a, page| a.flip_sort(page));
    on!(on_track_menu_requested, |a, c, i| a.track_menu_requested(c, i));
    on!(on_track_menu_action, |a, action, pl| a.track_menu_action(action, pl));
    on!(on_eq_bands_changed, |a, n| a.set_eq_bands(n));
    on!(on_open_server, |a, i| a.open_server(i.max(0) as usize));
    on!(on_open_catalog, |a, i| a.open_catalog(i.max(0) as usize));
    on!(on_search_catalog, |a, q| a.search_catalog(q.to_string()));
    on!(on_connect_catalog, |a, jamendo, key| a.connect_catalog(jamendo, key.to_string()));
    on!(on_remove_catalog, |a, jamendo| a.remove_catalog(jamendo));
    on!(on_refresh_server, |a| a.refresh_server());
    on!(on_open_server_album, |a, i| a.open_server_album(i.max(0) as usize));
    on!(on_albums_visible, |a, first, last| a.albums_visible(first.max(0) as usize, last.max(0) as usize));
    on!(on_server_albums_visible, |a, first, last| a.server_albums_visible(first.max(0) as usize, last.max(0) as usize));
    on!(on_select_source, |a, i| a.select_source(i));
    on!(on_remove_server, |a, i| a.remove_server(i.max(0) as usize));
    on!(on_connect_server, |a, kind, url, user, secret| a.connect_server(kind, url.to_string(), user.to_string(), secret.to_string()));
    on!(on_close_server_dialog, |a| a.close_server_dialog());
    on!(on_find_plex, |a| a.find_plex());
    on!(on_pick_plex, |a, i| a.pick_plex(i.max(0) as usize));
    on!(on_crossfade_changed, |a, secs| a.set_crossfade(secs));
    on!(on_gapless_albums_changed, |a, on| a.set_gapless_albums(on));
    on!(on_lyrics_online_changed, |a, on| a.set_lyrics_online(on));
    on!(on_startup_sound_changed, |a, on| a.set_startup_sound(on));
    on!(on_resume_session_changed, |a, on| a.set_resume_session(on));
    on!(on_save_lyrics, |a, kind| a.save_lyrics(kind, false));
    on!(on_lyrics_autosave_changed, |a, v| a.set_lyrics_autosave(v));
    on!(on_lyrics_open_changed, |a, open| a.set_lyrics_open(open));
    on!(on_podcast_subscribe, |a, i| a.podcast_subscribe(i.max(0) as usize));
    on!(on_podcast_open, |a, i| a.podcast_open(i.max(0) as usize));
    on!(on_podcast_back, |a| a.podcast_back());
    on!(on_podcast_refresh, |a| a.podcast_refresh());
    on!(on_podcast_unsubscribe, |a| a.podcast_toggle_subscription());
    on!(on_podcast_open_result, |a, i| a.podcast_open_result(i.max(0) as usize));
    on!(on_podcast_home, |a| a.podcast_home());
    on!(on_podcast_play, |a, i| a.podcast_play(i.max(0) as usize));
    on!(on_podcast_download, |a, i| a.episode_download(i.max(0) as usize));
    on!(on_sleep_timer, |a, choice| a.sleep_timer(choice));
    on!(on_podcast_delete_played_changed, |a, on| a.set_podcast_delete_played(on));
    on!(on_delete_podcast_downloads, |a| a.delete_podcast_downloads());
    on!(on_delete_song_downloads, |a| a.delete_song_downloads());
    on!(on_now_playing_back, |a| a.now_playing_back());
    on!(on_play_downloads, |a, shuffle| a.play_downloads(shuffle));
    on!(on_play_download_track, |a, i| a.play_download_track(i.max(0) as usize));
    on!(on_open_download_album, |a, i| a.open_download_album(i.max(0) as usize));
    on!(on_open_download_artist, |a, i| a.open_download_artist(i.max(0) as usize));
    on!(on_podcast_toggle_favorite, |a, i| a.podcast_toggle_favorite(i.max(0) as usize));
    on!(on_podcast_toggle_show_favorite, |a| a.podcast_toggle_show_favorite());
    on!(on_fix_search, |a, artist, album| a.fix_search(artist.to_string(), album.to_string()));
    on!(on_fix_select, |a, i| a.fix_select(i.max(0) as usize));
    on!(on_fix_save, |a, artist, album| a.fix_save(artist.to_string(), album.to_string()));
    on!(on_fix_cancel, |a| a.close_fix_dialog());
    {
        let app = app.clone();
        ui.on_fix_choose_image(move || {
            if let Some(file) = crate::dialogs::pick_cover_image() {
                with(&app, |a| a.fix_set_local_image(file));
            }
        });
    }
    {
        let app = app.clone();
        ui.on_artist_choose_image(move || {
            if let Some(file) = crate::dialogs::pick_artist_image() {
                with(&app, |a| a.set_own_artist_photo(file));
            }
        });
    }

    // File dialogs run before borrowing the app state (see add_folder).
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_export_playlist(move || {
            let name = weak.upgrade().map(|u| u.get_playlist_name().to_string()).unwrap_or_default();
            let file_name = format!("{}.m3u", if name.is_empty() { "Playlist" } else { &name });
            if let Some(file) = crate::dialogs::save_playlist(&file_name) {
                with(&app, |a| a.export_playlist(file));
            }
        });
    }
    {
        let app = app.clone();
        ui.on_import_playlist(move || {
            if let Some(file) = crate::dialogs::pick_playlist() {
                with(&app, |a| a.import_playlist(file));
            }
        });
    }
    on!(on_remove_folder, |a, i| a.remove_folder(i.max(0) as usize));

    // The folder dialog runs a nested event loop on some platforms, so open
    // it before borrowing the app state.
    {
        let app = app.clone();
        ui.on_add_folder(move || {
            #[cfg(target_os = "android")]
            {
                with(&app, |a| a.find_music());
            }
            #[cfg(not(target_os = "android"))]
            {
                if let Some(folder) = crate::dialogs::pick_music_folder() {
                    with(&app, |a| a.add_folder(folder));
                }
            }
        });
    }

    // Debounced searches: wait until typing pauses.
    {
        let app = app.clone();
        let timer = Rc::new(Timer::default());
        ui.on_library_search(move |text| {
            let app = app.clone();
            timer.start(TimerMode::SingleShot, Duration::from_millis(200), move || {
                with(&app, |a| a.search_library(text.as_str()));
            });
        });
    }
    {
        let app = app.clone();
        let timer = Rc::new(Timer::default());
        ui.on_podcast_search(move |text| {
            let app = app.clone();
            timer.start(TimerMode::SingleShot, Duration::from_millis(500), move || {
                with(&app, |a| a.podcast_search(text.as_str()));
            });
        });
    }
    {
        let app = app.clone();
        let timer = Rc::new(Timer::default());
        ui.on_radio_search(move |text| {
            let app = app.clone();
            timer.start(TimerMode::SingleShot, Duration::from_millis(400), move || {
                with(&app, |a| a.radio_search(text.as_str()));
            });
        });
    }
}

/// Opens a web page in the browser. Returns false if that failed.
#[cfg(target_os = "android")]
fn open_in_browser(url: &str) -> bool {
    crate::android::platform().is_some_and(|p| p.open_url(url))
}

/// Opens a web page in the default browser. Returns false if that failed.
#[cfg(not(target_os = "android"))]
fn open_in_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        Ok(_) => true,
        Err(e) => {
            log(format!("could not open the browser: {e}"));
            false
        }
    }
}

/// TheAudioDB's info on `name`: from the library's cache, else looked up
/// (and cached). `None`: unknown, or the lookup failed.
fn artist_info_cached(library: &Library, name: &str, fetcher: &mut ArtFetcher) -> Option<artistinfo::ArtistInfo> {
    let now = unix_now();
    if let Ok(Some(cached)) = library.cached_artist_info(name, now) {
        return cached;
    }
    match artistinfo::lookup(name, fetcher) {
        Ok(info) => {
            let _ = library.cache_artist_info(name, info.as_ref(), now);
            info
        }
        Err(e) => {
            log(format!("artist info: {name}: {e:#}"));
            None
        }
    }
}

/// The biography languages to prefer: the one picked in Settings, else the
/// computer's language.
fn bio_languages(picked: &str) -> Vec<&'static str> {
    if let Some(l) = artistinfo::LANGUAGES.iter().map(|(s, _, _)| *s).find(|s| *s == picked) {
        return vec![l];
    }
    system_locales().iter().filter_map(|l| artistinfo::language_for(l)).collect()
}

/// The computer's languages, most preferred first ("hu_HU", "en-US"…).
fn system_locales() -> Vec<String> {
    let mut out: Vec<String> = ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .flat_map(|v| v.split(':').map(str::to_string).collect::<Vec<_>>())
        .filter(|v| !v.is_empty() && v != "C" && v != "POSIX" && !v.starts_with("C."))
        .collect();
    #[cfg(target_os = "macos")]
    if let Ok(o) = std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output() {
        // ( "hu-HU", "en-US" )
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        out.extend(text.split(['"', ',', '(', ')', '\n', ' ']).map(str::trim).filter(|s| s.len() >= 2).map(str::to_string));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH (85) wide characters.
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            out.insert(0, String::from_utf16_lossy(&buf[..(n - 1) as usize]));
        }
    }
    out
}

/// Duplicates: how good a copy is (see `duplicates::quality`), with the
/// bitrate worked out from a local file's size.
fn copy_quality(t: &Track) -> f64 {
    let size = if t.is_remote() { 0 } else { std::fs::metadata(&t.path).map(|m| m.len()).unwrap_or(0) };
    unitn_core::duplicates::quality(t, bitrate_kbps(t, size))
}

/// Average bitrate of a file of `size` bytes, when its length is known.
fn bitrate_kbps(t: &Track, size: u64) -> Option<u32> {
    (size > 0 && t.duration_ms > 1000).then(|| (size * 8 / t.duration_ms) as u32)
}

/// Songs page with "each song once": the best copy of every duplicate.
fn keep_best_copies(songs: Vec<Track>) -> Vec<Track> {
    let groups = unitn_core::duplicates::find(&songs, copy_quality);
    if groups.is_empty() {
        return songs;
    }
    let drop: HashSet<PathBuf> = groups
        .iter()
        .flat_map(|g| g.tracks.iter().enumerate().filter(move |(i, _)| *i != g.best).map(|(_, t)| t.path.clone()))
        .collect();
    songs.into_iter().filter(|t| !drop.contains(&t.path)).collect()
}

/// 3:05, 1:02:03.
fn format_duration(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// 12345 → "12,345".
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Seconds as "3 d 4 h", "5 h 12 min", "12 min" or "40 s".
fn long_time(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{secs} s")
    }
}

/// "2026-11-25" → "Nov 25".
fn short_date(day: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = day.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1)));
    let day_no = day.get(8..10).map(|d| d.trim_start_matches('0')).unwrap_or("");
    match month {
        Some(m) => format!("{m} {day_no}"),
        None => day.to_string(),
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Cache key for a song's lyrics.
fn lyrics_key(t: &Track) -> String {
    format!("{}\u{1f}{}\u{1f}{}", t.artist.to_lowercase(), t.title.to_lowercase(), t.duration_ms / 1000)
}

/// Looks for lyrics: next to the file or in its tags, then the cache, then
/// LRCLIB. Runs on a worker thread. Returns the lyrics and whether an online
/// lookup failed.
fn find_lyrics(track: &Track, db: &Path, online: bool) -> (Option<Lyrics>, bool) {
    if !track.is_remote() {
        if let Some(l) = lyrics::local(&track.path) {
            return (Some(l), false);
        }
    }
    let key = lyrics_key(track);
    let lib = Library::open(db).ok();
    if let Some(lib) = &lib {
        match lib.cached_lyrics(&key, unix_now()) {
            Ok(Some(Some((_, source)))) if source == "instrumental" => return (Some(Lyrics::instrumental("LRCLIB")), false),
            Ok(Some(Some((body, source)))) => return (lyrics::parse(&body, &source), false),
            Ok(Some(None)) => return (None, false),
            _ => {}
        }
    }
    if !online {
        return (None, false);
    }
    match lyrics::lrclib(&track.artist, &track.title, &track.album, track.duration_secs()) {
        Ok(found) => {
            if let Some(lib) = &lib {
                let _ = match &found {
                    Some(l) if l.instrumental => lib.cache_lyrics(&key, Some(""), "instrumental", unix_now()),
                    Some(l) => lib.cache_lyrics(&key, Some(&l.to_text()), &l.source, unix_now()),
                    None => lib.cache_lyrics(&key, None, "", unix_now()),
                };
            }
            log(format!("lyrics: LRCLIB {} \"{} - {}\"", if found.is_some() { "found" } else { "has nothing for" }, track.artist, track.title));
            (found, false)
        }
        Err(e) => {
            log(format!("lyrics: LRCLIB lookup failed: {e:#}"));
            (None, true)
        }
    }
}

/// Downloads a show's artwork into the covers folder.
fn save_podcast_cover(covers: &Path, feed: &str, url: &str) -> Option<PathBuf> {
    let data = servers::fetch_image(url).map_err(|e| log(format!("podcasts: artwork failed: {e:#}"))).ok()?;
    let ext = if data.starts_with(&[0x89, b'P', b'N', b'G']) { "png" } else { "jpg" };
    std::fs::create_dir_all(covers).ok()?;
    let path = covers.join(format!("podcast-{}.{ext}", unitn_core::util::md5_hex(feed.as_bytes())));
    std::fs::write(&path, data).ok()?;
    Some(path)
}

/// Reloads a feed and stores its episodes (worker thread).
fn refresh_feed(db: &Path, feed_url: &str) -> anyhow::Result<()> {
    let feed = podcasts::fetch(feed_url)?;
    let lib = Library::open(db)?;
    lib.save_episodes(feed_url, &feed.episodes)?;
    Ok(())
}
