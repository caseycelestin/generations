//! A two-bar pattern, low kicks in the first bar and high blips in the
//! second, with the main out recorded from the start of the second bar,
//! then played back: only the blips.
//!
//! Usage: `cargo run --example record_at`. Needs a duplex device.

use std::error::Error;
use std::f32::consts::TAU;
use std::num::NonZeroU8;
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::Duration;

use generations::{ChannelLayout, PPQN, PatternsConfig, SAMPLE_RATE, Tap, TickPos};

mod device;
use device::Device;

fn main() -> Result<(), Box<dyn Error>> {
    let device = Device::default_duplex()?;
    // Room for the kick, the blip and the recording played back; one
    // recorder whose ring holds half a second; patterns two bars of 16ths.
    let generations::Created {
        mut control,
        mut renderer,
        mut recordings,
    } = generations::create(generations::Config {
        capture_channels: device.capture_channels(),
        audio: generations::AudioConfig {
            count: 3,
            ..generations::AudioConfig::default()
        },
        recorders: generations::RecordersConfig {
            count: 1,
            queue_length: generations::FrameCount(SAMPLE_RATE as usize / 2),
        },
        patterns: PatternsConfig {
            steps: 32,
            ..PatternsConfig::default()
        },
        ..generations::Config::default()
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
    // Loaded first: a pattern view borrows `control` until it is dropped.
    let mut audio = control.audio().get(0).expect("3 places");
    audio.load(kick, ChannelLayout::Mono)?;
    let kick_place = audio.id();
    let mut audio = control.audio().get(1).expect("3 places");
    audio.load(blip, ChannelLayout::Mono)?;
    let blip_place = audio.id();

    let patterns = control.patterns();
    let mut pattern = patterns.get(0).expect("4 patterns");
    let pattern_place = pattern.id();
    let velocity = NonZeroU8::MAX;
    // Every 4th 16th is a beat: the first bar's on one track, the second's
    // on another.
    let mut track = pattern.track(0).expect("4 tracks");
    track.set_audio(kick_place);
    for step in [0, 4, 8, 12] {
        track.cell(step, 0).expect("32 steps").set(velocity)?;
    }
    let mut track = pattern.track(1).expect("4 tracks");
    track.set_audio(blip_place);
    for step in [16, 20, 24, 28] {
        track.cell(step, 0).expect("32 steps").set(velocity)?;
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
    control.sequencer().queue(pattern_place);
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
    let played = audio.id();
    control.voices().play(played)?;
    sleep(Duration::from_millis(2200));

    // The audio thread queues its complaints; this is where they are read.
    while let Some(e) = stream.error() {
        eprintln!("audio stream error: {e}");
    }
    Ok(())
}
