//! A bar of kick, snare and hats at 100 BPM, from scheduled-play slots.
//! Slots do not loop yet, so the bar plays once; Enter quits.
//!
//! Usage: `cargo run --example drum_loop`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::io::stdin;

use engine::ChannelLayout;
use engine::SAMPLE_RATE;
use engine::{PPQN, TickPos};

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room to load three audio, each with 16 scheduled-play slots.
    let engine::Created {
        mut control,
        mut renderer,
        ..
    } = engine::create(engine::Config {
        audio: engine::AudioConfig {
            count: 3,
            ..engine::AudioConfig::default()
        },
        ..engine::Config::default()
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
    // One place a sound; each step is a 16th.
    let sixteenth = PPQN as u32 / 4;
    let beat = [
        (kick, vec![0, 7, 10]),
        (snare, vec![4, 12, 15]),
        (hat, (0..16).step_by(2).collect()),
    ];
    for (index, (samples, steps)) in beat.into_iter().enumerate() {
        let mut audio = control.audio().get(index).expect("3 places");
        audio.load(samples, ChannelLayout::Mono)?;
        for (slot, step) in steps.into_iter().enumerate() {
            let scheduled = audio.scheduled(slot).expect("16 slots a place");
            // The tick first, then on.
            scheduled.set_at(TickPos(step * sixteenth));
            scheduled.set_active(true);
        }
    }

    control.clock().set_tempo(100.0);
    control.clock().start();
    println!("playing one bar; press Enter to quit");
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
