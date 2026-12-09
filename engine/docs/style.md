# Style

How the code is written, so a reader knows where to look and what to
expect there.

## Module layout

A feature is one module: a file, with submodules once a part of it has
work of its own. `audio` and `clock` are laid out this way; the other
features are still one file each, with one set of names on both sides
and the audio thread's in a `mod realtime`.

### What goes in which file

- **The feature's file is its public API and its wiring:** the config,
  `create`, the control side's handles, the ids, and the audio thread's
  top struct. Every verb a caller uses is here, each a few lines that
  call into a submodule.
- **A submodule is one thing, with both sides of it:** a ring's sender
  and receiver, a place's control-side record and the place itself. Files
  are not split by side.
- **A file owns only what is in its own submodules.** It builds and
  calls into nothing else's working parts. It may use plain types, data
  and ids, from beside or above it, never from inside another file's
  submodules.
- **A module with one user is that user's submodule.**
- **A public type or error may sit in a submodule,** beside what makes
  or returns it; the feature's file re-exports it with `pub use`.

```text
audio.rs                 AudioConfig, create, the handles, the ids, Audio
audio/buffer.rs          AudioBuffer: plain data any of them may use
audio/loading.rs         LoadSender, LoadReceiver
audio/events.rs          Play, Event, EventSender, EventReceiver
audio/place.rs           AudioPlaceControl, AudioPlace
audio/place/state.rs     what a place's two sides share
audio/place/voice.rs     Voice, with its playhead under it
```

### Names say the side

No module marks the audio thread's code; the names do, with a doc line
on each struct saying which side it is.

- **The control side is named for its part:** a `Handle` for what the
  caller holds, a `Sender` for its end of a ring, a `Control` for its
  record of something the audio thread plays.
- **The audio thread has the plain name,** or `Receiver` for its end of
  a ring: `AudioHandle` and `Audio`, `LoadSender` and `LoadReceiver`.

### Order in a file

1. **Config,** with its `Default`.
2. **`create`,** which makes both ends and whatever they share. It
   reads as the file's contents.
3. **Data that crosses,** such as an event.
4. **The control side,** outside in: what a type holds or hands out is
   below it.
5. **The audio thread's side,** the same way.
6. **Tests,** last in the module they test.

Everywhere:

- A type's impls directly follow it.
- An error directly follows the first type that returns it.
- A private helper directly follows the first type that uses it.

A file with no sides (`format.rs`, `math.rs`) is constants, then each type
with its impls, then tests.

```rust
pub struct ThingsConfig { .. }

pub(crate) fn create(config: ThingsConfig) -> (ThingsHandle, Things) { .. }

pub struct ThingsHandle { .. }
pub struct ThingId(usize);
pub struct ThingHandle<'a> { .. }

pub(crate) struct Things { .. }

#[cfg(test)]
mod tests { .. }
```

### Who makes what

What two structs or two sides share is made in a `create` and handed to
both: a ring's ends, a state. A struct makes only what it alone holds,
such as its own slots. A constructor that is given everything only
assigns it.

## Functions

- **Checks come first.** Every check that can refuse is at the top of a
  function, before any work, anything minted and anything sent, so a
  refusal leaves nothing half done.
- **Chain only when each link is a step of its own.** A lookup followed by
  an action on what it found is two named `let`s, not one chain.

## Comments

Every code comment, doc comment included, is concise and says only what the
code does not.

- Say why, or state a rule the code cannot show: which thread, what must
  never happen, how something is sized, a unit.
- Do not restate a name, a type or a signature. A doc that only repeats the
  item's name is deleted, not reworded.
- One or two sentences per item; a module doc is a short paragraph.
- Say a thing once, where it applies, not again in every place that touches
  it.

## Examples

A new feature is shown in the step that adds it, as a `no_run` doc example
on its API. The examples in `examples/` show one feature each on a device,
as plain demonstration code; refusals and edge cases belong in tests.
