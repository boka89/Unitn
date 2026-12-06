//! Online music catalogs: Jamendo and Audius.
//!
//! Both offer free, full-length songs with a public API. Each user brings
//! their own key, so every person uses the API under their own account:
//!
//! - **Jamendo** (independent music under Creative Commons licences) needs a
//!   free client ID from <https://devportal.jamendo.com>. The API may be used
//!   freely for non-commercial uses, which Unitn is.
//! - **Audius** (an open music platform) works without a key; a bearer token
//!   from audius.co → Settings → Manage your apps raises the rate limits.
//!
//! They are browsed like a music server (popular albums, search, album
//! songs), but their songs are never copied into the user's library.
//! A catalog "album" can also be a list of single songs: the popular songs
//! of the week (`POPULAR_SONGS`) or the songs matching a search
//! (`SEARCH_SONGS` + the query).

use anyhow::{anyhow, bail, Result};
use serde_json::Value;

use crate::model::Track;
use crate::servers::{agent, explain, new_device_id, str_of, track_key, ServerAlbum, ServerConfig, ServerKind};

pub const JAMENDO_API: &str = "https://api.jamendo.com/v3.0";
pub const AUDIUS_API: &str = "https://api.audius.co/v1";
/// Where to get a free key (shown in Settings).
pub const JAMENDO_KEY_PAGE: &str = "https://devportal.jamendo.com/";
pub const AUDIUS_KEY_PAGE: &str = "https://audius.co/settings";

/// Id of the "album" holding this week's popular songs.
pub const POPULAR_SONGS: &str = "@popular";
/// Id prefix of the "album" holding the songs that match a search.
pub const SEARCH_SONGS: &str = "@search:";

/// Albums (and song lists) shown when a catalog is opened.
const ALBUMS: usize = 100;
/// Songs in a song list.
const SONGS: usize = 50;
/// Identifies Unitn to Audius (asked for on calls without a key).
const APP_NAME: &str = "Unitn";

/// A catalog song with what the track itself has no room for.
#[derive(Debug, Clone)]
pub(crate) struct Song {
    pub track: Track,
    /// Artwork address (the song's own, or its album's).
    pub art: Option<String>,
    /// The album the song belongs to, if the catalog says.
    pub album_id: Option<String>,
}

fn tracks(songs: Vec<Song>) -> Vec<Track> {
    songs
        .into_iter()
        .map(|s| {
            let mut t = s.track;
            t.art_url = s.art;
            t
        })
        .collect()
}

/// Checks the key and returns the configuration to save. Jamendo needs a
/// client ID; for Audius the key is optional (empty = none).
pub fn connect(kind: ServerKind, key: &str) -> Result<ServerConfig> {
    let key = key.trim();
    let cfg = ServerConfig {
        kind,
        name: kind.label().to_string(),
        url: match kind {
            ServerKind::Jamendo => JAMENDO_API.to_string(),
            _ => AUDIUS_API.to_string(),
        },
        user: String::new(),
        token: key.to_string(),
        user_id: String::new(),
        device_id: new_device_id(),
    };
    match kind {
        ServerKind::Jamendo => {
            if key.is_empty() {
                bail!("Enter your Jamendo client ID (it's free: devportal.jamendo.com)");
            }
            jamendo::get(&cfg, "albums/", &[("limit", "1")])?;
        }
        ServerKind::Audius => {
            audius::get(&cfg, "/tracks/trending", &[("limit", "1")])?;
        }
        _ => bail!("{} is not an online catalog", kind.label()),
    }
    Ok(cfg)
}

/// What a catalog shows when opened: this week's popular songs (as one
/// list), then the popular albums.
pub fn popular(cfg: &ServerConfig) -> Result<Vec<ServerAlbum>> {
    let (songs, mut albums) = match cfg.kind {
        ServerKind::Jamendo => (jamendo::popular_tracks(cfg)?, jamendo::popular_albums(cfg)?),
        ServerKind::Audius => (audius::trending_tracks(cfg)?, audius::trending_albums(cfg)?),
        _ => bail!("not a catalog"),
    };
    let mut out = Vec::new();
    if let Some(first) = songs.first() {
        out.push(song_list(POPULAR_SONGS.to_string(), "Popular songs this week", cfg, first));
    }
    out.append(&mut albums);
    Ok(out)
}

