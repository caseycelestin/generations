# Style

How the code is written, so a reader knows where to look and what to
expect there.

## Module layout

A feature is one file with a control side and an audio-thread side. Its
sections come in this order:

1. **Config:** the feature's `*Config` and its `Default`.
2. **Shared by both sides,** data only: constants, then the values and
   messages that cross between the sides, then the `*State` both hold.
3. **Control side.**
4. **`create`,** which makes both sides.
5. **`mod realtime`,** the audio-thread side.
6. **Tests,** last in the module they test.

Inside a side, items go outside in: what a type holds or hands out is below
it. A collection comes first, then its id, then the view or item it hands
out, then what that hands out in turn. From `Voices`, `Voice` is always
further down.

Everywhere:

- A type's impls directly follow it.
- An error directly follows the first type that returns it.
- A private helper directly follows the first type that uses it.

A file with no sides (`format.rs`, `math.rs`) is constants, then each type
with its impls, then tests.

```rust
pub struct ThingsConfig { .. }

pub(crate) enum Message { .. }
pub(crate) struct ThingState { .. }

pub struct Things { .. }
pub struct ThingId(usize);
pub struct Thing<'a> { .. }
pub enum ThingError { .. }

pub(crate) fn create(config: ThingsConfig) -> (Things, realtime::Things) { .. }

pub(crate) mod realtime {
    pub(crate) struct Things { .. }
    struct Thing { .. }
}

#[cfg(test)]
mod tests { .. }
```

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
