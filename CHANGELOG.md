# Changelog

Older versions: see the [changelog on the website](https://unitn.bokors.net/changelog/).

## 1.3.0 — 2026-12-17

- **Music goes on after a phone call or a lost Bluetooth headset.** When a call, a Bluetooth
  headset dropping out or an unplugged USB sound card took the audio away, Unitn stayed silent
  until it was closed and opened again. Now it opens the sound output again by itself, on the
  speaker or headphones in use, and continues from the same moment (Android, Windows, macOS,
  Linux). On Android it also plays on by itself when the call ends, like other music apps;
  when the headset disconnects it pauses, and **Play** continues on the phone's speaker.

## 1.2.2 — 2026-12-09

- **Downloads are saved in your Music folder**, under readable names:
  `Music/Unitn/Artist/Album/01 Title.flac` (Android, Windows, macOS, Linux). Other music apps
  see them, and the library finds them. Songs downloaded before stay where they were and still
  play. Android 9 and older ask for permission to save files; if saving there fails, the song is
  kept in the app's own folder as before.
- **Show music from** (phone ⋮ menu, and the source chips) also lists the online catalogs you
  turned on (Jamendo, Audius), after the servers: Songs, Albums and Artists then show what's
  popular there, and the search searches that catalog.
- **Podcasts**:
  - The Podcasts menu button always opens your shows, never an old search or an open show.
    Coming back to Podcasts with search results also brings back the search box.
  - Tapping a show in the search results opens its episodes **without subscribing**. Only the
    Subscribe button subscribes; in the results it reads Subscribed, and tapping it again
    unsubscribes. An open show has a Subscribe / Unsubscribe button and stays open either way.
  - Scrolling the list of shows quickly no longer hangs the app: the list uses small copies of
    the covers instead of full-size pictures, and refreshing feeds at start no longer rebuilds it.

## 1.2.1 — Android test build

- **Downloaded songs show in your music.** Songs downloaded from a music server or an online
  catalog now also appear under **Phone** (and **All**) in Songs, Albums and Artists, and play
  from the downloaded file. Before, they were only on the Downloads page. (They are kept in the
  app's own storage, so other music apps on the phone don't see them.)

## 1.2.0 — 2026-12-08

Collects the Android test builds 1.1.1 to 1.1.3 below.

### 1.1.3 — Android test build

- **Equalizer** (phone): with 10 bands on a narrow phone the sliders get a little narrower, so
  no sliver of a slider shows at the edge (or on the curve page). Faint level lines run behind
  the sliders at 0, ±3, ±6, ±9 and ±12 dB (0 dB a little brighter). Reset is an icon, so the
  title row fits.
- **Podcast playlists also on Windows, macOS and Linux**: the playlist button next to each
  episode saves it to a podcast playlist; the sidebar shows them with their own icon. Dragging
  episodes onto a music playlist (or songs onto a podcast playlist) is refused; dropped on **+**
  they make a new podcast playlist.

### 1.1.2 — Android test build

On a phone:

- **Equalizer**: opening it hides the song's details, so it fits the screen. It shows **8
  bands** by default (62 Hz … 8 kHz; 31 Hz and 16 kHz follow their neighbours), or all 10 with
  the **8 BANDS / 10 BANDS** button. The sliders fill the panel; **swipe sideways** for the
  response curve. The master (preamp) is a horizontal slider under the bands.
- **A podcast's page** has a compact header, as tall as the show's cover (now the same size as
  in the list of shows). **▾** drops down the whole summary.
- **Podcast playlists**: the playlist button next to every episode (or a long press on it)
  saves it to a podcast playlist, such as a new **Listen Later**. Podcast playlists have their
  own icon and take episodes only; music playlists take no episodes. Episodes played from one
  continue where they were left. Playlists that held only episodes become podcast playlists.
- **Long press** a song, an album or an artist (Songs, Albums, Artists, an album's songs,
  playlists) for its menu: Play next, Add to queue, add to a playlist… On Songs, **Select**
  in that menu starts picking several songs (a long press then picks, as before).
- **Swiping left or right on Now Playing** slides the title and artist out and the next or
  previous song's in; the cover slides inside its frame at the same time (it stays when the
  album doesn't change). A swipe to the right always goes to the previous song.

### 1.1.1 — Android test build

On a phone:

- **Albums and Artists have three views**: large covers (two a row, as before), medium covers
  (three a row) and a list with a small cover next to the title and artist. The button next to
  the sort order switches; each page remembers its choice.
- **A new menu at the bottom**: two slim rows of icons, Artist, Album, Radio, Podcasts and Q
  (the queue), Playlists, Statistics, Settings, four on each side of a raised **Search** button
  (a magnifying glass in the accent colour). Search opens the songs with the search box; on
  Radio and Podcasts it searches stations and podcasts. The Song / Album / Artist / Q /
  Playlist chips, the All / Phone / server row and the Player / Queue / Playlists / Sources
  chips on Now Playing are gone; the page title says where you are.
- **⋮** at the top of Songs, Albums and Artists chooses which music they show: All, Phone or
  one of your servers, and **Browse sources…** opens the folders, servers, online music and
  downloads.
- **Swiping the player down** (or Back) returns to the screen it was opened from.
- **The visualizer** has small arrows in its top corners that change the style (its name shows
  for 5 seconds after a tap), and tall, narrow arrows at its sides for the next / previous song
  swipe; the one on the side you swipe to lights up.
- **Full screen** also changes the song with a swipe left or right.
- The visualizer's style name was wrong for Blocks, Rings, Mountains and Bloom.

## 1.1.0 — 2026-12-06

- **Accent colours**: Settings → Appearance → **Accent colour** offers 13 colours (Indigo, the
  default, Blue, Sky, Teal, Green, Lime, Amber, Orange, Red, Pink, Magenta, Purple, Graphite), each
  tuned for the light and the dark theme. Buttons, highlights, the visualizer and the equalizer
  all follow it.
- **Four new visualizer effects**: **Blocks** (LED-style segments), **Rings** (circles around the
  cover that swell with the bass, mids and highs), **Mountains** (a mirrored landscape) and
  **Bloom** (a flower around the cover). Nine in all; ← → or the ‹ › buttons switch.
- **The equalizer matches**: its sliders, curve, display and On light use the accent colour
  instead of their own green-to-red, and its close button shows a proper ✕ on every system
  (it was an empty square on some).
- **Downloads** has three views: **Albums** (the default), **Artists** and **Songs**. An album or
  artist opens with its downloaded songs; Back returns to Downloads.

## 1.0.2 — 2026-12-06

- **Downloads keep their covers**: a downloaded song's cover is saved with it (one picture per
  album), so it shows on the Downloads page, in the player and in Now Playing, also offline.
  Jamendo and Audius songs get their online cover; server songs their album's cover.