/// Albums (and playlists, on Audius) matching `query`, after one list with
/// the matching songs.
pub fn search(cfg: &ServerConfig, query: &str) -> Result<Vec<ServerAlbum>> {
    let query = query.trim();
    if query.is_empty() {
        return popular(cfg);
    }
    let songs = search_songs(cfg, query)?;
    let mut albums = match cfg.kind {
        ServerKind::Jamendo => jamendo::search_albums(cfg, query, &songs)?,
        ServerKind::Audius => audius::search_playlists(cfg, query)?,
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    if let Some(first) = songs.first() {
        out.push(song_list(format!("{SEARCH_SONGS}{query}"), &format!("Songs matching “{query}”"), cfg, first));
    }
    out.append(&mut albums);
    Ok(out)
}

/// Songs matching `query` (title, artist or album).
pub fn search_tracks(cfg: &ServerConfig, query: &str) -> Result<Vec<Track>> {
    Ok(tracks(search_songs(cfg, query)?))
}

fn search_songs(cfg: &ServerConfig, query: &str) -> Result<Vec<Song>> {
    match cfg.kind {
        ServerKind::Jamendo => jamendo::search_tracks(cfg, query),
        ServerKind::Audius => audius::search_tracks(cfg, query),
        _ => Ok(Vec::new()),
    }
}

/// The songs of a catalog album, or of a song list.
pub fn album_tracks(cfg: &ServerConfig, album: &ServerAlbum) -> Result<Vec<Track>> {
    let mut tracks = if album.id == POPULAR_SONGS {
        tracks(match cfg.kind {
            ServerKind::Jamendo => jamendo::popular_tracks(cfg)?,
            _ => audius::trending_tracks(cfg)?,
        })
    } else if let Some(query) = album.id.strip_prefix(SEARCH_SONGS) {
        search_tracks(cfg, query)?
    } else {
        let mut t = tracks(match cfg.kind {
            ServerKind::Jamendo => jamendo::album_tracks(cfg, album)?,
            _ => audius::playlist_tracks(cfg, album)?,
        });
        t.sort_by_key(|t| (t.disc_no, t.track_no));
        return Ok(t);
    };
    // A song list keeps the catalog's order (most popular / best match first).
    for (i, t) in tracks.iter_mut().enumerate() {
        t.track_no = i as u32 + 1;
        t.disc_no = 0;
    }
    Ok(tracks)
}

/// A song's cover address, looked up again by its key (for songs
/// downloaded before covers were kept with downloads).
pub fn cover_url(cfg: &ServerConfig, key: &std::path::Path) -> Result<Option<String>> {
    let id = key.to_string_lossy().rsplit('/').next().unwrap_or_default().to_string();
    anyhow::ensure!(!id.is_empty(), "no song id");
    Ok(match cfg.kind {
        ServerKind::Jamendo => {
            let json = jamendo::get(cfg, "tracks/", &[("id", id.as_str()), ("imagesize", "300")])?;
            let it = &json["results"][0];
            it["image"].as_str().or(it["album_image"].as_str()).filter(|u| !u.is_empty()).map(str::to_string)
        }
        _ => audius::artwork(&audius::get(cfg, &format!("/tracks/{id}"), &[])?["data"]["artwork"]),
    })
}

/// The "album" card of a song list, with the first song's artwork.
fn song_list(id: String, title: &str, cfg: &ServerConfig, first: &Song) -> ServerAlbum {
    ServerAlbum { id, title: title.to_string(), artist: cfg.kind.label().to_string(), year: 0, image_url: first.art.clone() }
}

/// A number that may come as a JSON number or as a string ("192").
fn num_of(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0)
}

