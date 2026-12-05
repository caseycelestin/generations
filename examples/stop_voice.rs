//! A held tone, stopped after a second by its voice's id.
//!
//! Usage: `cargo run --example stop_voice`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::thread::sleep;
use std::time::Duration;

use generations::ChannelLayout;
use generations::SAMPLE_RATE;

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room to load one audio; no inputs.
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

    // Four seconds of A220 at a third of full scale, so the stop is heard.
    let frames = 4 * SAMPLE_RATE as usize;
    let tone = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            0.3 * (TAU * 220.0 * t).sin()
        })
        .collect();
    let mut audio = control.audio().get(0).expect("one place");
    audio.load(tone, ChannelLayout::Mono)?;
    let place = audio.id();

    println!("a held tone, stopped after a second");
    let voice = control.voices().play(place)?;
    sleep(Duration::from_secs(1));
    control.voices().stop(voice)?;
    sleep(Duration::from_millis(500));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