- The **Downloads page** shows each song's cover next to it.
- Songs downloaded with 1.0.0 or 1.0.1 get their covers the next time you open Downloads
  (online songs need the internet once for that).

## 1.0.1 — 2026-12-06

- **Downloads page**: a new **Downloads** entry in the sidebar (on phones under Sources) lists
  every downloaded song, newest first — also Jamendo and Audius songs, which aren't in your
  library. **Play**, **Shuffle** and **Delete all**; each song's **…** menu can delete its download.
  Everything on it plays without the internet.

## 1.0.0 — 2026-12-05

- **Downloads for listening offline**: **Download** in a song's **…** menu, or **Download album**
  in an album's **…** menu. Songs from your Jellyfin, Plex and Navidrome / Subsonic servers
  download as their original files; Jamendo and Audius songs only when the artist allows
  downloads. Downloaded songs show a tick next to their length and play without the internet
  (or with the server switched off). **Delete download** and **Stop downloading** are in the same
  menu.
- **Settings → Downloads**: how many songs are downloaded and how much space they take, and
  **Delete all downloads**.
- **Now Playing's back button** returns to where the music playing now was started: its album
  (also a server or online album), its playlist, the Songs page, or the Radio page for a station,
  instead of the last page you looked at.

## 0.9.2 — 2026-12-05

