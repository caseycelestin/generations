//! Two bars looped, low kicks in the first and high blips in the second, with the main out recorded from the start of the second bar,
//! then played back: only the blips.
//!
//! Usage: `cargo run --example record_at`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::Duration;

use engine::{ChannelLayout, PPQN, SAMPLE_RATE, Tap, TickCount, TickPos};

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room for the kick, the blip and the recording played back; one
    // recorder whose ring holds half a second.
    let engine::Created {
        mut control,
        mut renderer,
        mut recordings,
    } = engine::create(engine::Config {
        audio: engine::AudioConfig {
            count: 3,
            ..engine::AudioConfig::default()
        },
        recorders: engine::RecordersConfig {
            count: 1,
            queue_length: engine::FrameCount(SAMPLE_RATE as usize / 2),
        },
        ..engine::Config::default()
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
    // A tenth of a second of 1760 Hz, decaying fast from half scale.
    let frames = SAMPLE_RATE as usize / 10;
    let blip = (0..frames)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            0.5 * (TAU * 1760.0 * t).sin() * (-40.0 * t).exp()
        })
        .collect();
    // Each beat a scheduled play, repeating every two bars: the first
    // bar's beats the kick, the second's the blip.
    let beat = PPQN as u32;
    let two_bars = TickCount(8 * beat);
    for (index, (samples, beats)) in [(kick, 0..4), (blip, 4..8)].into_iter().enumerate() {
        let mut audio = control.audio().get(index).expect("3 places");
        audio.load(samples, ChannelLayout::Mono)?;
        for at in beats {
            audio
                .play_at(TickPos(at * beat))
                .loop_every(two_bars)
                .schedule()
                .expect("room in the pool");
        }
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

    // Armed before the clock starts; the second bar begins 4 beats in.
    let second_bar = TickPos(4 * PPQN as u32);
    control
        .recorders()
        .get(0)
        .expect("one recorder")
        .record_at(Tap::MainOut, second_bar);

    println!("four kicks, then four blips, recorded from the first blip");
    control.clock().start();
    // A bar at 120 BPM is two seconds; this stops a little into the loop's
    // next kick bar, so the recording runs past the second bar.
    sleep(Duration::from_millis(4300));
    control.recorders().get(0).expect("one recorder").stop();
    control.clock().stop();
    // A few periods for the renderer to push its last frames.
    sleep(Duration::from_millis(100));
    finished.send(())?;
    let mut recording = collector.join().expect("the drain thread ran");

    // The engine has no take length: the app cuts the take to one bar.
    let bar = 2 * SAMPLE_RATE as usize;
    recording.truncate(bar * 2);
    println!("playing back {} frames", recording.len() / 2);
    let mut audio = control.audio().get(2).expect("3 places");
    audio.load(recording, ChannelLayout::Stereo)?;
    audio.play()?;
    sleep(Duration::from_millis(2200));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
