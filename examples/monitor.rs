//! An input heard through the main out, then muted with its channels set. Use
//! headphones, or a mic near speakers feeds back.
//!
//! Usage: `cargo run --example monitor`. Needs a duplex device with a
//! capture channel.

use std::error::Error;
use std::thread::sleep;
use std::time::Duration;

use generations::InputChannels;

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // One input; nothing loaded.
    let generations::Created {
        mut control,
        mut renderer,
        ..
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        inputs: generations::InputsConfig { count: 1 },
        audio: generations::AudioConfig {
            count: 0,
            ..generations::AudioConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    let input = control.inputs().get(0).expect("one input");
    // Mono: the same channel on both sides.
    input.set_channels(InputChannels { left: 0, right: 0 })?;
    input.set_monitoring(true);
    println!("monitoring channel 0, in the middle");
    sleep(Duration::from_secs(3));

    input.set_monitoring(false);
    println!("muted, channels still set");
    sleep(Duration::from_secs(2));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