- **Sleep timer**: the moon button on Now Playing (on a phone: **Sleep**) stops playback after
  15, 30 or 45 minutes, 1 hour, 1½ hours or 2 hours, or **at the end of this song**. The music
  fades out over the last seconds; Now Playing shows how long is left, and **Off** cancels it.
- **Radio station logos**: stations show their logo (where they have one) in the station list,
  on Now Playing and on the player bar.
- **Service badges**: Jellyfin, Plex, Navidrome / Subsonic, Jamendo and Audius each have their
  own coloured badge in the sidebar, under Sources and in Settings.
- **Now Playing** has a back button that returns to the page you came from,
  and says **Podcast** when an episode is playing.
- **Equalizer**: four more presets: Acoustic, Dance, Hip-Hop and Techno.
- **Online music**: whether a key works (or why not) now shows right under the service, in red
  when something went wrong, for example when Jamendo's **Turn on** is clicked without a client ID.

## 0.9.1 — 2026-12-05

- Settings has its own sidebar: the main menu makes way for the settings categories (Appearance, Playback, General, Music folders, Music servers, Online music, Podcasts, Duplicate songs, Keyboard shortcuts, About), and the chosen one is shown. Back returns to where you were. Phones keep the single scrolling list.
- Fixed: the "Get a free key" and "Get a key" buttons for Jamendo and Audius did nothing; they now open the services' key pages in your browser.

## 0.9.0 — 2026-12-05

**Online music**: free, full-length songs from two open catalogs, **Jamendo** and **Audius**,
each with your own key, so you use them under your own account.

- **Settings → Online music**: turn on **Jamendo** with your own free client ID (sign up at
  devportal.jamendo.com, create an app, paste its Client ID) and **Audius** with or without
  your own key (a key from audius.co → Settings → Manage your apps gives you higher limits).
  Unitn checks a key before it saves it, and **Turn off** forgets it.
- Both appear in the sidebar under **Online** (on a phone: in Sources). Each opens on the
  **popular songs of the week** and the week's popular albums; the **search field** finds
  albums (and, on Audius, playlists) and the matching songs.
- Their albums open like any other: play, shuffle, queue, "play next", like, and add the songs
  to your playlists. Songs stream in full and seek like your own music.
- Jamendo's music is published under **Creative Commons** licences by independent artists;
  Audius is an open platform where artists publish their own music. Songs that are only for
  paying fans are left out.
- Online music is never copied into your library: it doesn't show up in Albums, Songs,
  search or the duplicate finder.

## 0.8.5 — 2026-12-01

- **Podcast downloads**: the arrow next to an episode downloads it; it then plays from your
  computer or phone, without the internet (handy on a plane or on the train). While it
  downloads, the button shows how far it got (click to stop); a downloaded episode shows a tick
  and "Downloaded" (click the tick to delete the download).
- **Settings → Podcast downloads**: how many episodes are downloaded and how much space they
  take, **Delete all downloads**, and whether to keep an episode's download or delete it once
  you've played it.

## 0.8.1 — 2026-12-01

- **Collapsed sidebar**: bigger icons (24 px instead of 20 px) and a little wider; on macOS wide
  enough for the window buttons (close, minimise, zoom) at the top left to fit inside it.
- **Collapsed sidebar in tall windows**: the logo and the open-sidebar button stay at the top
  instead of drifting towards the middle (all systems).
- **About** (Settings): links to the official GitHub repository (source code, releases and
  issues) and the website.

## 0.8.0 — 2026-11-30