/// An id that may come as a string or a number.
fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The year of a date like "2011-12-29" or "2026-11-24T23:13:33Z".
fn year_of(v: &Value) -> u32 {
    v.as_str().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).unwrap_or(0)
}

/// A yes/no field, sent as `true`, `"true"`, `1` or `"1"`.
fn allowed(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1),
        Value::String(s) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    }
}

fn non_empty(v: &Value, fallback: &str) -> String {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback).to_string()
}

pub(crate) mod jamendo {
    use super::*;

    /// A GET request with the user's client ID. Jamendo answers errors
    /// (like a wrong client ID) with HTTP 200 and `headers.status = failed`.
    pub fn get(cfg: &ServerConfig, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut req = agent()
            .get(&format!("{JAMENDO_API}/{path}"))
            .query("client_id", &cfg.token)
            .query("format", "json");
        for (k, v) in query {
            req = req.query(k, v);
        }
        let json: Value = req.call().map_err(|e| explain(e, "Jamendo"))?.into_json()?;
        check(&json)?;
        Ok(json)
    }

    pub(crate) fn check(json: &Value) -> Result<()> {
        let headers = &json["headers"];
        if headers["status"].as_str() == Some("success") {
            return Ok(());
        }
        let code = num_of(&headers["code"]);
        let message = headers["error_message"].as_str().unwrap_or("unknown error");
        if code == 5 || message.contains("Client Id") {
            bail!("Jamendo didn't accept this client ID — check it on devportal.jamendo.com");
        }
        Err(anyhow!("Jamendo: {message}"))
    }

    pub fn popular_albums(cfg: &ServerConfig) -> Result<Vec<ServerAlbum>> {
        let limit = ALBUMS.to_string();
        let json = get(cfg, "albums/", &[("limit", &limit), ("order", "popularity_week"), ("imagesize", "300")])?;
        Ok(parse_albums(&json))
    }

    pub(crate) fn parse_albums(json: &Value) -> Vec<ServerAlbum> {
        let Some(items) = json["results"].as_array() else { return Vec::new() };
        items
            .iter()
            .filter_map(|it| {
                Some(ServerAlbum {
                    id: id_of(&it["id"])?,
                    title: non_empty(&it["name"], "Unknown Album"),
                    artist: non_empty(&it["artist_name"], "Unknown Artist"),
                    year: year_of(&it["releasedate"]),
                    image_url: it["image"].as_str().filter(|u| !u.is_empty()).map(str::to_string),
                })
            })
            .collect()
    }

    fn track_query() -> Vec<(&'static str, String)> {
        // mp32: variable bitrate, good quality (the default mp31 is 96 kbps).
        vec![
            ("audioformat", "mp32".into()),
            ("audiodlformat", "mp32".into()),
            ("imagesize", "300".into()),
            ("include", "musicinfo".into()),
        ]
    }

    pub fn popular_tracks(cfg: &ServerConfig) -> Result<Vec<Song>> {
        let mut q = track_query();
        q.push(("order", "popularity_week".into()));
        q.push(("limit", SONGS.to_string()));
        let q: Vec<(&str, &str)> = q.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Ok(parse_tracks(cfg, None, &get(cfg, "tracks/", &q)?["results"]))
    }

    pub fn search_tracks(cfg: &ServerConfig, query: &str) -> Result<Vec<Song>> {
        let mut q = track_query();
        q.push(("search", query.to_string()));
        q.push(("order", "relevance".into()));
        q.push(("limit", SONGS.to_string()));
        let q: Vec<(&str, &str)> = q.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Ok(parse_tracks(cfg, None, &get(cfg, "tracks/", &q)?["results"]))
    }

