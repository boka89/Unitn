#!/usr/bin/env bash
# Runs inside a booted Android emulator (CI): installs the APK and checks
#   - local songs: found in the Music folder and played,
#   - background playback: the music goes on (and moves to the next song)
#     after Home is pressed, with the notification and media buttons working,
#   - internet radio, and the hand-over to the browser (Plex sign-in),
# and saves phone- and tablet-sized screenshots plus the app's log to
# android-screenshots/. Read the "RESULT …" lines.
set -uo pipefail

APK=$(ls dist/android/Unitn_*_android.apk | head -1)
OUT="$PWD/android-screenshots"
SONGS=${SONGS:-test-songs}
STREAM=${STREAM:-https://oxygenmusic.hu:8443/oxygenmusic}
APP=net.bokors.unitn
ACTIVITY=$APP/.MainActivity
mkdir -p "$OUT"
FAILED=0

shot() { adb exec-out screencap -p > "$OUT/$1.png" && echo "screenshot: $1.png"; }
applog() { adb logcat -d -s unitn:V 2>/dev/null; }
count() { applog | grep -c "$1"; }
ok() { echo "RESULT android $1: OK"; }
fail() { echo "RESULT android $1: FAILED"; FAILED=1; }
check() { if "${@:2}" >/dev/null 2>&1; then ok "$1"; else fail "$1"; fi; }
logged() { applog | grep -q "$1"; }
wait_for() { # pattern, at least N times, timeout seconds
  for _ in $(seq 1 "$3"); do
    [ "$(count "$1")" -ge "$2" ] && return 0
    sleep 1
  done
  return 1
}
tap() { adb shell input tap "$1" "$2"; sleep "${3:-2}"; }
start_app() { adb shell am start -W -n "$ACTIVITY" >/dev/null; }
props() { # autoplay, no_intro, open_url ('""' clears a property)
  adb shell setprop debug.unitn.autoplay "${1:-\"\"}"
  adb shell setprop debug.unitn.no_intro "${2:-\"\"}"
  adb shell setprop debug.unitn.open_url "${3:-\"\"}"
}

adb shell getprop ro.build.version.release | tee "$OUT/device.txt"

# ---------------------------------------------------------------- phone size
adb shell wm size 1080x2400
adb shell wm density 420
sleep 4

# Test songs into the shared Music folder, and tell Android about them.
adb shell mkdir -p /sdcard/Music/TT/ES
for f in "$SONGS"/*.wav; do adb push "$f" /sdcard/Music/TT/ES/ >/dev/null; done
adb shell content call --method scan_volume --uri content://media --arg external_primary >/dev/null 2>&1
sleep 3

adb install -r "$APK" || { fail install; exit 1; }
ok install
# As if the user had answered "Allow" to the two questions.
adb shell pm grant $APP android.permission.READ_MEDIA_AUDIO
adb shell pm grant $APP android.permission.POST_NOTIFICATIONS

# Positions (screen pixels, 1080x2400 at 420 dpi): the tabs (Music, Radio,
# the raised Search button, Podcasts, Settings) are at x = 108, 324, 540,
# 756, 972 on y = 2200 (Search y = 2190); the small player is at y = 2040
# (cover x 95: play/stop; the rest: tap or swipe up Now Playing, hold Queue,
# swipe left/right next/previous song), its Next button at x 980.
# Music's chips (Song, Album, Artist, Q, Playlist) are at the top on
# y = 249, at x = 111, 298, 487, 636, 800, with the ⋮ source menu at x 1019;
# Albums / Artists have the view button (large, medium, list) at 980, 133.
# Now Playing's chips (Player, Queue, Playlists, Sources) are on y = 249 too.
TAB_Y=2200
CHIP_Y=249
BAND_MUSIC_Y=2040
SEARCH_X=540; SEARCH_Y=2190
TAB_MUSIC=108; TAB_RADIO=324; TAB_PODCASTS=756; TAB_SETTINGS=972
CHIP_SONG=111; CHIP_ALBUM=298; CHIP_ARTIST=487; CHIP_Q=636; CHIP_PLAYLIST=800
VIEW_X=980; VIEW_Y=133
# The view menu's rows: Large covers, Medium covers, List.
VIEW_LARGE=270; VIEW_MEDIUM=387; VIEW_LIST=504
savelog() { applog > "$OUT/logcat-$1.txt"; }

# --- 1. local songs, then into the background -------------------------------
props "/sdcard/Music/TT/ES/1.wav,/sdcard/Music/TT/ES/2.wav,/sdcard/Music/TT/ES/3.wav" 1
adb logcat -c
start_app
wait_for "ui: event Position" 4 60
sleep 2
shot phone-music
check "startup" logged "startup: ready"
check "local song plays" logged "ui: event Position"
tap 300 $BAND_MUSIC_Y 3  # the small player -> Now Playing
shot phone-nowplaying
# Now Playing buttons on y = 685: Like (x 145), Lyrics (407), Equalizer (700).
tap 145 685 3; shot phone-liked                               # Like: makes "Likes"
check "Like adds the song to Likes" logged "likes: added"

adb shell input keyevent KEYCODE_HOME
sleep 3
before=$(count "ui: event Position")
# The first song is 24 s long: wait for the second one, in the background.
wait_for "gapless switch\|crossfade over\|ui: event Advanced" 1 60
sleep 6
after=$(count "ui: event Position")
if [ "$after" -gt "$((before + 4))" ]; then ok "plays on in the background"; else fail "plays on in the background ($before -> $after)"; fi
check "next song starts in the background" logged "gapless switch\|crossfade over\|ui: event Advanced"
if adb shell dumpsys activity services $APP | grep -q "isForeground=true"; then ok "foreground service"; else fail "foreground service"; fi
adb shell dumpsys media_session > "$OUT/media-session.txt" 2>&1
if grep -A40 "$APP" "$OUT/media-session.txt" | grep -q "state=PlaybackState {state=\(3\|PLAYING\)"; then ok "media session playing"; else fail "media session playing"; fi
adb shell dumpsys notification --noredact 2>/dev/null | grep -A30 "pkg=$APP" | head -60 > "$OUT/notification.txt"
if grep -q "Second Wind\|First Light\|Third Coast" "$OUT/notification.txt"; then ok "notification shows the song"; else fail "notification shows the song"; fi
adb shell cmd statusbar expand-notifications; sleep 3
shot phone-notification
adb shell cmd statusbar collapse; sleep 1

# Headset / Bluetooth buttons.
adb shell input keyevent KEYCODE_MEDIA_PAUSE
if wait_for "ui: event State(Paused)" 1 10; then ok "media button pauses"; else fail "media button pauses"; fi
paused=$(count "ui: event State(Playing)")
adb shell input keyevent KEYCODE_MEDIA_PLAY
if wait_for "ui: event State(Playing)" "$((paused + 1))" 10; then ok "media button resumes"; else fail "media button resumes"; fi

# --- 2. back in the app: the other pages ------------------------------------
start_app; sleep 3
tap $TAB_MUSIC $TAB_Y 3; tap $CHIP_ALBUM $CHIP_Y 3; shot phone-albums  # Music -> Album chip
tap 281 592 3; shot phone-album                               # -> first album
tap $TAB_MUSIC $TAB_Y 3
# Albums as medium covers, then as a list, then large again.
tap $VIEW_X $VIEW_Y 2; shot phone-view-menu
tap 800 $VIEW_MEDIUM 3; shot phone-albums-medium
check "Albums: medium covers" logged "view: albums medium"
tap $VIEW_X $VIEW_Y 2; tap 800 $VIEW_LIST 3; shot phone-albums-list
check "Albums: list" logged "view: albums list"
tap $VIEW_X $VIEW_Y 2; tap 800 $VIEW_LARGE 2
# The ⋮ menu: which music the views show (All, Phone, servers).
tap 1019 $CHIP_Y 2; shot phone-source-menu; tap 540 1500 1
tap $CHIP_SONG $CHIP_Y 3; shot phone-songs                    # Song chip
tap 1006 395 2; shot phone-song-menu; tap 300 1500 1          # "…" menu, closed by a tap outside
tap $SEARCH_X $SEARCH_Y 3; shot phone-search; tap 1010 134 2  # the Search button, then close the box
# Songs: long press picks a song (the "Add to Playlist…" bar appears above
# the list and moves the rows down), Back lets it go again. Then swipes:
# right = play next, left = end of the queue, each with a short bubble.
adb shell input swipe 500 537 500 537 900; sleep 1; shot phone-songs-picked
check "long press picks a song" logged "songs: 1 picked"
tap 733 372 2; shot phone-songs-add-to-playlist; tap 300 1900 1
adb shell input keyevent KEYCODE_BACK; sleep 1
adb shell input swipe 150 395 850 395 250; sleep 0.3; shot phone-songs-swiped-right
check "swipe right plays next" logged "songs: swiped right"
sleep 2
# Halfway through a left swipe (finger still down): the label behind the row.
adb shell input motionevent DOWN 850 679; adb shell input motionevent MOVE 700 679
adb shell input motionevent MOVE 500 679; sleep 0.5; shot phone-songs-swiping-left
adb shell input motionevent MOVE 900 679; adb shell input motionevent UP 900 679; sleep 1
adb shell input swipe 850 537 150 537 250; sleep 0.3; shot phone-songs-swiped-left
check "swipe left adds to the end" logged "songs: swiped left"
sleep 1
tap $CHIP_ARTIST $CHIP_Y 3; shot phone-artists               # Artist chip
tap $VIEW_X $VIEW_Y 2; tap 800 $VIEW_MEDIUM 3; shot phone-artists-medium
tap $VIEW_X $VIEW_Y 2; tap 800 $VIEW_LIST 3; shot phone-artists-list
check "Artists: list" logged "view: artists list"
tap $VIEW_X $VIEW_Y 2; tap 800 $VIEW_LARGE 2
tap $CHIP_PLAYLIST $CHIP_Y 3; shot phone-music-playlists      # Playlist chip
tap $CHIP_Q $CHIP_Y 3; shot phone-music-queue                 # Q chip
# The small player: swipe left = next song, right = previous, up = Now Playing.
adb logcat -c
adb shell input swipe 800 $BAND_MUSIC_Y 250 $BAND_MUSIC_Y 250; sleep 2
check "small player: swipe left = next" logged "player: next song (asked)"
adb shell input swipe 250 $BAND_MUSIC_Y 800 $BAND_MUSIC_Y 250; sleep 2
check "small player: swipe right = previous" logged "player: previous song (asked)"
adb shell input swipe 540 $BAND_MUSIC_Y 540 1500 250; sleep 3; shot phone-np-swiped-up
# Now Playing: swipe left on the visualizer = next (halfway, the right
# arrow lights up), down = back to the screen it was opened from (the Queue).
adb logcat -c
adb shell input motionevent DOWN 800 1300; adb shell input motionevent MOVE 700 1300
adb shell input motionevent MOVE 560 1300; sleep 0.5; shot phone-np-swiping
adb shell input motionevent MOVE 820 1300; adb shell input motionevent UP 820 1300; sleep 1
adb shell input swipe 900 1300 200 1300 250; sleep 2
check "Now Playing: swipe left = next" logged "player: next song (asked)"
# The visualizer's corner arrows: the style's name shows, the arrows light up.
tap 984 829 1; shot phone-viz-next
# Full screen (a tap on the visualizer shows its button): swipes change the song too.
tap 540 1300 1; tap 979 1681 3; shot phone-fullscreen
adb logcat -c
adb shell input swipe 900 1200 200 1200 250; sleep 2
check "full screen: swipe left = next" logged "player: next song (asked)"
adb shell input swipe 200 1200 900 1200 250; sleep 2
check "full screen: swipe right = previous" logged "player: previous song (asked)"
adb shell input keyevent KEYCODE_BACK; sleep 2                # out of full screen
adb shell input swipe 540 900 540 1600 250; sleep 3; shot phone-np-swiped-down
tap $CHIP_SONG $CHIP_Y 3                                      # back to Song
tap $TAB_RADIO $TAB_Y 8; shot phone-radio                     # Radio
tap 584 252 1; tap 775 252 1; tap 938 252 8                  # filters: Pop + Rock + Jazz at once
shot phone-radio-filters
# Browse by country (second row of buttons on a phone): the list, then a
# tap outside closes it.
tap 150 383 4; shot phone-radio-picker; tap 540 1700 2
tap 127 252 6                                                 # Popular clears them again
tap $TAB_PODCASTS $TAB_Y 5; shot phone-podcasts               # Podcasts
# Holding the small player opens the queue (with the Now Playing chips).
adb shell input swipe 300 2040 300 2040 900; sleep 3; shot phone-queue
tap 538 249 3; shot phone-np-playlists                        # Now Playing's Playlists chip
tap 772 249 3; shot phone-np-sources                          # its Sources chip: folders, servers
tap $TAB_SETTINGS $TAB_Y 3; shot phone-settings               # Settings tab
tap 895 134 4; shot phone-stats                               # Settings -> Statistics
adb shell input keyevent KEYCODE_BACK; sleep 2                # back to Settings
adb shell input swipe 540 1700 540 500 400; sleep 2; shot phone-settings-2
adb shell input swipe 540 1700 540 500 400; sleep 2; shot phone-settings-3
tap 224 1485 3; shot phone-add-server                         # Settings -> Add server
tap 400 321 2; shot phone-add-server-plex                     # its Plex tab
# Typing an address: tap the box, type with the on-screen keyboard.
tap 538 549 2; adb shell input text "192.168.1.5"; sleep 1; shot phone-add-server-typed
# The same with the on-screen keyboard's own keys (text arrives through the
# input method, not as key events): q, w, e.
tap 50 1688 1; tap 160 1688 1; tap 268 1688 1; sleep 1; shot phone-add-server-ime
adb shell dumpsys input_method | grep -m3 -E "mInputShown|mServedView|mCurFocusedWindowClient" > "$OUT/ime.txt" || true
tap 639 822 2                                                 # Cancel closes the dialog
# Another song plays by now: Like it, then tap again to take the like back.
tap 300 2040 3; tap 145 685 3; tap 145 685 3; shot phone-unliked
check "Like again takes the song out of Likes" logged "likes: removed"
tap 700 685 3; shot phone-equalizer                           # Equalizer
tap 700 685 1
# Back: Now Playing -> Settings (where it was opened from) -> Music, then
# out of the app (which keeps playing).
adb shell input keyevent KEYCODE_BACK; sleep 2; shot phone-after-back
adb shell input keyevent KEYCODE_BACK; sleep 2
adb shell input keyevent KEYCODE_BACK; sleep 3
if adb shell dumpsys activity activities | grep -m1 "ResumedActivity" | grep -q "$APP"; then fail "Back leaves the app"; else ok "Back leaves the app"; fi
check "still running after Back" adb shell pidof $APP
savelog local

# --- 3. internet radio + the browser hand-over ------------------------------
adb shell am force-stop $APP
props "$STREAM" 1
adb logcat -c
start_app
if wait_for "ui: event StreamTitle\|ui: event Position" 6 60; then ok "radio plays"; else fail "radio plays"; fi
sleep 3
tap 300 $BAND_MUSIC_Y 4
shot phone-radio-playing
savelog radio

adb shell am force-stop $APP
props "" 1 "https://app.plex.tv/auth#?test=unitn"
adb logcat -c
start_app; sleep 6
if logged "open_url test: true"; then ok "opens the browser (Plex sign-in)"; else fail "opens the browser (Plex sign-in)"; fi
adb logcat -d 2>/dev/null | grep -m2 "android.intent.action.VIEW" | cut -c1-200
shot phone-browser
savelog browser
adb shell am force-stop $APP

# --- 4. the startup animation: the last frame must fit the screen -----------
intro_shot() {
  props
  adb logcat -c
  start_app; sleep 4     # 4.6 s of frames (the logo is complete by ~4 s), then a 0.9 s hold
  shot "$1-intro"
  sleep 3
  check "$1 startup animation" logged "intro: "
  adb shell am force-stop $APP
}
intro_shot phone

# --------------------------------------------------------------- tablet size
adb shell wm size reset; adb shell wm density reset; sleep 4
intro_shot tablet
props "$STREAM" 1
start_app
wait_for "ui: event Position" 4 60
shot tablet-playing
adb shell am force-stop $APP
props

savelog tablet
adb logcat -d '*:E' 2>/dev/null | grep -i -E "unitn|FATAL|AndroidRuntime|libc  " | tail -200 > "$OUT/logcat-errors.txt"
if [ "$FAILED" = 1 ]; then
  echo "--- app log, local songs run (without the position lines) ---"; grep -v "event Position" "$OUT/logcat-local.txt" | tail -80
  echo "--- errors ---"; tail -60 "$OUT/logcat-errors.txt"
fi
exit "$FAILED"
