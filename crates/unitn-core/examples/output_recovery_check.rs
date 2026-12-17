//! Plays a file, takes the sound device away in the middle (runs the given
//! shell command, e.g. restarting PulseAudio) and checks that playback goes
//! on by itself from the same moment, as after a phone call or when a
//! Bluetooth headset drops out.
//!
//!     cargo run -p unitn-core --example output_recovery_check -- song.wav "pulseaudio -k; ..."

use std::time::{Duration, Instant};

use unitn_core::audio::{PlayState, Player, PlayerEvent, Source};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: output_recovery_check <file> <command that takes the device away>");
        std::process::exit(2);
    }
    let (player, events) = Player::new();
    player.set_volume(0.2);
    player.load(Source::File(args[0].clone().into()));
    let mut position = 0.0f64;
    let mut cut_at: Option<f64> = None;
    let mut lowest_after_cut = f64::MAX;
    let mut state = PlayState::Stopped;
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let Ok(e) = events.recv_timeout(Duration::from_millis(200)) else { continue };
        match e {
            PlayerEvent::State(s) => state = s,
            PlayerEvent::Position { position: p, .. } => {
                position = p;
                if let Some(at) = cut_at {
                    lowest_after_cut = lowest_after_cut.min(p);
                    if p > at + 5.0 {
                        break;
                    }
                } else if p >= 3.0 {
                    println!("taking the sound device away at {p:.1} s");
                    cut_at = Some(p);
                    let status = std::process::Command::new("sh").arg("-c").arg(&args[1]).status();
                    println!("command finished: {status:?}");
                }
            }
            PlayerEvent::Ended => break,
            PlayerEvent::Error(msg) => println!("error: {msg}"),
            _ => {}
        }
    }
    let at = cut_at.unwrap_or(0.0);
    println!("device taken away at {at:.1} s; afterwards the position went from {lowest_after_cut:.1} s to {position:.1} s, {state:?}");
    if cut_at.is_some() && position > at + 5.0 && lowest_after_cut >= at - 1.0 && state == PlayState::Playing {
        println!("RESULT output recovery: OK (playback went on from {at:.1} s on its own)");
    } else {
        println!("RESULT output recovery: FAILED");
        std::process::exit(1);
    }
}