Two new features suggested by **@jo-el414** (#53, #54). Thanks!

- **Collapsible sidebar** (#54): the button at the top of the sidebar shrinks it to its icons;
  resting the mouse on one shows its name. The button at the top opens it again. Remembered.
  In a narrow window the sidebar collapses by itself.
- **Duplicate songs** (#53): the new button next to Sort on the Songs page (or Settings →
  Duplicate songs → Find duplicates) lists the songs that are in your library more than once:
  the same title by the same artist and about as long, whatever the album, the format or where
  it is (a folder or a music server). "Remastered", "Bonus track" and the like are ignored;
  live versions and remixes are other songs. Each copy shows its format, bitrate, album, length
  and place, and the **best copy** (lossless first, then the highest bitrate, then a file on
  this computer) is marked. Play any copy, or **Show in folder** to delete the ones you don't
  want (Unitn never deletes files). **In Songs, show each song: Once** hides the extra copies
  from the Songs page.

## 0.7.7 — 2026-11-29

Follow-ups from **@jo-el414** (#49). Thanks!

- **The smaller lyrics / visualizer card sits at the bottom** of Now Playing, with the artist
  photo above it, like two parts of one screen.
- **Lyrics to full screen in one click**: point at the lyrics on Now Playing and a full-screen
  button appears at the top right; it opens full screen with the karaoke lyrics. (The
  visualizer's full-screen button still opens the visualizer.)
- **Long lyric lines fit**: a line too long for the width is drawn a little smaller instead
  of losing its last words to "…" (in full screen and on Now Playing).

## 0.7.6 — 2026-11-29

Now Playing and full screen, from **@jo-el414**'s suggestions (#49, #50, #51). Thanks!

- **Artist photos keep their heads**: behind Now Playing and in full screen, photos are now cut
  at the bottom instead of the top.
- **Now Playing buttons are icons**: Like, Lyrics and Equalizer (and the new size button) show
  only their icon; the name appears when the mouse rests on one.
- **Smaller lyrics / visualizer card** (optional): the new button next to Equalizer makes the
  card as short as when the equalizer is open, leaving more room for the artist photo. Click it
  again for the normal size. Remembered.
- **Lyrics in full screen**: the lyrics button at the top (or the **L** key) shows the lyrics
  big, karaoke-like, instead of the visualizer. Remembered.
- **Fixed**: in full screen, the line under the song title (artist and album, or the station)
  wasn't visible. It is now.
- **Radio in full screen**: "● LIVE RADIO" above the title and the station name under it, and,
  like everything without an artist photo, a soft background in Unitn's colours instead of
  black (also on Now Playing).

## 0.7.5 — 2026-11-28

The artist page, polished after **@jo-el414**'s testing (#43). Thanks!

- **Easier to read**: the biography is bigger (15 px instead of 13 px) with more room around it.
- **Show more / Show less** is now a button next to a "Biography" title above the text, so it
  stays in the same place: closing the biography no longer moves an album under the mouse
  (before, a second click could open an album). Clicking the short text opens it too.
- **Your own artist picture**: point at the artist's picture and click **Change picture…** to
  use a JPEG or PNG from your computer. It's kept in Unitn's artists folder and wins over an
  `artist.jpg` next to the music and over downloaded photos.

## 0.7.4 — 2026-11-26

From **@jo-el414**'s suggestions (#43, #46). Thanks!

- **Artist biographies**: an artist's page shows the first lines of their biography from
  TheAudioDB with **Show more / Show less**; when open, the other languages it's written in can
  be picked (remembered for every artist). It's shown in your computer's language when there is
  one, else English. Names are matched without minding accents (via MusicBrainz, so "Celine Dion"
  finds "Céline Dion"), and "A & B" or "A feat. B" falls back to A. Genre and country appear
  next to the album count. Looked up once per artist and kept; Settings → General → Artist
  biographies turns it off.
- **Artist photos**: missing ones now come from TheAudioDB first (square, about 700 px), then
  Wikimedia Commons as before.
- **Settings → General** (new):
  - **Open Unitn when I log in** (Windows, macOS, Linux)
  - **Keep the computer awake while playing** (the screen can still turn off)
  - **Play a song with**: single click (as before) or double click (one click picks the row)
  - **Scroll long titles**: long song and artist names on the player bar, the mini player and
    Now Playing scroll slowly to the end and back instead of being cut off (on by default)

## 0.7.3 — 2026-11-25

A real artist page, from **@jo-el414**'s ideas (#43). Thanks!

- **Artist page**: opening an artist now shows a header like an album's: the artist's picture as
  a square (so the whole photo shows), their name, how many albums and songs, and **Play** and
  **Shuffle** buttons for all their songs. Their albums are below.
- **Fixed**: the back arrow (and Escape) on an artist's page went to all albums; it now goes
  back to the Artists page. The sidebar highlights Artists while an artist's page is open.

## 0.7.2 — 2026-11-25

Fixes and a better search, from **@jo-el414**'s testing of 0.7.0/0.7.1 (#40–#42). Thanks!

- **Search suggestions** (#42): on the desktop, typing in the search box no longer jumps to the
  Songs page. A list opens under the box with matching artists, albums and songs: click an
  artist to see their albums, an album to open it, or a song to play it. "Show all songs" (or
  Enter) shows every matching song on the Songs page as before. The page you're on is still
  filtered while you type.
- **Artists page** (#41): while artist pictures load, the circles stay plain instead of
  flashing purple with the artist's initial, and the pictures fade in.
- **Statistics** (#40): every row of the top lists has the same full-width background; a thin
  bar along the bottom shows how its plays compare with the most played.

## 0.7.1 — 2026-11-25

One version for the desktop and Android: the Android app (still experimental) now has
everything up to 0.7.0, and the desktop gets the server library and the Plex improvements made
for Android.

### New

- **Your servers' music in the library**: the albums and songs of your Jellyfin, Plex and
  Navidrome servers are saved and appear in Albums, Artists and Songs next to your own music
  (a small label on the cover says which server). The search box finds them without asking the
  servers each time, and their covers load as you scroll.
- **Plex**: the Add server dialog lists the Plex servers it finds on your home network. With an
  address, Unitn first tries to connect without signing in (works when your Plex server allows
  your network). `*.plex.direct` addresses work even where the router blocks their DNS, an error
  names the server that can't be reached, and the browser sign-in keeps waiting through short
  network drops.
- **Android (experimental)**, now the same version as the desktop: sorting, the Artists grid,
  Statistics (Settings → Statistics), radio browsing by country, language, tag, format and
  bitrate, "Continue where I left off", reordering playlist songs (song menu → Move to top /
  bottom), the album's genre, the lower memory use of 0.6.6–0.6.7, and the album cover in the
  notification and on the lock screen.

### Not on Android

The mini player, drag and drop, keyboard shortcuts, window transparency, and saving lyrics into
files or songs (Android apps can't change music files; lyrics found online still show).

## 0.7.0 — 2026-11-25

Four new features requested by **@jo-el414** (#33–#36). Thanks!

### New

- **Continue where you left off** (#33): when Unitn opens, the queue, the song and where you
  were in it come back, ready to play. Settings → "Continue where I left off" turns it off.
- **Save lyrics found online** (#34): when lyrics come from LRCLIB, "Save as file" (a `.lrc` or
  `.txt` next to the song) and "Save in song" (the song's lyrics tag) buttons appear in the
  lyrics panel. Settings → "Save lyrics found online" can do it automatically: as a file, in the
  song, or both. Only for songs on your computer.
- **Browse radio** (#35): Country, Language, Tag, Format and Bitrate buttons open a searchable
  list from Radio Browser, sorted by how many stations each has. They combine with the genre
  chips, Favorites and the search box. They replace the Hungary chip.
- **Statistics** (#36): a new page in the sidebar with plays, listening time, top artist and
  genre, the top 10 songs, artists, albums and genres (last 30 days or all time), a chart of
  listening time per day, and your library's songs, albums, artists, genres and total length.
  A song counts once you've listened to 30 seconds of it (half, for songs under a minute);
  skipping ahead doesn't count as listening. Radio and podcasts aren't counted. The history
  starts with this version.

## 0.6.7 — 2026-11-24

More memory work from **@jo-el414**'s testing (#30). Thanks!

### Fixed

- **Memory no longer depends on the size of your library.** The Albums and Artists grids keep
  only the pictures on screen (plus a screen's worth above and below) in memory; scrolling
  loads and frees them, and leaving a page frees its grid. Before, every album cover in the
  library was in memory all the time, and visiting the Artists page added every artist.
- **Thumbnail folder**: album covers and artist photos, your own `artist.jpg` files included,
  are saved once as small 320 px copies in a `thumbs` folder in Unitn's data folder. The grids
  read those instead of decoding the full-size images every time.
- Only the last three full-size images (Now Playing cover, artist photo) are kept, instead of
  six.

Measured with a 4000-song, 200-album, 160-artist test library (Linux):

| | 0.6.6 | 0.6.7 |
|---|---|---|
| Playing on Now Playing with lyrics | 308 MB | 231 MB |
| Artists → artist → album → Now Playing | 379 MB | 261 MB |
| After 60 songs on shuffle | 452 MB | 305 MB |

The mini player doesn't leak: switching it on and off 30 times adds about 4 MB.

## 0.6.6 — 2026-11-24

From **@jo-el414**'s testing of 0.6.5 (#30). Thanks!

### New

- **Setting: "Ignore The, A and An when sorting"** (Settings, on by default). Turn it off to
  sort names exactly as written, so *The Beatles* comes under T.

### Fixed

- **Memory use**: 0.6.5 decoded a picture for every artist at startup, even when the Artists
  page was never opened, and kept every artist photo shown behind Now Playing in memory at
  full size. Now artist pictures are only in memory while the Artists page is shown, list
  thumbnails are smaller (320 px), and big photos are shrunk to screen size with only the last
  few kept. With a 4000-song test library, startup memory went from 420 MB (0.6.5) to 270 MB,
  lower than 0.6.1's 314 MB.
- CI checks memory on every build with a 4000-song test library, so a jump like this doesn't
  go unnoticed again.

## 0.6.5 — 2026-11-22

Everything from **@jo-el414**'s latest round of testing and ideas (#24–#28). Thanks!

### New

- **Sorting** on the Albums, Artists and Songs pages: a **Sort** button in the header opens the
  orders, the arrow next to it flips the direction, and the choice is remembered. (#25)
  - Albums: Artist (each artist's albums oldest to newest), Title, Year (newest first),
    Recently added.
  - Artists: Name, Most albums, Most songs, Recently added.
  - Songs: Artist, Title, Album, Year, Length, Genre, Recently added.
  - Names ignore a leading "The", "A" or "An" (The Beatles under B); albums and songs
    without a year or genre stay at the end.
  - Unitn now remembers when each song was added to the library. Songs already in it use
    their file's date.
- **Artists page redesign**: a grid of round artist pictures with the number of albums and
  songs. The picture is your own `artist.jpg`, else a downloaded photo, else one of the
  artist's album covers. Missing photos are downloaded slowly in the background (when album
  art downloads are on) and appear as they arrive. (#27)
- **Lyrics in the mini player**: the lyrics button shows a row with the line being sung. (#28)

### Fixed

- **Windows media overlay**: shows the name "Unitn" now. The installer's shortcuts carry an
  app ID that the app itself never claimed, so Windows couldn't tell which app was playing.
  (#24)
- **Mini player position**: the mini player comes back where you left it and at its width,
  also after restarting; if Unitn was closed as the mini player, it starts as one. The full
  window's position is remembered too. A window on a monitor that's gone is moved back onto
  the screen. (#24)
- **Albums page**: the album covers grow to fill each row, so there's no empty strip on the
  right. (#26)

## 0.6.1 — 2026-11-21

Two features asked for by **@jo-el414** (#19, #21). Thanks!

### New

- **Mini player**: the new button on the player bar (or **⌘/Ctrl+Shift+M**) shrinks Unitn to a
  small window with the cover, song, previous / play / next, like, seek bar and volume (mute
  and mouse wheel work there too). It stays on top of other windows; the pin button turns that
  off. The expand button, a double-click on the cover or the shortcut bring the full window back
  at its previous size. (#19)
- **Reorder playlist songs**: drag the handle at the start of a song to move it, like in the
  Queue. For long playlists the song menu has **Move to top** and **Move to bottom**. Works for
  every playlist, also with songs from servers and podcast episodes. (#21)

## 0.5.17 — 2026-11-21

More from **@jo-el414**: thanks for testing 0.5.16 and the new ideas (#14, #16, #19, #20).

### New

- **Genre on the album page**, after the year (from the songs' genre tags; for albums mixing
  genres, the two most common). Local music for now. (#20)
- **Artist photos folder**: downloaded artist photos are saved in an `artists` folder next to
  `covers` in Unitn's data folder, named after the artist (`Daft Punk.jpg`). Photos from
  earlier versions are moved there the next time the artist plays. (#16)
- **Windows media overlay** (volume keys / Bluetooth headset): shows the album cover and the
  name "Unitn". The cover also appears in the macOS Now Playing widget and Linux media
  controls. (#19)

### Fixed

- Windows: the vertical scrollbar no longer covers the right end of list rows (the highlight of
  the playing song, the stripes and the "…" buttons) in any list, also when it widens on hover.
  The 0.5.16 fix only handled a horizontal scrollbar. (#14)

## 0.5.16 — 2026-11-21

Thanks to **@jo-el414** for the bug reports and ideas (#14–#17).

### New

- **Mute button**: click the speaker next to the volume bar to mute, click again to get the
  previous volume back. Or press **M**. (#15)
- **Mouse-wheel volume**: scroll over the volume bar (or the speaker) to change the volume. (#15)
- **Lyrics subfolder**: lyrics can be kept in a `Lyrics` (or `lyrics`) subfolder of the album
  folder, named like the song files, so the album folder stays tidy. (#17)
- **`.txt` lyrics**: plain-text lyrics files work too, next to the song or in the subfolder.
  Files saved by older Windows apps (Windows-1252) or Notepad's "Unicode" (UTF-16) are read
  correctly. (#17)
- **Your own artist photos**: an `artist.jpg` (or `.jpeg`, `.png`, `.webp`) in the album folder
  or the artist folder above it is shown behind Now Playing instead of a downloaded photo, and
  nothing is downloaded for that artist. (#16)
- **Drag and drop** onto a playlist or the Queue in the sidebar: songs, albums, artists, podcast
  shows and episodes. Drop on the playlists "+" to make a new playlist from them. Podcast
  episodes can now be in playlists.
- **Like** button (heart) on the player bar, level with the play controls; greyed out when
  nothing likeable is playing.

### Fixed

- Windows: a horizontal scrollbar could appear over the last row of the Albums, album and
  Songs lists (seen at 125 % / 150 % display scaling). Lists now only scroll vertically, and
  the album grid leaves room for the vertical scrollbar. (#14)
- Lyrics: lines scrolling past the top of the lyrics panel no longer run over its border. (#14)
- Faster startup with big libraries: album covers are shrunk and loaded in the background
  instead of holding up the window, and a "Syncing library…" pill shows while the folder scan
  runs.
- A library scan no longer blocks likes and playlist changes ("database is locked").
- The sidebar no longer has a separate "Now Playing" entry.
