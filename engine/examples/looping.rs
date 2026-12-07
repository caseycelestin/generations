//! Three notes loaded as one audio and played once on a looping place, so
//! they go round until the looping is turned off, then play out to the end.
//!
//! Usage: `cargo run --example looping`. Needs a duplex device.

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
        audio: generations::AudioConfig {
            count: 1,
            ..generations::AudioConfig::default()
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // Three plucks of half a second each, low, middle, high, each decayed
    // to near silence by its end so going back to the start does not click.
    let note = SAMPLE_RATE as usize / 2;
    let notes = [220.0, 440.0, 880.0]
        .into_iter()
        .flat_map(|pitch| {
            (0..note).map(move |i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                0.3 * (TAU * pitch * t).sin() * (-10.0 * t).exp()
            })
        })
        .collect();
    let mut audio = control.audio().get(0).expect("one place");
    audio.load(notes, ChannelLayout::Mono)?;
    // After the load, which turns it off.
    audio.set_looping(true);
    let place = audio.id();

    println!("low, middle, high, round and round from one play");
    control.voices().play(place)?;
    // Twice round and into the third low note.
    sleep(Duration::from_millis(3250));

    println!("looping off: this time round is the last");
    control
        .audio()
        .get(0)
        .expect("still there")
        .set_looping(false);
    // The middle and high notes, then nothing.
    sleep(Duration::from_millis(2250));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
