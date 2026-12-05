//! Plucks recorded from the main out, then played back.
//!
//! Usage: `cargo run --example record_main_out`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::Duration;

use generations::ChannelLayout;
use generations::{SAMPLE_RATE, Tap};

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room for the three plucks and the recording played back, and one
    // recorder whose ring holds half a second.
    let queue_length = generations::FrameCount(SAMPLE_RATE as usize / 2);
    let generations::Created {
        mut control,
        mut renderer,
        mut recordings,
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        audio: generations::AudioConfig {
            count: 4,
            ..generations::AudioConfig::default()
        },
        recorders: generations::RecordersConfig {
            count: 1,
            queue_length,
        },
        ..generations::Config::default()
    });
    let mut stream = device.start(move |capture, out| renderer.render(capture, out))?;

    // Half a second of each note, decaying from half scale.
    let frames = SAMPLE_RATE as usize / 2;
    let mut plucks = Vec::new();
    for (index, pitch) in [440.0, 554.4, 659.3].into_iter().enumerate() {
        let pluck = (0..frames)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                0.5 * (TAU * pitch * t).sin() * (-6.0 * t).exp()
            })
            .collect();
        let mut audio = control.audio().get(index).expect("4 places");
        audio.load(pluck, ChannelLayout::Mono)?;
        plucks.push(audio.id());
    }

    // Empties the ring every 10 ms, well inside the half second it holds,
    // until told the recording is over. One recorder, so every chunk is
    // its; frames a full ring lost are padded so the take keeps its length.
    let (finished, finish) = mpsc::channel::<()>();
    let collector = thread::spawn(move || {
        let mut recording = Vec::new();
        loop {
            // Read before the check, so chunks that came in before the
            // stop are taken by the drain below.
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

    println!("recording the plucks");
    let recorder = control.recorders().get(0).expect("one recorder");
    recorder.record(Tap::MainOut)?;
    for &pluck in &plucks {
        control.voices().play(pluck)?;
        sleep(Duration::from_millis(400));
    }
    sleep(Duration::from_millis(800));
    control.recorders().get(0).expect("one recorder").stop();
    // A few periods for the renderer to push its last frames.
    sleep(Duration::from_millis(100));
    finished.send(())?;
    let recording = collector.join().expect("the drain thread ran");

    println!("playing back {} frames", recording.len() / 2);
    let mut audio = control.audio().get(3).expect("4 places");
    audio.load(recording, ChannelLayout::Stereo)?;
    let played = audio.id();
    control.voices().play(played)?;
    sleep(Duration::from_millis(2200));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
