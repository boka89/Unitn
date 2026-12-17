#!/usr/bin/env bash
# Starts Unitn in a virtual X display with generated sample music and
# captures screenshots of the main pages in dark and light theme.
set -euo pipefail

BIN="$PWD/target/release/unitn"
OUT="$PWD/screenshots"
mkdir -p "$OUT"

# --- sample library -------------------------------------------------------
MUSIC="$HOME/Music"
make_album() { # artist album year color tracks...
  local artist="$1" album="$2" year="$3" color="$4"; shift 4
  local dir="$MUSIC/$artist/$album"; mkdir -p "$dir"
  ffmpeg -loglevel error -y -f lavfi -i "color=c=$color:s=500x500" -frames:v 1 "$dir/cover.jpg"
  local n=1
  for title in "$@"; do
    # Pink noise plus a chord, so the spectrum visualizer has something to show.
    local f=$((110 + n * 27)) d=$((150 + n * 23))
    ffmpeg -loglevel error -y \
      -f lavfi -i "anoisesrc=color=pink:amplitude=0.12:duration=$d" \
      -f lavfi -i "aevalsrc=0.22*sin(2*PI*$f*t)+0.16*sin(2*PI*$f*1.5*t)+0.12*sin(2*PI*$f*2*t)+0.08*sin(2*PI*$f*4.02*t)+0.05*sin(2*PI*$f*8.1*t):s=44100:d=$d" \
      -i "$dir/cover.jpg" \
      -filter_complex "[0:a][1:a]amix=inputs=2:normalize=0[a]" \
      -map "[a]" -map 2:v -c:a libmp3lame -q:a 6 -c:v copy -id3v2_version 3 \
      -metadata title="$title" -metadata artist="$artist" -metadata album="$album" \
      -metadata genre="Ambient" -metadata date="$year" -metadata track="$n" -disposition:v attached_pic "$dir/$(printf %02d $n) $title.mp3"
    n=$((n + 1))
  done
}
make_album "Aurora Lane" "Northern Lights" 2021 "#6a46f5" "Polar Night" "Glass Rivers" "Snowfall Radio" "Midnight Sun"
make_album "The Copper Kites" "Paper Skies" 2019 "#e8663d" "Lift Off" "Cardboard Hearts" "Weather Report"
make_album "Mira Solano" "Café Noir" 2023 "#2a2a2a" "Espresso" "Rue de la Paix" "Late Show"
make_album "Static Bloom" "Neon Gardens" 2022 "#1fb58f" "Photosynthesis" "Chlorophyll" "Night Garden" "Overgrowth"
make_album "Duna Quartet" "Danube Sessions" 2018 "#3d7be8" "Buda" "Pest" "Margaret Island"
make_album "Kalimba Kids" "Sunday Morning" 2024 "#f2c230" "Pancakes" "Garden Hose"
# Duplicates: a remastered FLAC copy on a compilation, and a stray copy in Downloads.
dir="$MUSIC/Aurora Lane/Best Of"; mkdir -p "$dir"
ffmpeg -loglevel error -y -i "$MUSIC/Aurora Lane/Northern Lights/02 Glass Rivers.mp3" -map 0:a -c:a flac \
  -metadata title="Glass Rivers (Remastered)" -metadata artist="Aurora Lane" -metadata album="Best Of" \
  -metadata date=2025 -metadata track=1 "$dir/01 Glass Rivers.flac"
mkdir -p "$MUSIC/Downloads"
cp "$MUSIC/The Copper Kites/Paper Skies/01 Lift Off.mp3" "$MUSIC/Downloads/Lift Off (1).mp3"

# An album without any cover, to exercise the online album art lookup
# (Ghosts I–IV is released under a Creative Commons license).
dir="$MUSIC/Nine Inch Nails/Ghosts I–IV"; mkdir -p "$dir"
ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=330:duration=120" -c:a libmp3lame -q:a 7 \
  -metadata title="1 Ghosts I" -metadata artist="Nine Inch Nails" -metadata album="Ghosts I–IV" \
  -metadata date=2008 -metadata track=1 "$dir/01 Ghosts I.mp3"

