//! A bar of kicks on the beat, the first accented, looped by the sequencer
//! at 120 BPM.
//!
//! Usage: `cargo run --example play_pattern`. Needs a duplex device.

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
    // Room to load one audio; the default patterns are a bar of 16ths.
    let generations::Created {
        mut control,
        mut renderer,
        ..
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        audio: generations::AudioConfig {
            count: 1,
            ..generations::AudioConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // A fifth of a second of a sine falling from 150 Hz towards 50 Hz,
    // decaying from half of full scale.
    let frames = SAMPLE_RATE as usize / 5;
    let kick = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let phase = 50.0 * t + 100.0 * (1.0 - (-30.0 * t).exp()) / 30.0;
            0.5 * (TAU * phase).sin() * (-12.0 * t).exp()
        })
        .collect();
    // Loaded first: a pattern view borrows `control` until it is dropped.
    let mut audio = control.audio().get(0).expect("one place");
    audio.load(kick, ChannelLayout::Mono)?;
    let place = audio.id();

    let patterns = control.patterns();
    let mut pattern = patterns.get(0).expect("the default has 4 patterns");
    let pattern_place = pattern.id();
    let mut track = pattern.track(0).expect("and 4 tracks");
    track.set_audio(place);
    // Every 4th 16th is a beat; the first at full velocity, the rest at half.
    let accent = NonZeroU8::MAX;
    let beat = NonZeroU8::new(128).expect("not zero");
    for (step, velocity) in [(0, accent), (4, beat), (8, beat), (12, beat)] {
        track.cell(step, 0).expect("16 steps").set(velocity)?;
    }

    println!("three bars of four kicks, the first of each loudest, as it loops");
    control.sequencer().queue(pattern_place);
    control.clock().start();
    // A bar at 120 BPM is two seconds; this stops before a fourth begins.
    sleep(Duration::from_millis(5800));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
