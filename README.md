# generations

A sampler, recorder, and multitrack recorder built around printing.
Written in Rust for a desktop app first, then perhaps a tablet, and in
the long run perhaps a dedicated hardware unit for music production.

## The idea

Most audio tools let you tweak forever. Every parameter stays live, every
decision stays open, and nothing is ever really finished.

**generations** takes the opposite stance. Audio moves forward by *printing*:
when you apply an effect, resample, chop, or otherwise change a sound, the
result is committed as a new **generation** of that sample. The previous
generation is kept, but the change itself is not editable after the fact.

That gives you two moves, and only two:

- **Commit** – make a decision in the moment and print it.
- **Go back** – return to an earlier generation and try again.

There is no undo-by-tweaking. Decisions are made with your ears, in the
moment, the way they are on tape or on classic hardware samplers. The history
is a lineage of printed audio, not a stack of adjustable parameters.

## Status

Early: eight tracks play loaded WAVs from one step pattern, and nothing
prints yet. The workspace has three packages:

- [engine/](engine/README.md): a real-time audio engine for music, which
  generations is built on. It is not specific to this project.
- `app/`: what generations is, with no window: tracks that load a WAV
  and have a level, a transport, and one pattern of a bar of 8th notes,
  for now, that loops and plays them. Every front end is built on it.
- `desktop/`: the first front end, an egui window laid out as a device
  would be: a fader and a select button for each track, a screen, a
  transport and step buttons.
- [docs/goals.md](docs/goals.md): what generations is meant to do beyond
  this.

## How it is built

- **Desktop first,** then perhaps a tablet, then perhaps hardware. The
  desktop window is a sketch of a device: a screen, buttons, pads and
  faders, not desktop software.
- **The app drives the work.** What gets built next is what the app
  needs next; the engine grows only when the app asks for something it
  cannot do, and convenience arrives with a caller.
- **Nothing is settled by having been written.** A step is designed from
  its decision, and existing code changes to fit.
- **cpal is pinned to a master commit** for duplex streams, in the
  desktop app and the engine's examples, until 0.19 ships. A `[patch]`
  swaps in a fork with one fix, for the ALSA duplex worker busy-polling,
  until upstream has one:
  [caseycelestin/cpal `duplex-wait`](https://github.com/caseycelestin/cpal/tree/duplex-wait).

## License

MIT. See [LICENSE](LICENSE).