# Synced lyrics for the first song, as a .lrc file next to it.
cat > "$MUSIC/Aurora Lane/Northern Lights/01 Polar Night.lrc" <<'LRC'
[ar:Aurora Lane]
[ti:Polar Night]
[00:00.50]Snow is falling on the frozen bay
[00:04.00]Every lantern keeps the dark away while the harbour bells ring out across the frozen water
[00:08.00]Polar night, hold on to me, hold on to me until the very last light of the morning finally comes home
[00:12.00]Northern lights across the sea
[00:16.00]Glass rivers sleeping under ice
[00:20.00]Midnight sun will come, it will come twice
[00:24.00]Polar night, hold on to me
[00:28.00]Northern lights across the sea
[00:32.00]
[00:36.00]Count the stars until the morning
[00:40.00]Count the stars until the morning
LRC

mkdir -p "$HOME/.config"
echo "XDG_MUSIC_DIR=\"$MUSIC\"" > "$HOME/.config/user-dirs.dirs"

# --- run ----------------------------------------------------------------------
SETTINGS="$HOME/.config/unitn/settings.json"
mkdir -p "$(dirname "$SETTINGS")"

shot() { import -window root "$OUT/$1.png"; }
click() { xdotool mousemove "$1" "$2" click 1; sleep "${3:-1.5}"; }

# A stored biography for one sample artist (they're invented, so TheAudioDB
# doesn't know them), so the light run shows the biography on the artist page.
seed_bio() {
  local db="$HOME/.local/share/unitn/library.sqlite3"
  [ -f "$db" ] || return 0
  python3 - "$db" <<'PY'
import json, sqlite3, sys, time
en = ("Aurora Lane is an indie pop project known for shimmering synths and night-drive melodies. "
      "Formed in 2014, the band released two albums before going on a long tour of Northern Europe. ") * 4
de = "Aurora Lane ist ein Indie-Pop-Projekt mit schimmernden Synthesizern. " * 4
info = {"id": "1", "name": "Aurora Lane", "bios": [["EN", en.strip()], ["DE", de.strip()]],
        "thumb": None, "genre": "Indie Pop", "country": "Norway", "formed": "2014"}
c = sqlite3.connect(sys.argv[1])
c.execute("INSERT OR REPLACE INTO artist_info (key, json, fetched) VALUES (?, ?, ?)",
          ("aurora lane", json.dumps(info), int(time.time())))
c.commit()
PY
}