    /// Albums whose name matches, then the albums of the matching songs.
    pub fn search_albums(cfg: &ServerConfig, query: &str, songs: &[Song]) -> Result<Vec<ServerAlbum>> {
        let limit = ALBUMS.to_string();
        let json = get(cfg, "albums/", &[("namesearch", query), ("limit", &limit), ("imagesize", "300")])?;
        let mut out = parse_albums(&json);
        // Albums of the matching songs (e.g. a search for an artist's name).
        let mut ids: Vec<String> = Vec::new();
        for id in songs.iter().filter_map(|s| s.album_id.clone()) {
            if !ids.contains(&id) && !out.iter().any(|a| a.id == id) {
                ids.push(id);
            }
        }
        if !ids.is_empty() {
            let joined = ids.iter().take(ALBUMS).cloned().collect::<Vec<_>>().join("+");
            let json = get(cfg, "albums/", &[("id", &joined), ("limit", &limit), ("imagesize", "300")])?;
            out.extend(parse_albums(&json));
        }
        Ok(out)
    }

    pub fn album_tracks(cfg: &ServerConfig, album: &ServerAlbum) -> Result<Vec<Song>> {
        let mut q = track_query();
        q.push(("id", album.id.clone()));
        let q: Vec<(&str, &str)> = q.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let json = get(cfg, "albums/tracks/", &q)?;
        let first = &json["results"][0];
        Ok(parse_tracks(cfg, Some((album, first)), &first["tracks"]))
    }

    /// Songs from `/tracks` (each with its album) or from `/albums/tracks`
    /// (`album`: the album and its JSON).
    pub(crate) fn parse_tracks(cfg: &ServerConfig, album: Option<(&ServerAlbum, &Value)>, list: &Value) -> Vec<Song> {
        let Some(items) = list.as_array() else { return Vec::new() };
        items
            .iter()
            .filter_map(|it| {
                let id = id_of(&it["id"])?;
                let audio = it["audio"].as_str().filter(|u| !u.is_empty())?.to_string();
                let (album_title, album_artist, year) = match album {
                    Some((a, _)) => (a.title.clone(), a.artist.clone(), a.year),
                    None => (
                        non_empty(&it["album_name"], ""),
                        non_empty(&it["artist_name"], "Unknown Artist"),
                        year_of(&it["releasedate"]),
                    ),
                };
                let artist = match album {
                    Some((_, json)) => non_empty(&it["artist_name"], &non_empty(&json["artist_name"], &album_artist)),
                    None => non_empty(&it["artist_name"], "Unknown Artist"),
                };
                let genre = it["musicinfo"]["tags"]["genres"][0].as_str().unwrap_or_default().to_string();
                let t = Track {
                    path: track_key(cfg, &id),
                    title: non_empty(&it["name"], "Untitled"),
                    artist,
                    album: album_title,
                    album_artist,
                    track_no: num_of(&it["position"]) as u32,
                    disc_no: 0,
                    year,
                    genre,
                    duration_ms: num_of(&it["duration"]) * 1000,
                    stream_url: Some(audio),
                    stream_ext: Some("mp3".into()),
                    // Only when the artist allows downloads (Jamendo then
                    // also fills in the address).
                    download_url: allowed(&it["audiodownload_allowed"])
                        .then(|| it["audiodownload"].as_str().filter(|u| !u.is_empty()).map(str::to_string))
                        .flatten(),
                    ..Default::default()
                };
                let art = it["image"].as_str().or(it["album_image"].as_str()).filter(|u| !u.is_empty()).map(str::to_string);
                Some(Song { track: t, art, album_id: id_of(&it["album_id"]) })
            })
            .collect()
    }
}

pub(crate) mod audius {
    use super::*;

