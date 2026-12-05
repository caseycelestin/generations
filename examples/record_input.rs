//! An input recorded without being heard, then played back. Speak or play
//! into the device's first capture channel while it records.
//!
//! Usage: `cargo run --example record_input`. Needs a duplex device with a
//! capture channel.

use std::error::Error;
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::Duration;

use generations::{ChannelLayout, InputChannels, SAMPLE_RATE, Tap};

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // One input, one recorder whose ring holds half a second, and room for
    // the recording played back.
    let generations::Created {
        mut control,
        mut renderer,
        mut recordings,
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        inputs: generations::InputsConfig { count: 1 },
        audio: generations::AudioConfig {
            count: 1,
            ..generations::AudioConfig::default()
        },
        recorders: generations::RecordersConfig {
            count: 1,
            queue_length: generations::FrameCount(SAMPLE_RATE as usize / 2),
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // Mono: the same channel on both sides. Not monitored, so nothing is
    // heard while it records.
    let input = control.inputs().get(0).expect("one input");
    input.set_channels(InputChannels { left: 0, right: 0 })?;
    let input_place = input.id();

    // Empties the ring every 10 ms until told the recording is over;
    // frames a full ring lost are padded so the take keeps its length.
    let (finished, finish) = mpsc::channel::<()>();
    let collector = thread::spawn(move || {
        let mut recording = Vec::new();
        loop {
            // Read before the drain, so chunks in before the stop are taken.
            let finished = finish.try_recv().is_ok();
            for chunk in recordings.drain() {
                recording.resize(recording.len() + chunk.lost.0 * 2, 0.0);
                recording.extend_from_slice(chunk.audio().as_flattened());
            }
            if finished {
                return recording;
            }
            sleep(Duration::from_millis(10));
        }
    });

    println!("recording input 0 for 3 seconds");
    control
        .recorders()
        .get(0)
        .expect("one recorder")
        .record(Tap::Input(input_place));
    sleep(Duration::from_secs(3));
    control.recorders().get(0).expect("one recorder").stop();
    // A few periods for the renderer to push its last frames.
    sleep(Duration::from_millis(100));
    finished.send(())?;
    let recording = collector.join().expect("the drain thread ran");

    println!("playing back {} frames", recording.len() / 2);
    let mut audio = control.audio().get(0).expect("one place");
    audio.load(recording, ChannelLayout::Stereo)?;
    let played = audio.id();
    control.voices().play(played)?;
    sleep(Duration::from_millis(3200));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