run_theme() { # theme-number name
  seed_bio
  local servers=""
  # Show a friendly server name instead of the CI machine's host name.
  [ -f /tmp/jellyfin.json ] && servers=", \"servers\": [$(jq -c '.name = "Home Jellyfin"' /tmp/jellyfin.json)]"
  # Online catalogs that answered in the catalog check (Audius always).
  [ -s /tmp/catalogs.json ] && servers="$servers, \"catalogs\": $(cat /tmp/catalogs.json)"
  echo "{\"theme\": $1, \"volume\": 0.8, \"glass\": false$servers}" > "$SETTINGS"
  if [ "$2" = dark ]; then
    # This run shows the startup animation.
    UNITN_NO_INTRO= "$BIN" > "$OUT/log-$2.txt" 2>&1 &
  else
    "$BIN" > "$OUT/log-$2.txt" 2>&1 &
  fi
  local pid=$!
  if [ "$2" = dark ]; then
    # The animation has its own fixed-size window, centred on the screen.
    sleep 1.5; shot "$2-intro-1"
    sleep 1.6; shot "$2-intro-2"
    sleep 1.8; shot "$2-intro-3"
    sleep 4
  else
    sleep 8
  fi
  WID=$(xdotool search --onlyvisible --name Unitn | head -1)
  xdotool windowmove "$WID" 0 0 windowsize "$WID" 1280 820
  sleep 2
  shot "$2-albums"
  if [ "$2" = dark ]; then
    click 870 34 1         # Sort: … menu in the header
    shot "$2-sort-menu"
    click 1000 650 1       # close it (empty space)
  fi
  click 120 160 3          # Artists: grid of artist pictures
  shot "$2-artists"
  click 347 170 3          # first artist: their page
  shot "$2-artist"
  if [ "$2" = light ]; then
    click 390 309 2        # biography: Show more
    shot "$2-artist-bio-open"
    xdotool mousemove 357 176; sleep 1   # pointing at the picture
    shot "$2-artist-picture-hover"
  fi
  click 280 34 2           # back arrow: to the Artists grid
  shot "$2-artist-back"
  click 120 117 2          # back to Albums
  click 341 160            # first album card
  shot "$2-album"
  if [ "$2" = dark ]; then
    click 714 257 1        # album "…" menu
    shot "$2-album-menu"
    click 622 436 8        # Fix album info… (searches MusicBrainz)
    shot "$2-album-fix"
    xdotool key Escape; sleep 1
    click 850 660 1        # Cancel, in case Escape did not arrive
  fi
  click 866 254 1          # Cozy song list
  shot "$2-album-cozy"
  click 790 254 1          # back to Comfy
  click 524 257 4          # Play album
  shot "$2-playing"
  click 732 765 1          # repeat all: the music keeps going for the visualizer shots
  click 120 117 2          # Albums: the playing album is marked
  shot "$2-albums-playing"
  xdotool windowfocus "$WID" 2>/dev/null || true
  xdotool key ctrl+shift+m; sleep 2   # mini player
  shot "$2-mini"
  click 241 64 2                      # mini player: lyrics row on
  shot "$2-mini-lyrics"
  click 241 64 1                      # and off again
  xdotool key ctrl+shift+m; sleep 2   # and back to the full window
  shot "$2-after-mini"
  click 45 776 3           # Now Playing (visualizer): the cover on the player bar
  shot "$2-nowplaying"
  xdotool mousemove 900 480; sleep 0.8   # mouse over the visualizer: its buttons appear
  shot "$2-nowplaying-controls"
  sleep 3.2
  shot "$2-nowplaying-idle"  # mouse resting: the buttons are gone again
  xdotool mousemove 1215 326; sleep 0.6
  click 1221 326 3         # full screen button (the buttons fade out when the mouse rests)
  shot "$2-viz-0"
  xdotool mousemove 700 400; sleep 0.6
  shot "$2-viz-controls"   # mouse moved: buttons and hints are back
  for i in 1 2 3; do
    xdotool mousemove 700 420; sleep 0.6
    click 1209 37 0.5      # the › button (next style)
    xdotool mousemove 640 450; sleep 3.2   # rest: buttons fade out
    shot "$2-viz-$i"
  done
  xdotool windowfocus "$WID" 2>/dev/null || true
  xdotool key Right; sleep 2  # arrow key: next style
  shot "$2-viz-4"
  for i in 5 6 7 8; do       # Blocks, Rings, Mountains, Bloom
    xdotool key Right; sleep 2
    shot "$2-viz-$i"
  done
  xdotool key Right; sleep 1  # round to Spectrum again
  xdotool key Escape; sleep 1
  click 1240 40 1          # close button, in case Escape did not arrive
  click 1141 92 2          # Equalizer button on Now Playing
  shot "$2-nowplaying-eq"
  click 359 255 1          # presets menu
  shot "$2-eq-presets"
  click 427 406 1          # Rock
  shot "$2-nowplaying-eq-rock"
  click 297 255 1          # ON/off: back to bypassed
  click 1141 92 1          # close it again
  xdotool key Escape; sleep 1
  click 588 765 2          # previous: the song with a synced .lrc again
  click 1095 92 3          # Lyrics button (synced .lrc next to the song)
  shot "$2-lyrics"
  xdotool mousemove 800 480; sleep 1   # mouse over the lyrics: full-screen button
  shot "$2-lyrics-hover"
  click 1233 92 2          # smaller lyrics / visualizer card
  shot "$2-lyrics-compact"
  xdotool key v; sleep 1   # full screen…
  xdotool key l; sleep 2   # …L: the lyrics instead of the visualizer
  shot "$2-viz-lyrics"
  xdotool key l; sleep 0.5
  xdotool key Escape; sleep 1
  click 1095 92 2          # back to the visualizer (still small)
  shot "$2-nowplaying-compact"
  click 1233 92 1          # and the normal size again
  click 1187 92 1          # Sleep timer menu
  shot "$2-sleep-menu"
  click 1100 210 1         # 30 minutes
  shot "$2-sleep-on"
  click 1187 92 1          # the menu again: Off
  click 1100 390 1
  click 700 50 1           # empty header: closes the menu if it stayed open
  click 120 326 12         # Radio (wait for stations and their logos)
  shot "$2-radio"
  if [ "$2" = dark ]; then
    click 306 137 6        # Country: the list of countries
    shot "$2-radio-countries"
    click 400 275 6        # the country with the most stations
    shot "$2-radio-country"
    click 700 210 10       # play first station
    shot "$2-radio-playing"
    click 45 776 3         # Now Playing: the cover on the player bar
    shot "$2-nowplaying-radio"
    xdotool key v; sleep 3 # full screen radio: station name, soft colours
    shot "$2-viz-radio"
    xdotool key Escape; sleep 1
    click 120 368 2        # Podcasts
    shot "$2-podcasts-empty"
    click 1110 42 1        # search box
    xdotool type --delay 60 "NASA"; sleep 8
    shot "$2-podcasts-search"
    click 1190 140 12      # Subscribe to the first show
    shot "$2-podcasts-subscribed"
    click 1110 42 1
    xdotool key ctrl+a BackSpace; sleep 3
    shot "$2-podcasts"
    click 500 130 8        # open the show
    shot "$2-podcast-show"
    click 600 250 12       # play the newest episode
    shot "$2-podcast-playing"
    click 45 776 3         # Now Playing: the cover on the player bar
    shot "$2-nowplaying-podcast"
    click 274 34 2           # Now Playing's back button: the show again
    shot "$2-nowplaying-back"
    sleep 14                 # progress is saved every 15 s
    click 120 368 2          # Podcasts: your shows (the menu always opens them)
    click 500 130 3          # the show again: progress bar and "… left"
    shot "$2-podcast-progress"
    click 120 531 1          # somewhere else (the server), then play the episode again
    click 120 368 2
    click 500 130 3
    click 600 250 10         # same episode: continues where it was
    shot "$2-podcast-resume"
    click 1211 296 4         # download the second episode
    shot "$2-podcast-downloading"
    sleep 45
    shot "$2-podcast-downloaded"
    click 600 296 8          # play it: from the downloaded file
    shot "$2-podcast-offline"
    grep -i "podcasts: download" "$HOME/.local/share/unitn/unitn.log" || true
    click 198 697 2          # Settings, then its Podcasts category
    click 120 $((171 + 42 * 6)) 2
    shot "$2-settings-downloads"
    click 120 95 2           # Back
  fi
  click 120 201            # Songs
  shot "$2-songs"
  xdotool mousemove 775 34; sleep 1   # Songs: the duplicates button (its name shows)
  shot "$2-songs-dup-button"
  click 775 34 3           # duplicates: the same songs on this computer and on Jellyfin
  shot "$2-duplicates"
  if [ "$2" = light ]; then
    click 613 117 2        # In Songs, show each song: Once
    click 120 201 2        # Songs: the extra copies are gone
    shot "$2-songs-once"
    click 775 34 2; click 475 117 2   # back to every copy
  fi
  click 120 242 2          # Statistics
  shot "$2-statistics"
  click 1110 34 1          # search box: suggestions under it
  xdotool type --delay 60 "north"; sleep 2
  shot "$2-search"
  xdotool key ctrl+a BackSpace; sleep 1
  xdotool key Escape; sleep 1
  click 200 697            # Settings (gear next to the theme switch)
  shot "$2-settings"       # Appearance; the sidebar lists the categories
  # Each category in the settings sidebar, one at a time.
  i=0
  for name in appearance playback general folders servers online podcasts downloads duplicates shortcuts about; do
    click 120 $((171 + 42 * i)) 2
    shot "$2-settings-$name"
    i=$((i + 1))
  done
  # Accent colours: Teal and Pink in Settings, Teal on the page before it,
  # then back to Indigo (the default) for the rest.
  click 120 171 1          # Appearance
  click 583 187 1          # Teal
  shot "$2-accent-teal-settings"
  click 787 187 1          # Pink
  shot "$2-accent-pink-settings"
  click 583 187 1          # Teal again
  click 120 95 2           # Back, in Teal
  shot "$2-accent-teal"
  click 200 697 2          # Settings again: Indigo
  click 120 171 1
  click 481 187 1
  click 120 95 2           # Back: the normal sidebar returns
  shot "$2-settings-back"
  click 216 37 2           # collapse the sidebar to icons
  xdotool mousemove 38 181; sleep 1   # resting on an icon: its name
  shot "$2-sidebar-collapsed"
  click 38 84 2            # and open it again
  if [ -f /tmp/jellyfin.json ]; then
    click 120 531 6        # the Jellyfin server in the sidebar
    shot "$2-server"
    click 341 206 4        # first album on the server
    shot "$2-server-album"
    if [ "$2" = dark ]; then
      click 714 257 1      # album "…" menu: Download album
      shot "$2-server-album-menu"
      click 622 369 12     # Download album, then wait for it
      shot "$2-server-album-downloaded"
    fi
    click 524 257 4        # play it
    if [ "$2" = dark ]; then
      click 120 454 3      # Downloads: albums (the default view)
      shot "$2-downloads"
      click 392 248 2      # Artists
      shot "$2-downloads-artists"
      click 462 248 2      # Songs
      shot "$2-downloads-songs"
      click 316 248 2      # Albums, then open the first album
      click 380 370 2
      shot "$2-downloads-album"
    fi
    click 120 531 3        # back to the server: the album is marked
    shot "$2-server-playing"
  fi
  if [ -s /tmp/catalogs.json ]; then
    shot "$2-sidebar-online"
    # The last ONLINE entry in the sidebar (Audius); the first is at y=564.
    n=$(jq length /tmp/catalogs.json)
    click 120 $((564 + 42 * n)) 25   # Audius: the week's songs and albums, then their covers
    shot "$2-catalog"
    click 341 252 10       # the first card: popular songs this week
    shot "$2-catalog-songs"
    click 524 257 6        # play them
    click 120 $((564 + 42 * n)) 4
    click 600 83 1         # the search field
    xdotool type --delay 40 "ambient"; xdotool key Return; sleep 20
    shot "$2-catalog-search"
  fi
  if [ "$2" = dark ]; then
    # Try to make the window tiny: it must stay at the minimum size, with
    # the now playing bar visible.
    xdotool windowsize "$WID" 480 360
    sleep 3
    shot "$2-small-window"
    xdotool getwindowgeometry "$WID" | tee "$OUT/small-window.txt"
  fi
  kill "$pid" || true
  wait "$pid" 2>/dev/null || true
}

