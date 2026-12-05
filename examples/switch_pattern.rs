//! Two patterns at 120 BPM, the same beats played by a kick and then a hat.
//! Each change is asked for halfway through a bar and heard from the next
//! one.
//!
//! Usage: `cargo run --example switch_pattern`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::num::NonZeroU8;
use std::thread::sleep;
use std::time::Duration;

use generations::ChannelLayout;
use generations::SAMPLE_RATE;

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room to load two audio; the default patterns are a bar of 16ths.
    let generations::Created {
        mut control,
        mut renderer,
        ..
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        audio: generations::AudioConfig {
            count: 2,
            ..generations::AudioConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // A fifth of a second of a sine falling from 150 Hz towards 50 Hz.
    let frames = SAMPLE_RATE as usize / 5;
    let kick = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let phase = 50.0 * t + 100.0 * (1.0 - (-30.0 * t).exp()) / 30.0;
            0.5 * (TAU * phase).sin() * (-12.0 * t).exp()
        })
        .collect();
    // A fiftieth of a second of a 6 kHz sine, dying away fast.
    let frames = SAMPLE_RATE as usize / 50;
    let hat = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            0.3 * (TAU * 6000.0 * t).sin() * (-200.0 * t).exp()
        })
        .collect();
    // Loaded first: a pattern view borrows `control` until it is dropped.
    let mut audio = control.audio().get(0).expect("2 places");
    audio.load(kick, ChannelLayout::Mono)?;
    let kick_place = audio.id();
    let mut audio = control.audio().get(1).expect("2 places");
    audio.load(hat, ChannelLayout::Mono)?;
    let hat_place = audio.id();

    let patterns = control.patterns();
    let velocity = NonZeroU8::MAX;
    // Pattern 0: a kick on every beat.
    let mut kicks = patterns.get(0).expect("the default has 4 patterns");
    let kicks_place = kicks.id();
    let mut track = kicks.track(0).expect("and 4 tracks");
    track.set_audio(kick_place);
    for step in [0, 4, 8, 12] {
        track.cell(step, 0).expect("16 steps").set(velocity)?;
    }
    // Pattern 1: a hat on the same beats, so only the sound changes.
    let mut hats = patterns.get(1).expect("the default has 4 patterns");
    let hats_place = hats.id();
    let mut track = hats.track(0).expect("and 4 tracks");
    track.set_audio(hat_place);
    for step in [0, 4, 8, 12] {
        track.cell(step, 0).expect("16 steps").set(velocity)?;
    }

    // A bar at 120 BPM is two seconds.
    println!("a bar of kicks");
    control.sequencer().queue(kicks_place);
    control.clock().start();
    sleep(Duration::from_secs(1));

    println!("hats queued halfway through: the kicks finish the bar, then hats on beat 5");
    control.sequencer().queue(hats_place);
    sleep(Duration::from_secs(2));

    println!("a stop queued halfway through: the hats finish the bar, then silence");
    control.sequencer().stop_at_end();
    sleep(Duration::from_secs(2));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
