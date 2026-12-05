//! A pluck loaded into the engine, then played from it.
//!
//! Usage: `cargo run --example load`. Needs a duplex device.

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
    // Room to load one audio, with eight voices of its own.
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
        voices: generations::VoicesConfig {
            per_audio: 8,
            ..generations::VoicesConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // Half a second of A440, decaying from a third of full scale.
    let frames = SAMPLE_RATE as usize / 2;
    let pluck = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            0.3 * (TAU * 440.0 * t).sin() * (-6.0 * t).exp()
        })
        .collect();

    let mut audio = control.audio().get(0).expect("one place");
    audio.load(pluck, ChannelLayout::Mono)?;
    let place = audio.id();
    println!("a pluck, in the middle");
    // Nothing holds the voice; it plays to its end.
    control.voices().play(place)?;
    sleep(Duration::from_millis(700));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
