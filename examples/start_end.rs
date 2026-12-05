//! Three notes loaded as one audio, played whole, then one note at a time by
//! moving its place's start and end, then cut short by moving the end while
//! it plays.
//!
//! Usage: `cargo run --example start_end`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::thread::sleep;
use std::time::Duration;

use generations::ChannelLayout;
use generations::FramePos;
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
    // to near silence by its end so a cut between them does not click.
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
    let place = audio.id();

    println!("the whole audio: low, middle, high");
    control.voices().play(place)?;
    sleep(Duration::from_millis(1700));

    // The end first: the start may not pass it.
    let audio = control.audio().get(0).expect("still there");
    audio.set_end(FramePos(2 * note))?;
    audio.set_start(FramePos(note))?;
    println!("the middle note alone");
    control.voices().play(place)?;
    sleep(Duration::from_millis(700));

    let audio = control.audio().get(0).expect("still there");
    audio.set_end(FramePos(3 * note))?;
    audio.set_start(FramePos(2 * note))?;
    println!("the high note alone");
    control.voices().play(place)?;
    sleep(Duration::from_millis(700));

    // Going back, the start first: the end may not come before it.
    let audio = control.audio().get(0).expect("still there");
    audio.set_start(FramePos(0))?;
    println!("the whole audio again, its end moved in while the low note plays");
    control.voices().play(place)?;
    sleep(Duration::from_millis(250));
    // Heard on the voice already sounding: it stops after the low note.
    control
        .audio()
        .get(0)
        .expect("still there")
        .set_end(FramePos(note))?;
    sleep(Duration::from_millis(1450));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
