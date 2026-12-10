# Roadmap

The plan as it stands: what is built, what comes next, what is open, and
the decisions that shape work still to come. The architecture is in the
crate (`cargo doc --open`); how it got this way is in git.

## Built

- **The engine:** a duplex `Renderer` driven by the caller's device, and a
  `Control` that loads audio, sets inputs, starts and stops recorders and
  edits patterns.
  - Audio loaded into places the caller names through `control.audio()`
    and played and stopped there, each place with voices of its own,
    mixed in blocks to a stereo main out. A place's start and end set
    which part of its audio its voices play, once or, while the place is
    looping, round and round, and its level how loud.
  - Inputs set to capture channels through `control.inputs()`, each
    heard through the main out when monitored.
  - Recording the main out or any input, each recorder from its own tap,
    started at once or at a tick, streamed as chunks to one `Recordings`
    the caller drains.
  - A sequencer clock, started, paused, stopped and set to a tempo through
    `control.clock()`, that moves on each block.
  - Patterns of steps, edited through `control.patterns()`: each track
    names one audio place, and each step holds notes with a velocity.
  - A sequencer that loops a pattern from tick 0, queued by its
    `PatternId` through `control.sequencer()` to start at the end of the
    pass playing, each note on its nearest frame; a pause or a stop
    ends its notes.
- **Examples:** one per feature, over cpal, in `examples/`.

## Next

Nothing chosen yet.

## Open questions

- **What else lives on the audio thread.** Loaded audio, the clock,
  patterns and voices now do, and a press is an event sent to it. Open:
  whether mixer and effect settings follow, the control side editing that
  state and supplying its memory.
- **Views borrowed from `&mut Control`.** `control.inputs()` and
  `control.recorders()` take `&mut self`, so a view cannot be held across
  another call on `Control`; an example fetches a recorder again to stop
  it. Open: whether they become shared borrows, as the views only store
  atomics. `control.audio()` stays `&mut`, as its handle sends on a ring.
- **`AudioPlaceId` now that a play is on the place.** Only a track's
  `set_audio` takes one; a caller that keeps one turns it back with
  `index()` to fetch the place. Open: a lookup by id that hands out the
  handle with no `Option`, or an index that `set_audio` checks.
- **A clock shared with the device.** A live press lands at the next
  block: measured at 2 to 5 ms on 64-frame periods, so not needed for
  pads. A device timestamp published by the renderer would let a MIDI
  note land a fixed delay later instead. Open: whether it is needed, and
  which clock, since cpal's differs per host.

The accuracy target: sequenced steps land on their sample; a live trigger
has a small latency.

## Decisions

Each is a decision that stands today, with what it rules out where that
might be tried again.

### Target and format

- **Desktop first,** then perhaps a tablet, then perhaps hardware (a
  Raspberry Pi CM4); the Roland SP-404 MK2 is the reference. Devices that
  change while running, run at other rates or clock input and output apart
  are normal cases.
- **One format: 48 kHz `f32`,** in RAM and on the render path;
  each buffer is mono or stereo. `i16` storage was rejected: it loses
  the low bits of 24-bit sources, and the render path should read
  samples, not convert them. It is written as plain `f32`: a sample-type
  alias was dropped, since an `i16` build would rework the mix, not swap a
  type.

### Memory

- **The engine keeps no memory budget.** Loaded audio is the caller's
  samples, moved in rather than copied, held until cleared or replaced and
  handed back on any refusal.
- **Nothing is allocated after `create`.** Places for inputs and loaded
  audio, each audio's voice slots, rings and scratch are made there, sized
  by the named fields of one `Config`, and reused: a load fills the place
  the caller names. `Config` has small defaults for tests and examples. Sizes as
  const generics were tried and dropped: one size the caller could not
  choose at start-up, for no saving. Positional arguments were dropped
  as they grew past what clippy allows and were easy to swap.
- **The render side never allocates.** What it needs is allocated on the
  control side and handed over: live effects will be too.
