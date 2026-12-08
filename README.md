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

Only the engine exists so far, and nothing prints yet.

- [engine/](engine/README.md): a real-time audio engine for music, which
  generations will be built on. It is a package of its own and is not
  specific to this project.
- [docs/goals.md](docs/goals.md): what generations is meant to do on top
  of it.

## License

MIT. See [LICENSE](LICENSE).
