# The engine

A real-time audio engine for music. It plays, mixes, records and
sequences audio on memory set aside at the start, driven by whatever
audio device the caller owns.

It is the engine the [generations](../README.md) project is built on, but
nothing in it is specific to that project: a sampler, a groovebox or a
portable recorder could each sit on it.

## What shapes it

- **The audio thread never waits.** It does not allocate, free, lock,
  block or make system calls.
- **Nothing is allocated after `create`.** Places for loaded audio, their
  voices, inputs, recorders and scheduled plays are made once, sized by one
  `Config`, and reused.
- **The device is the caller's.** `render(capture, out)` is handed one
  duplex period, so input, playback and recording share one clock. The
  crate has no audio dependency, and the same call runs offline.
- **Time is counted in frames.** The clock and scheduled plays run on
  the audio thread, so a scheduled play lands on its sample.
- **One format: 48 kHz `f32`,** in memory and on the render path, mixed
  to stereo. An `i16` build waits until hardware needs one.
- **Shared state is atomics with one writer;** what happens is an event
  on a ring. A buffer is moved between the sides, never shared, and freed
  on the control side.
- **Sequencing is scheduled plays, not patterns.** Each is an audio
  place, a tick and a velocity, played once or looped, for a length or to
  its end, in one pool for every place. The control side picks its room in
  the pool and hands back an id to cancel it by. When the clock starts,
  a play already under way sounds from where it would be.
- **A place holds only what sounding voices hear live,** its level. What
  is fixed when a voice starts, such as its length, belongs to the play.
- **A voice never clicks.** A stopped voice ramps to silence, and one
  starting partway through its audio ramps up, each over a fixed 5 ms.
  There is no attack or release envelope.
- **The instrument is the caller's.** Pads, tracks and timing arithmetic
  are built by the caller over places and voices; the engine reports no
  timing.

## Status

Early. A renderer, driven by whatever duplex device the caller gives it,
plays loaded audio on voices of its own, hears inputs through the main
out, and records the main out or any input to a stream the caller
drains. A clock plays scheduled plays of loaded audio, once or looped.
There are no effects yet.

- [docs/decisions.md](docs/decisions.md): how the engine reached its
  shape, written once as of November 2026.
- [docs/style.md](docs/style.md): how a module is laid out.
- `cargo doc --open`: the architecture.

## Building

Requires a Rust toolchain (edition 2024). The crate is a library with no
audio dependency; the demos are examples.

```sh
cargo test
cargo run --example load     # needs a duplex device
```

The examples build against ALSA through `cpal`, a dev-dependency, so they
need the ALSA headers (`libasound2-dev` on Debian, `alsa-lib-devel` on
Fedora). The library itself does not.

## License

MIT. See [LICENSE](../LICENSE).
