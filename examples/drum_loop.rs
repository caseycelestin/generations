//! A bar of kick, snare and hats at 100 BPM, looped by the sequencer until
//! Enter is pressed.
//!
//! Usage: `cargo run --example drum_loop`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::io::stdin;
use std::num::NonZeroU8;

use generations::ChannelLayout;
use generations::SAMPLE_RATE;
use generations::Tempo;

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room to load three audio; the default patterns are a bar of 16ths.
    let generations::Created {
        mut control,
        mut renderer,
        ..
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        audio: generations::AudioConfig {
            count: 3,
            ..generations::AudioConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // A fifth of a second of a sine falling from 150 Hz towards 50 Hz.
    let kick = sound(0.2, |t, _| {
        let phase = 50.0 * t + 100.0 * (1.0 - (-30.0 * t).exp()) / 30.0;
        0.5 * (TAU * phase).sin() * (-12.0 * t).exp()
    });
    // A 180 Hz body under a burst of noise.
    let snare = sound(0.2, |t, noise| {
        let body = 0.3 * (TAU * 180.0 * t).sin() * (-25.0 * t).exp();
        body + 0.3 * noise * (-18.0 * t).exp()
    });
    // A short burst of noise.
    let hat = sound(0.05, |t, noise| 0.2 * noise * (-90.0 * t).exp());
    // Loaded first: a pattern view borrows `control` until it is dropped.
    let mut audio = control.audio().get(0).expect("3 places");
    audio.load(kick, ChannelLayout::Mono)?;
    let kick_place = audio.id();
    let mut audio = control.audio().get(1).expect("3 places");
    audio.load(snare, ChannelLayout::Mono)?;
    let snare_place = audio.id();
    let mut audio = control.audio().get(2).expect("3 places");
    audio.load(hat, ChannelLayout::Mono)?;
    let hat_place = audio.id();

    let loud = NonZeroU8::MAX;
    let soft = NonZeroU8::new(110).expect("not zero");
    // One track a sound; each step is a 16th.
    let beat = [
        (kick_place, vec![(0, loud), (7, soft), (10, loud)]),
        (snare_place, vec![(4, loud), (12, loud), (15, soft)]),
        (
            hat_place,
            (0..16).step_by(2).map(|step| (step, soft)).collect(),
        ),
    ];
    let patterns = control.patterns();
    let mut pattern = patterns.get(0).expect("the default has 4 patterns");
    let pattern_place = pattern.id();
    for (index, (place, hits)) in beat.into_iter().enumerate() {
        let mut track = pattern.track(index).expect("and 4 tracks");
        track.set_audio(place);
        for (step, velocity) in hits {
            track.cell(step, 0).expect("16 steps").set(velocity)?;
        }
    }

    control.clock().set_tempo(Tempo::new(100.0)?);
    control.sequencer().queue(pattern_place);
    control.clock().start();
    println!("looping; press Enter to stop");
    stdin().read_line(&mut String::new())?;

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}

/// `seconds` of mono samples from `at(time, noise)`, the noise from -1 to 1.
fn sound(seconds: f32, at: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    let frames = (seconds * SAMPLE_RATE as f32) as usize;
    // A fixed xorshift seed, so each run sounds the same.
    let mut state: u32 = 0x9E37_79B9;
    (0..frames)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let noise = state as f32 / u32::MAX as f32 * 2.0 - 1.0;
            at(i as f32 / SAMPLE_RATE as f32, noise)
        })
        .collect()
}