# Virtual sound card so playback can be exercised.
pulseaudio -D --exit-idle-time=-1 --system=false || true
sleep 1
pactl load-module module-null-sink sink_name=null || true
pactl set-default-sink null || true

# Crossfade on the real (null) sound device: two 14 s tones, 4 s overlap.
ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=330:duration=14" -ac 2 /tmp/cf-a.wav
ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=550:duration=14" -ac 2 /tmp/cf-b.wav
cargo run --release -q -p unitn-core --example crossfade_check -- /tmp/cf-a.wav /tmp/cf-b.wav 4 \
  | tee "$OUT/crossfade.txt" || true

# The sound device goes away mid-song and comes back (like a phone call or a
# Bluetooth headset dropping out): playback must go on by itself.
ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=440:duration=30" -ac 2 /tmp/recover.wav
cargo run --release -q -p unitn-core --example output_recovery_check -- /tmp/recover.wav \
  "pulseaudio -k; sleep 3; pulseaudio -D --exit-idle-time=-1 --system=false; sleep 1; pactl load-module module-null-sink sink_name=null >/dev/null; pactl set-default-sink null" \
  | tee "$OUT/output-recovery.txt" || true
pactl info >/dev/null 2>&1 || { pulseaudio -D --exit-idle-time=-1 --system=false; sleep 1; pactl load-module module-null-sink sink_name=null; pactl set-default-sink null; }

# "Sign in with Plex": create a real sign-in request and capture plex.tv's page for it.
if cargo run --release -q -p unitn-core --example plex_pin_check -- /tmp/plex-auth-url.txt | tee "$OUT/plex-pin.txt"; then
  for chrome in google-chrome google-chrome-stable chromium chromium-browser; do
    if command -v "$chrome" >/dev/null; then
      timeout 60 "$chrome" --headless=new --no-sandbox --disable-gpu --hide-scrollbars --window-size=1280,900 \
        --virtual-time-budget=15000 --screenshot="$OUT/plex-signin-page.png" "$(cat /tmp/plex-auth-url.txt)" 2>/dev/null || true
      break
    fi
  done
fi

export DISPLAY=:99
Xvfb :99 -screen 0 1280x820x24 &
XVFB=$!
sleep 2
run_theme 2 dark
run_theme 1 light
kill $XVFB || true
ls -la "$OUT"