    /// A GET request: with the user's bearer token if there is one,
    /// otherwise naming the app (Audius asks keyless apps to).
    pub fn get(cfg: &ServerConfig, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut req = agent().get(&format!("{AUDIUS_API}{path}")).query("app_name", APP_NAME);
        if !cfg.token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", cfg.token));
        }
        for (k, v) in query {
            req = req.query(k, v);
        }
        let resp = req.call().map_err(|e| match e {
            ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => {
                anyhow!("Audius didn't accept this key — check it on audius.co (Settings → Manage your apps), or leave it empty")
            }
            e => explain(e, "Audius"),
        })?;
        Ok(resp.into_json()?)
    }

    pub fn trending_tracks(cfg: &ServerConfig) -> Result<Vec<Song>> {
        let limit = SONGS.to_string();
        let json = get(cfg, "/tracks/trending", &[("time", "week"), ("limit", &limit)])?;
        Ok(parse_tracks(cfg, None, &json["data"]))
    }

    pub fn trending_albums(cfg: &ServerConfig) -> Result<Vec<ServerAlbum>> {
        let limit = ALBUMS.to_string();
        let json = get(cfg, "/playlists/trending", &[("time", "week"), ("type", "album"), ("limit", &limit)])?;
        Ok(parse_playlists(&json["data"]))
    }

    pub fn search_tracks(cfg: &ServerConfig, query: &str) -> Result<Vec<Song>> {
        let limit = SONGS.to_string();
        let json = get(cfg, "/tracks/search", &[("query", query), ("limit", &limit)])?;
        Ok(parse_tracks(cfg, None, &json["data"]))
    }

    pub fn search_playlists(cfg: &ServerConfig, query: &str) -> Result<Vec<ServerAlbum>> {
        let limit = ALBUMS.to_string();
        let json = get(cfg, "/playlists/search", &[("query", query), ("limit", &limit)])?;
        Ok(parse_playlists(&json["data"]))
    }

    pub fn playlist_tracks(cfg: &ServerConfig, album: &ServerAlbum) -> Result<Vec<Song>> {
        let json = get(cfg, &format!("/playlists/{}/tracks", album.id), &[])?;
        let mut songs = parse_tracks(cfg, Some(album), &json["data"]);
        for (i, s) in songs.iter_mut().enumerate() {
            s.track.track_no = i as u32 + 1;
        }
        Ok(songs)
    }

    /// The artwork address, followed by the same picture on the mirror
    /// nodes, one per line (see `servers::fetch_image`): Audius content
    /// nodes are run by many operators, and some are slow or down.
    pub(crate) fn artwork(v: &Value) -> Option<String> {
        let url = ["480x480", "1000x1000", "150x150"].iter().find_map(|size| v[*size].as_str()).filter(|u| !u.is_empty())?;
        let mut out = vec![url.to_string()];
        // https://host/content/… → the same path on each mirror.
        if let Some(path) = url.split("://").nth(1).and_then(|rest| rest.find('/').map(|i| &rest[i..])) {
            for mirror in v["mirrors"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).take(3) {
                out.push(format!("{}{path}", mirror.trim_end_matches('/')));
            }
        }
        Some(out.join("\n"))
    }

    /// Playlists and albums (Audius albums are playlists marked `is_album`).
    pub(crate) fn parse_playlists(list: &Value) -> Vec<ServerAlbum> {
        let Some(items) = list.as_array() else { return Vec::new() };
        items
            .iter()
            .filter(|it| it["is_private"].as_bool() != Some(true) && it["is_stream_gated"].as_bool() != Some(true))
            .filter_map(|it| {
                Some(ServerAlbum {
                    id: id_of(&it["id"])?,
                    title: non_empty(&it["playlist_name"], "Untitled"),
                    artist: non_empty(&it["user"]["name"], "Unknown Artist"),
                    year: year_of(&it["release_date"]),
                    image_url: artwork(&it["artwork"]),
                })
            })
            .collect()
    }

    pub(crate) fn parse_tracks(cfg: &ServerConfig, album: Option<&ServerAlbum>, list: &Value) -> Vec<Song> {
        let Some(items) = list.as_array() else { return Vec::new() };
        items
            .iter()
            // Songs that only paying fans or token holders may play are left out.
            .filter(|it| it["is_streamable"].as_bool() != Some(false) && it["is_stream_gated"].as_bool() != Some(true))
            .filter_map(|it| {
                let id = id_of(&it["id"])?;
                let artist = non_empty(&it["user"]["name"], "Unknown Artist");
                let t = Track {
                    path: track_key(cfg, &id),
                    title: non_empty(&it["title"], "Untitled"),
                    album: album.map(|a| a.title.clone()).unwrap_or_default(),
                    album_artist: album.map(|a| a.artist.clone()).unwrap_or_else(|| artist.clone()),
                    artist,
                    track_no: 0,
                    disc_no: 0,
                    year: year_of(&it["release_date"]),
                    genre: str_of(&it["genre"]),
                    duration_ms: num_of(&it["duration"]) * 1000,
                    // Resolved when played: it redirects to a signed address that expires.
                    stream_url: Some(format!("{AUDIUS_API}/tracks/{id}/stream?app_name={APP_NAME}")),
                    stream_ext: Some("mp3".into()),
                    // Only songs the artist made downloadable for everyone.
                    download_url: (allowed(&it["is_downloadable"]) && !allowed(&it["is_download_gated"]))
                        .then(|| format!("{AUDIUS_API}/tracks/{id}/download?app_name={APP_NAME}")),
                    ..Default::default()
                };
                Some(Song { track: t, art: artwork(&it["artwork"]), album_id: None })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(kind: ServerKind) -> ServerConfig {
        ServerConfig {
            kind,
            name: kind.label().into(),
            url: if kind == ServerKind::Jamendo { JAMENDO_API.into() } else { AUDIUS_API.into() },
            user: String::new(),
            token: "KEY".into(),
            user_id: String::new(),
            device_id: "dev".into(),
        }
    }

    #[test]
    fn jamendo_errors_are_explained() {
        let bad: Value = serde_json::from_str(
            r#"{"headers":{"status":"failed","code":5,"error_message":"Jamendo Api Invalid Client Id Error: Your credential is not authorized.","warnings":"","results_count":0},"results":[]}"#,
        )
        .unwrap();
        let err = jamendo::check(&bad).unwrap_err().to_string();
        assert!(err.contains("client ID"), "{err}");
        let ok: Value = serde_json::from_str(r#"{"headers":{"status":"success","code":0},"results":[]}"#).unwrap();
        assert!(jamendo::check(&ok).is_ok());
    }

    #[test]
    fn parses_jamendo() {
        let c = cfg(ServerKind::Jamendo);
        let albums: Value = serde_json::from_str(
            r#"{"headers":{"status":"success","code":0},"results":[
                {"id":"104336","name":"Season One","releasedate":"2011-12-29","artist_id":"376782",
                 "artist_name":"WE ARE FM","image":"https://usercontent.jamendo.com/?type=album&id=104336&width=300"}]}"#,
        )
        .unwrap();
        let a = jamendo::parse_albums(&albums);
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].id.as_str(), a[0].title.as_str(), a[0].artist.as_str(), a[0].year), ("104336", "Season One", "WE ARE FM", 2011));

        let album_json: Value = serde_json::from_str(
            r#"{"headers":{"status":"success","code":0},"results":[{"id":"104336","name":"Season One","artist_name":"WE ARE FM",
                "tracks":[{"id":"887202","position":"10","name":"Press Record","duration":"192",
                           "audio":"https://prod-1.storage.jamendo.com/?trackid=887202&format=mp32",
                           "audiodownload":"https://prod-1.storage.jamendo.com/download/track/887202/mp32/","audiodownload_allowed":true},
                          {"id":"887203","position":2,"name":"Two","duration":200,"audio":""},
                          {"id":"887204","position":3,"name":"Stream only","duration":100,
                           "audio":"https://prod-1.storage.jamendo.com/?trackid=887204&format=mp32",
                           "audiodownload":"","audiodownload_allowed":false}]}]}"#,
        )
        .unwrap();
        let first = &album_json["results"][0];
        let t = tracks(jamendo::parse_tracks(&c, Some((&a[0], first)), &first["tracks"]));
        assert_eq!(t.len(), 2, "songs without audio are left out");
        assert_eq!(t[0].download_url.as_deref(), Some("https://prod-1.storage.jamendo.com/download/track/887202/mp32/"));
        assert_eq!(t[1].download_url, None, "the artist doesn't allow downloads");
        assert_eq!(t[0].track_no, 10);
        assert_eq!(t[0].duration_ms, 192_000);
        assert_eq!(t[0].artist, "WE ARE FM");
        assert_eq!(t[0].path, std::path::PathBuf::from("jamendo://api.jamendo.com/v3.0/887202"));
        assert!(crate::servers::owns_track(&c, &t[0].path));
        // Catalog addresses are public: saved and restored unchanged.
        let url = t[0].stream_url.clone().unwrap();
        assert_eq!(crate::servers::stream_ref(&c, &url).as_deref(), Some(url.as_str()));
        assert_eq!(crate::servers::stream_url(&c, &url), url);
    }

    #[test]
    fn parses_audius() {
        let c = cfg(ServerKind::Audius);
        // Shapes from the live API (trimmed).
        let playlists: Value = serde_json::from_str(
            r#"{"data":[{"is_album":true,"is_private":false,"is_stream_gated":false,"playlist_name":"The Hive Paradox",
                "release_date":"2026-11-25T16:53:19Z","id":"BRAO1Zp",
                "artwork":{"150x150":"https://n/150x150.jpg","480x480":"https://n/480x480.jpg","1000x1000":"https://n/1000x1000.jpg"},
                "user":{"name":"Someone","handle":"someone"}},
               {"is_album":false,"is_private":true,"playlist_name":"Hidden","id":"x"}]}"#,
        )
        .unwrap();
        let a = audius::parse_playlists(&playlists["data"]);
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].id.as_str(), a[0].artist.as_str(), a[0].year), ("BRAO1Zp", "Someone", 2026));
        assert_eq!(a[0].image_url.as_deref(), Some("https://n/480x480.jpg"));
        let art: Value = serde_json::from_str(
            r#"{"480x480":"https://node1.example/content/abc/480x480.jpg","mirrors":["https://m1.example","https://m2.example/"]}"#,
        )
        .unwrap();
        assert_eq!(
            audius::artwork(&art).as_deref(),
            Some("https://node1.example/content/abc/480x480.jpg\nhttps://m1.example/content/abc/480x480.jpg\nhttps://m2.example/content/abc/480x480.jpg")
        );

        let data: Value = serde_json::from_str(
            r#"{"data":[{"track_id":1282750420,"genre":"Electronic - Techno","id":"mRqz49r","title":"Drunken Banana",
                "duration":298,"release_date":"2026-11-24T23:13:33.402343Z","is_streamable":true,"is_stream_gated":false,
                "artwork":{"480x480":"https://n/t480.jpg"},"user":{"name":"Fer Bronckers"}},
               {"id":"gated","title":"Fans only","duration":100,"is_streamable":true,"is_stream_gated":true,"user":{"name":"X"}},
               {"id":"dl","title":"Free","duration":100,"is_streamable":true,"is_downloadable":true,"is_download_gated":false,"user":{"name":"Y"}},
               {"id":"dlgated","title":"Follow first","duration":100,"is_streamable":true,"is_downloadable":true,"is_download_gated":true,"user":{"name":"Z"}}]}"#,
        )
        .unwrap();
        let songs = audius::parse_tracks(&c, None, &data["data"]);
        assert_eq!(songs.len(), 3, "gated songs are left out");
        assert_eq!(songs[0].art.as_deref(), Some("https://n/t480.jpg"));
        let t = super::tracks(songs);
        assert_eq!((t[0].title.as_str(), t[0].artist.as_str(), t[0].duration_ms, t[0].year), ("Drunken Banana", "Fer Bronckers", 298_000, 2026));
        assert_eq!(t[0].stream_url.as_deref(), Some("https://api.audius.co/v1/tracks/mRqz49r/stream?app_name=Unitn"));
        assert_eq!(t[0].download_url, None);
        assert_eq!(t[1].download_url.as_deref(), Some("https://api.audius.co/v1/tracks/dl/download?app_name=Unitn"));
        assert_eq!(t[2].download_url, None, "download-gated songs can't be downloaded");
        assert!(ServerKind::Audius.is_catalog() && !ServerKind::Plex.is_catalog());
    }
}