- **Memory the audio thread writes first is prefaulted** on the control
  side (a recorder's ring, later a delay line); a first write would
  otherwise stall the audio thread on a page fault. Not yet done for
  recorder rings.

### The engine

- **`Renderer::new` takes a `RendererParts`,** a struct naming each
  realtime half `create` makes, so none can be passed in another's place;
  the renderer unpacks it rather than holding it.
- **The device is the caller's.** The crate has no audio dependency and
  `render(capture, out)` is handed one duplex period, and the capture's
  width is derived from the two slices, so nothing about the device is
  configured; a caller with separate input and output clocks bridges
  them before `render`. A device change means calling `create` again.
  Rejected: the width in `Config` or passed to each `render`, a second
  statement of what the slices already say.
- **The render side never waits:** no disk, lock, allocation or error
  path, and frame counts rather than a device clock, so the same `render` runs
  offline.
- **Inputs are places made at `create` that always exist,** as patterns
  are: `control.inputs().get(i)` hands out a borrowed view whose
  `set_channels`, `clear_channels` and `set_monitoring` each store one
  atomic, read by the renderer each block. An input owns no memory, so
  nothing is handed out or given back. The pair of channels is packed
  into one atomic, or a value for none, so a change is never read half
  done; two atomics were weighed and dropped for a block of mixed
  channels. Rejected: an owned `Input` handle taking a free place, with a
  lifecycle so a place was never rewritten while read, and before it a
  one-way ring from a pool, which kept a tap from being plain data.
- **Audio is places the caller names, made at `create`,** as inputs and
  patterns are: `control.audio().get(i)` hands out a borrowed
  `AudioPlaceHandle` whose `load` and `clear` send the place's index with
  `Some` buffer or `None` on a ring, so both are one operation to the
  renderer. Buffers cross only on the rings; a place's settings are
  atomics both sides hold. Rejected: an owned handle taking a free place
  and unloading on drop, with a lifecycle in atomics, and an empty buffer
  standing for a clear.
- **A place owns its voices.** The audio thread's place holds its buffer,
  its state and its voice slots, and starts, renders, steals and ends
  its own voices; `play` and `stop` are on its handle. Voices as a
  feature of their own beside audio was built first and dropped: a play
  needed the audio at hand to find its start, a load had to tell another
  feature to end voices, and where a setting such as a level belonged
  had no answer.
- **A buffer is moved, never shared,** and freed only on the control side.
  The renderer swaps what arrives into the place and sends back what it
  replaced on a second ring; the control side takes the replies back at
  the top of every load and clear and drops them there. The renderer never
  changes a place on its own. Rejected: a control-side `Arc` clone with
  its count polled, keeping the old buffer until that place's next load,
  `arc-swap`, an unsafe atomic pointer, and the `basedrop` crate, whose
  idea the return ring is.
- **Every message is answered once, and the control side counts them:**
  `load` and `clear` refuse with `QueueFull` once `load_queue_length` are
  unanswered, so neither ring can fill and the renderer's reply always
  has room. The limit is the round trip, in practice what is sent within
  one block; at least the place count loads a full kit at once. Merging a
  second load to a waiting place, so a load could never be refused, was
  weighed and left: it needs state per place, and a burst within a block
  is a caller's bug.
- **A place has a start and an end, defaults every voice of it plays
  between,** set by `set_start` and `set_end` on its view and held in
  two atomics. They are the place's so that a pressed and a sequenced
  note are trimmed alike with nothing added to an event or a pattern.
  Rejected: the points carried in the play event and kept by the voice,
  which the sequencer could only fill from new fields in every pattern;
  and both packed into one atomic as an input's channels are, which
  narrows a frame to `u32` to prevent one wrong note when a block reads
  between two stores.
- **The end is read each block and the start when a voice begins,** so a
  moved end is heard on sounding voices and a moved start from the next
  play. The end is read once a place, so its voices stop on one frame.
- **Points are frames, checked on the control side:** a start past the
  end and an end past the audio are refused with `PointError`, so moving
  a whole region sets the far point first. A fraction of the length was
  rejected as not exact to a frame, which a loop needs, and clamping
  on the audio thread for hiding a caller's mistake. The audio's length
  is kept for the check in the place's `AudioPlaceControl`, the control
  side's record of it, not in the shared state: the renderer goes by the
  buffer it holds and must never slice by a length set a block before
  that audio arrives.
- **A load sets the points to the whole of the new audio and a clear to
  none,** since frames describe one sound; both turn looping off. They are
  seen a block before the buffer at most, so a voice whose playhead is
  past the end or the buffer ends before it reads, or on a looping place
  goes back to the start.
- **Looping is a place's setting,** `set_looping` on its view and one
  more atomic, so a pressed and a sequenced note loop alike, as with the
  points. A voice at the end goes back to the start, and the looped part
  is the start to the end: a loop start of its own was left until a
  caller needs one.
  Rejected: a flag on the play event, for the reason the points are not
  there.
- **Turning looping off is the stop that lets a voice play out:** read
  each block, once a place, so its sounding voices reach the end and end
  there; `stop` stays the cut. Turned on, it keeps a sounding voice
  going. A release per voice was left out: the flag is the place's, so
  all its voices finish together.
- **Where a loop goes back to is read each time round,** so a moved
  start is heard from the next pass. A looped part of no frames ends its
  voices rather than spinning. The seam is not faded: a crossfade waits
  for the envelope.
- **A place has a level,** `set_level` on its handle and one more
  atomic: a linear gain as an `f32`'s bits, 1.0 the audio as loaded,
  where it starts, and 0.0 silence. It is the place's, so a pressed and
  a sequenced note are scaled alike, and a load or a clear leaves it,
  as a fader stays put when a pad's sound is swapped. Rejected: MIDI's
  0 to 127, stepped on a fader sweep and needing a curve on the audio
  thread, and decibels, a conversion each block with silence at minus
  infinity; a fader's curve is the caller's. Above 1.0 as a boost was
  left until something needs it.
- **A level outside its range is held to the nearest end, not refused,**
  on the control side, and a NaN is stored as silence, since on the
  audio thread it would spread to the whole mix. A point is exact and a
  wrong one is a mistake; a level is continuous and comes from a fader,
  where a hair past the end means the end.
- **The level is applied in each voice,** one more factor in the gain it
  already takes from its velocity, since voices add straight into the
  output. Applied once to a place's summed voices was left until
  something needs that sum, a meter, an effect or a bus. It is not
  smoothed: a change lands at a block edge and can click on a held
  sound. No test sets a level yet.
- **A place reads its settings once a block into one `PlaceSettings`**
  it hands every voice: the loop start, the end and the level, so its
  voices agree on each. Rejected: a voice reading the state itself,
  where a store between two voices splits them. The buffer stays an
  argument of its own: it is what is played, not how.
- **A voice reads through a `Playhead` it holds,** which keeps the
  position and does the going back; the voice keeps what shapes the
  sound, its gain now and an envelope later. The playhead is handed
  `Option<FramePos>` to go back to, `None` to end, in place of a start
  beside a bool; the place makes it from the flag and the start, so
  voices never see the flag. Rejected: the loop written into
  the voice's render, which grows with every stage; a reading method on
  `AudioBuffer`, which stays plain data; and gain inside the playhead.
- **The playhead writes a block and returns how many frames it wrote,**
  as `Read::read` does; the voice scales those and adds them to the
  output, and ends when the count comes back short. A bool with the rest
  filled with silence was rejected: the voice would scale and add frames
  that hold nothing.
- **A voice adds straight into the output block,** with the renderer's
  scratch as its working block, as an input uses it. Voices summed into
  the scratch and added once was dropped, as was a second block for one
  voice; the cost is that the voices' sum alone is nowhere to tap.
- **A stop and an end point are ends a voice is meant to reach; a steal
  and a load or clear are not.** The first two will fade once there is
  an envelope; the others may click. No fade is built yet, so every end
  can click.
- **`AudioBuffer::new` holds the whole-frames check,** so every buffer is
  valid however it is made; `load` takes samples and a layout and calls
  it. The buffer stays private to the audio module until a caller needs
  to hold one.
- **Audio's control side is named as handles:** `AudioHandle` and
  `AudioPlaceHandle` for what the caller holds, `Audio` and `AudioPlace`
  for what plays on the audio thread, as tokio has a `Runtime` and its
  `Handle`. Each end of a ring is a `Sender` or a `Receiver`, and the
  control side's record of a place is its `AudioPlaceControl`. Rejected:
  one set of names on both sides kept apart by a `mod realtime`, and a
  `Realtime` prefix, which says where a struct runs and not what it is.
  The clock follows: `ClockHandle` for the caller, `Clock` on the audio
  thread, its shared atomics in `clock/state.rs`.
  Also rejected, for the collection: `AudioPool` once the caller names
  the place, `Sounds` and `Samples` (sample already names a value) and
  `LoadedAudio`.
- **A pool is a stock of interchangeable things,** where a request takes
  any free one: `NotePool`. Fixed places the caller names by index are a
  plain plural, so `Inputs` and `Patterns`, not `InputPool` or
  `PatternPool`; audio, which has no plural, is `Audio`.
- **Each struct does its own work.** A collection only delegates: a
  place replaces its own buffer and frees its own voice slots, and a
  voice renders itself.
- **Dropping `Control` leaves the renderer as it was:** inputs as set and
  loaded audio keep sounding. With no more messages the renderer frees
  nothing; replies never taken back stay in their ring until the
  renderer is dropped. A leak on that path was accepted.
- **A verb lives on the thing it acts on.** Views (`AudioPlaceHandle`,
  `Input`, `Recorder`) carry their own verbs and errors and never hold a
  `Control`; every check comes before anything is sent. `play` and `stop`
  are on the place whose voice they start or end.
- **A place named outside its feature is named by an id:**
  `AudioPlaceId`, `PatternId` and `InputId`, each `Copy` and made by its
  view's `id`, so it is always in range: `set_audio`, `queue` and
  `Tap::Input` take one and check nothing. An id names a place, not what
  it holds, so every copy plays whatever the place holds now, as a
  sampler's pad does when its sample is swapped; `index()` turns it back
  into a number to save. The renderer, which walks the inputs that
  exist, makes an `InputId` through a crate-private `new`: the id guards
  the crate's callers, as std's `ThreadId` does. Plain `usize` with
  counts copied into voices, patterns, the sequencer and recorders, each
  checking it, was built and dropped, as were a generational id, which
  breaks a swap and a save, a token fetched before every verb, and a
  realtime twin of `Tap` holding a bare index.
- **Each place has `voices_per_audio` voices,** set in `AudioConfig`;
  zero panics in `create` rather than at the first play.
  A play takes a free voice and, with none free, cuts that place's
  oldest, because a press must sound; one place never cuts another's. A global
  voice pool was dropped, with or without per-audio limits on top, and so
  was leaving stealing and limits to the caller: the sequencer starts
  notes on the audio thread, where only the engine can choose.
- **Voices are event-driven.** Play and stop are `Copy` events on one ring
  for every place, from `AudioHandle` to the audio thread, drained every
  block and handed to their place; the place alone picks a slot, steals
  and stops, in plain fields. What is (patterns,
  tempo, loaded audio) is state in atomics; what happens is an event.
  Rejected: slots claimed by the control side, which the sequencer cannot
  use, and both sides claiming slots by compare-exchange, which races once
  a play carries a velocity.
- **A voice is named by a `VoiceId`,** `Copy`: its place and a
  number from one counter that never resets. It names a play,
  not a slot, so a stop matches the number and a stale id stops nothing;
  the number wraps after about four billion plays. An owning `Voice` that
  stopped on drop was rejected, since stealing takes voices back. `play`
  and `stop` return `QueueFull` when the ring is; a refused play uses no
  number.
- **One `Event` for every source,** as MIDI has one note-on: a play
  carries its place, number, a frame offset into the block and a
  `NonZeroU8` velocity. A control-side play starts at offset 0 and full
  velocity. A play and its voice say who started them, a `StartedBy`:
  the control side, with its play's number, or the sequencer. A control
  stop matches only its own number; marking a sequenced note by a
  number of 0 was dropped as a rule nothing in the code said.
  Velocity, not gain, so how it maps to level (linear for now) sits in
  one place.
- **Stealing ranks voices by the place's own start count,** not the id
  number, so a sequenced note is ranked too.
- **A voice reads its place's buffer each block;** an empty place ends
  its voices, and a place ends them when its buffer is replaced, since a
  playhead could be past the new audio's end. Loads and clears are taken
  in before the block's plays, so a play sent with a load starts on the
  new audio. A voice holding its own reference to the buffer was
  rejected: it could free it on the audio thread.
- **The mix is stereo, in blocks of 64 frames, clipped once, hard, last.**
  A master gain or limiter goes before the clip.
- **Inputs name capture channels and own none,** always a left and a
  right; a mono source names one channel twice. `Mono` and `Stereo` were
  dropped: they render the same. Every input with channels renders each
  block whether heard or not, so it can be recorded unmonitored. A change lands on a block boundary.
  Channels are the caller's to match to the device: one it lacks is
  silence, checked on the audio thread each block against the capture's
  width. A control-side check against a copied channel count, refusing
  with `NoSuchChannel`, was dropped. Channels are `u32`, so a pair always
  packs into one atomic. Monitoring is off at
  `create` and its own setting: changing or clearing channels leaves it as
  it was.
- **Recorders are places made at `create` that always exist,** as inputs
  are: `control.recorders().get(i)` hands out a borrowed view whose
  `record(tap)`, `record_at(tap, tick)` and `stop` store atomics. What a
  recorder records is its tap, and no tap is not recording, so there is
  no separate flag. Rejected: `arm` handing out an owned `Recorder` and
  `Drain` with a six-state lifecycle, and a bool beside the tap, which a
  block could read half changed.
- **A recorder's tap and start are one packed word,** so a change is one
  store and a block never reads half of one: the start tick in the low
  33 bits, one past a `u32` so all ones is none, the input index in the
  next 27, the kind of tap in the top 4. `create` panics past
  `MAX_INPUTS`, 2^27, a ceiling of the packing far above what capture
  channels and a block's time allow; compile-time asserts hold the
  packing to both limits. Rejected: the tap and start as two atomics read
  as a pair, which an overwrite passes through half changed; a status
  beside the tap with a take number; messages to a recorder the renderer
  owns; and a 128-bit atomic to keep an `f64` start.
- **A tap is a point in the render:** `MainOut` after the clip, or
  `Input(id)` after that input renders, monitored or not, before the next
  input overwrites the scratch. The renderer records at each tap point,
  and each recorder takes only its own. One call per block with the main
  out was rejected, as was gathering every source into its own buffer
  first. An input with no channels records silence. `record` or `record_at` on a recorder already
  armed or recording replaces what was set, in the same stream with no
  gap; refusing until stopped was rejected as the app's call to make.
- **Every recorder's audio goes through one ring of chunks.** A chunk is
  up to a block of one recorder's stereo pairs, labelled with its
  recorder and the frames lost before it, so a stopped recorder writes
  nothing and the ring holds no filler. It is sized for every recorder
  recording at once, `queue_length` frames each. Rejected: a ring and a
  drain per recorder, handed out and sent home; interleaved frames with
  a presence mask, which cannot start mid-block; a label on every pair,
  half again the size; and a ring of labels beside the audio.
- **One `Recordings` reads the ring,** owned by the caller on a thread of
  its own or on the control side. `drain()` is an iterator of chunks,
  the ones not read staying for the next call; a closure and copying into
  a buffer per recorder were rejected. `create` returns it in `Created`
  with the `Control` and `Renderer`; a three-tuple, a take from `Control`
  or the renderer, and a ring end the caller makes and passes in were
  rejected.
- **A full ring drops whole chunks, newest first,** and the frames lost
  ride on the recorder's next chunk in, so the app pads them and its
  frame count stays right; a recorder stopped while owing a count sends
  it on a chunk of no audio. If the ring stays full from a stop to the
  next record, the count lands on the new take.
- **The engine reports no timing; the app does the arithmetic.** Loop
  takes, a buffer always recording, and keeping the last pass are the
  app's, cutting by frame count from the pattern's length: a take starts
  on a known frame through `record_at`, and the app stops late and trims
  to the length it wants. A take length in the engine was left out as
  convenience only. Two takes on one recorder with no gap still read as
  one: chunks carry no take boundary yet.
- **`record_at(tap, tick)` starts a take on the frame its tick falls
  on,** the frame a note at that tick would play on; a tick already passed
  starts at the next block, and a tick waits while the clock is not
  running. The tick is a whole `TickPos`: a take starts on the PPQN grid,
  not between ticks. `record` stores no start, so it starts at once with
  or without the clock; tick 0 could not mean "now", since arming for
  bar 1 then pressing play needs it to wait. A
  `Start` enum with an optional length, a function per combination, a
  builder and a struct of start and length were rejected for one
  argument and the `_at` suffix std and tokio use.
- **`Config` is grouped by feature,** a struct each handed whole to its
  module's `create`: `InputsConfig`, `AudioConfig`, `RecordersConfig` and
  `PatternsConfig`, each with its own `Default`, at the top of its module.
  A struct inside one for a part of a feature was dropped with
  `VoicesConfig`: a voice count is one of audio's sizes. Sizes are checked
  where they are used, in `create`, which panics on a bad one. A flat list
  ordered by feature was rejected for leaving the grouping to the docs.
- **A queue's size is its `queue_length`,** and a queue that cannot
  take more refuses with `QueueFull`: the word every queue crate uses,
  naming the queue so it is not read as audio or places being full. Bare
  `Full`, `RingFull` (the mechanism) and `TooManyWaiting` were rejected.
  A feature with two queues names each for what it carries:
  `load_queue_length` and `event_queue_length`. The note pool, which is
  not a queue, runs `OutOfNotes`.
- **A count beside a collection says it is one:** `audio_count`,
  `step_count`. Sizes in `Config` and its
  feature structs keep plain plurals, since everything there is a
  size.
- **One module per feature,** its data, views and audio-thread part
  together; the format is one file too, and the crate is the engine,
  flat under `src/`. Split by thread was rejected: a change to a feature
  touches both sides.
- **Audio is split by thing, not by side.** `audio.rs` holds the public
  API and the wiring, and each part with work of its own is a submodule
  holding both sides of it: loading, events and the place, with a
  place's state and voice under the place. A file owns only what is in
  its own submodules and takes plain types from beside or above it, so
  each can be read alone. Rejected: a file for each side. Loading and
  events in one file was weighed and left: they work differently and
  have different users. How a module is laid out is in `docs/style.md`.
- **What two structs share is made in a `create` and handed to both;** a
  struct makes only what it alone holds. `place::create` makes each
  place's state with its two ends, so nothing outside the place can read
  or write one.
- **Time has a type for a moment and one for a length,** in each kind:
  `FramePos` and `FrameCount` for audio time, in `format.rs`, and
  `TickPos` and `TickCount` for music time, in `time.rs`: a place and a
  length on the grid named ahead, a whole `u32`, whose type is its
  limit: about 26 days in at 120 BPM, 3 at `MAX_BPM`. A wider tick
  behind a checked constructor and a `u48` crate were rejected: a longer
  reach no session needs, at the cost of a check on every tick. A moment
  plus a length is a moment, a moment less a moment is a length, and a
  moment over a length counts the lengths from tick 0; two moments do
  not add. One `Frames` and one `Tick` for both were dropped when the
  mix-up hid what a step search compared. Frame types wrap `usize` so
  they index buffers; `u64` was rejected for a cast at every index. A
  stereo pair of samples is a `StereoSample`, not a frame, so "frame"
  means only a moment of audio time. `time.rs` is its own file, with no
  sides, as patterns and recording use the tick types as well as the
  clock.
- **Ticks outside the clock are whole.** Fractional ticks, where a
  block's edges fall, are `f64` fields private to `clock.rs`; the
  sequencer and recording ask a `TickRange` with a `TickPos`. A
  `ClockPos` and `ClockDuration` pair for them, public in `time.rs`,
  was dropped once nothing outside the clock used it, and the type
  itself once its only job was labelling three fields beside a bpm. One
  `TickPos` for both was split from it when a recorder's start had to
  fit a packed word.
- **Pads are the caller's,** built over audio places and their voices;
  the engine has none.

### The clock

- **A musical clock on the audio thread, in ticks at 960 PPQN,** so a
  tempo change is heard from the next block by everything scheduled on
  it. A clock in frames was rejected: a tempo change would wait for the
  control side to resend what it scheduled. 960 splits into triplets and
  quintuplets, and a tick is finer than a press can be heard to land.
- **The clock's position is in fractional ticks, an `f64`,** since a
  block rarely begins on a whole tick. Its error never builds up, as the
  position is worked out each block from an exact frame count. Integer
  time for the clock, whole sub-ticks as Ardour's superclock or fixed
  point as CLAP's, was rejected for now: it needs a smallest unit and
  conversions, and fixes nothing a shared block edge does not; so was
  rounding the tempo's start to a whole tick, as blocks would overlap or
  leave a gap. What is scheduled ahead is a whole `TickPos`.
- **Each block the clock hands the renderer a `TickRange`:** the ticks
  from its first frame to just past its last, as VST3 and CLAP hand a
  plug-in its transport. It is half-open, and each block's end is stored
  as the next one's start, so every tick falls in exactly one block; a
  start and a length were rejected, since the sum can miss the next
  start by a rounding. It also carries the block's frame count and
  bpm, so a tick in it converts to a frame from the range alone;
  converting from the clock's own position was tried and dropped as
  hidden state. Its fields are private: a caller asks `frame_of` with a
  `TickPos`, and `first_tick` and `end_tick` for the whole ticks in it,
  its edges rounded up. A `has_passed` was dropped for comparing with
  `first_tick`, and edges handed out as `f64` for reading as whole ticks
  when they are not.
- **Only the clock module converts between audio and music time:** the
  clock turns frames to ticks each block, and `TickRange::frame_of` a
  tick back to the nearest frame of the block, through one
  `ticks_per_frame` so the two never drift apart. The sequencer narrows
  its step search from `first_tick` and `end_tick`, keeps a step only
  if `frame_of` places it, and passes the frame on. Which block a step plays in
  is decided by its tick alone, so it plays exactly once; only its frame
  is rounded. A tick in a block's last half frame is held on that block's
  last frame, at most a frame early. Shifting each block's window half a
  frame was dropped: worked out per block, the windows did not meet, and
  a step on a tie played twice or not at all. Rounding down was dropped
  too: float error put a step exactly on a frame one frame early.
- **The position is worked out from where the tempo last changed:** the
  tick where the current tempo began plus the frames since, so rounding never builds up
  between tempo changes. Adding each block's ticks was rejected for
  drift.
- **One clock, a state made at `create` that both sides hold,** with
  `start`, `pause`, `stop` and `set_tempo` storing atomics, so
  `control.clock()` is a shared borrow. A handle that stops on drop was
  rejected for plain verbs.
- **A pause keeps the position; a stop returns it to tick 0,** so a
  start after a stop plays from the top. The state is a running flag
  only the control side stores and a reset request `stop` sets, which
  the renderer takes back with a swap at its next block, before it
  checks running, so a stop and a start inside one block still go back
  to 0. Three states the control side stored, running, paused and
  stopped, were dropped for missing that. A reset count the renderer
  compares, keeping one writer per atomic, was weighed against the swap
  audio code more often uses; a command ring was rejected, as it can
  fill, needs `&mut` and leaves nothing to read back.
- **`TickPos`, `TickCount` and `PPQN` are public,** so a caller can
  write a step length or a start in ticks; fractional ticks are not.
- **A tempo is beats per minute, an `f64` the handle clamps** to
  `MIN_BPM` (20) through `MAX_BPM` (999), a NaN to the minimum, as a
  place's level is held; the state only stores it. The maximum bounds
  the ticks one block covers, and the minimum keeps a frame covering
  some ticks. A `Tempo` type validated when made, refusing a bad tempo
  with an error, was dropped: a caller could do nothing with the error
  but clamp. The clock starts at 120 BPM rather than taking one at
  `create`, since `set_tempo` before `start` covers it.

### Patterns

- **A step sequencer:** notes sit on steps, not at free ticks, so an edit
  is a store into a fixed grid and memory is set at `create`. Sorted
  notes at free ticks, swapped whole on each edit as DAWs do, were
  rejected for the swap.
- **Patterns are places made at `create` that always exist;** setting
  one stores into it, with no load, unload or lifecycle. Patterns built
  at load, and every pattern running in phase with the clock and only
  muted or unmuted, were rejected.
- **Step length, steps and notes per step are set once, the same for
  every pattern,** in `PatternsConfig`; the step length and count are
  read on the audio thread from `Patterns`. The step length is a
  whole `TickCount` and each step's tick a `TickPos`, scheduled on the
  grid as a recorder's start is, so a length between ticks, such as a
  septuplet at 960, cannot be set. A per-pattern or
  per-track length may come later as an override. A count of the tracks a pattern uses was rejected: an unused
  track is an empty one.
- **A pattern holds tracks, each naming one audio place,** set by its
  `AudioPlaceId` and stored as its index, or `NO_PLACE` while
  deactivated; no place has that number, so reading the track gives
  none. A track plays whatever its place holds now. A track's notes are slots, step after
  step, `notes_per_step` to each, in one flat list. A list per step and
  a linked list were rejected: the first for an allocation per step, the
  second for relinking that the renderer may be walking.
- **Notes live in one pool every pattern shares,** sized at `create` up
  to 65,535; a slot holds an entry's position or `u16::MAX` when empty,
  and an entry's velocity, a `NonZeroU8`, is 0 when free, found by
  scanning. Pools per track or per pattern were rejected for waste and
  index width, a free list for a second way of tracking.
- **Editing goes through borrowed views:**
  `control.patterns().get(p)?.track(t)?.cell(step, slot)?` then `set` or
  `clear`. A lookup by index returns `Option`, an operation that can fail
  returns `Result`, and a note is named by its cell, not by a key handed
  back. Owned handles were rejected, since nothing is held, and a
  `PatternIndex` newtype for adding little to a one-argument lookup.
- **A set writes its entry, then publishes the position with Release;**
  a clear empties the slot first, so a renderer mid-block finds velocity
  0 and plays nothing. An entry reused within that block can sound once
  on its old cell.
- **Pattern editing has no tests yet.**

### The sequencer

- **One pattern plays at a time,** as on an SP-404 or an Elektron: a
  pattern holds every track, and patterns are switched, not layered.
  Several patterns playing at once, each with its own start, was set
  aside as a bigger design with no caller.
- **A pattern always loops;** there is no loop flag. Steps are counted on
  from tick 0 and the count modulo the steps is the pattern's step, so
  the place in a pass comes from the clock alone. Playing once was
  dropped until a use for it turns up.
- **A change waits for the end of the pass, made on the audio thread:**
  `queue` and `stop_at_end` store a requested index in an atomic; the
  sequencer keeps the playing pattern
  itself and takes the request where a pass starts in a block, so the
  switch lands on that step's frame. A switch made on the control side
  was rejected, as it lands wherever its write falls between blocks.
  The playing pattern is a plain field, not shared, until something on
  the control side reads it.
- **The switch is settled before any event is handed out:** `events`
  takes the request into `playing`, then returns an iterator that only
  reads, each step playing the pattern from before the pass start or
  from it on. Writing `playing` inside the iterator was dropped: how
  much of it the caller read would decide what played next. The request
  is read once a block, so passes after the first in one block share it.
- **The sequencer hands audio the same events the control side does,**
  after the control side's, so a sequenced note steals last. It is not
  given the audio, so it only reads patterns and the clock.
- **Events come out as an iterator** the renderer loops over into audio:
  `sequencer.events(range)` reads the playing pattern through a
  read-only `Pattern` view over the `Patterns` it holds. The pattern gives the
  notes on a step, with no time or voice types; the sequencer makes each
  a play at its step's frame.
  A closure passed in was rejected, since it read as a hook for changing
  events; a buffer audio reads, for needing a capacity at `create`.
- **A pause or a stop ends the sequencer's notes:** each block the
  clock is not running, the renderer has every place end the voices
  `StartedBy::Sequencer`, and the voices played by hand sound on, as on
  hardware a stop sends the sequence's note-offs. A note cut this way is
  not chased on the next start. The sequencer keeping the ids of the
  voices it started was rejected, as those ids would flow back to it
  from audio; so was the clock's handle sending stops on the ring, which
  can fill and lands off the clock's block. Every stopped block is
  checked, not only the first, as the scan costs about what rendering
  the same slots does. It is a cut until there is an envelope.
- **A step plays in the block whose range holds its tick,** on its
  nearest frame, as the clock bullet says. "Player" was dropped as a
  name, since outside the pattern module it read as anything that plays.

### Process

- **One opinionated product with clean seams.** Build what the sampler
  needs when a step needs it; the public surface stays minimal and
  convenience arrives with a caller.
- **Nothing is settled by having been written.** A step is designed from
  its decision, and existing code changes to fit.
- **Tests wait for a design to settle;** until then a feature is checked
  by ear on its example.
- **cpal is pinned to master** for duplex streams, back to a release when
  0.19 ships.

## Later

Not planned yet; kept so they are not forgotten.

**Engine**
- Inputs, patterns, the sequencer and recording laid out as audio and
  the clock are: split by thing, the control side named as handles, and
  no `mod realtime`. Each is still one file with one set of names on
  both sides.
- Effects on the render side, heard live.
- Offline bounce: a renderer driven in a loop with timestamped requests.
- A level change ramped across its block, and a level above 1.0.
- An amplitude envelope on a place, attack and release, so a stop, an
  end point and a pause's or stop's end of the pattern's notes fade; a
  fixed fade-out was left for it.
- A kill that ends every voice at once, played by hand or sequenced, as
  a second stop does on hardware, once releases or effect tails would
  otherwise ring on.
- A step's own start and end over its place's, copied into the voice
  when its note starts and fixed for that note, and the same on a press,
  for one audio chopped across pads. A sounding note following an edit
  to its step is forgone.
- `set_points(start, end)` moving both in one call, and the points read
  back, when a caller needs them.
- A loop start of its own, so a voice plays in from the start and then
  goes round a later part; a crossfade at the seam, with the envelope.
- Busses, each a new tap point; master gain and limiter.
- A mono output device folding the stereo mix at the end (level
  undecided).
- Keeping the engine across a device switch: the callback hands the
  renderer back before its stream drops.
- Stream errors reported to the caller.
- A real-time rulebook, and a test allocator asserting `render` allocates
  nothing.
- A level meter and progress on a recording; saving one straight into
  loaded audio.
- `load` returning the place's `AudioPlaceId`, if callers keep taking it
  right after loading.
- A cleared or replaced buffer handed back to the caller rather than
  dropped, which would make `AudioBuffer` public.
- A take length in the engine beside `record_at`, ending on its frame
  even across a tempo change.
- A recording that starts itself at a threshold, or keeps pre-roll from
  before the press.
- `Recordings` dropped by the caller: the renderer still fills its ring;
  it could check rtrb's `is_abandoned` and stop.
- A voice's progress for a UI: a place's handle returning a snapshot for
  a `VoiceId`, `None` once ended, from a number and playhead the place
  publishes.
- The playing pattern read by the control side, for a UI showing it
  beside the queued one: the sequencer's field made a shared atomic.
- A pattern switched at once, mid-pass, as a verb beside `queue`.

**Hardware**
- An `i16` build, chosen at build time.
- The memory budget read from the device's configuration.
- `mlockall`, a cgroup reservation and no swap, set by the caller.
- Hardware monitoring on the codec.
