# Patched cpal

cpal at `40ff3adea81757326debba6b2befb747a6699d50`, the commit
`engine/Cargo.toml` and `desktop/Cargo.toml` pin, without `.github/`. The
root `Cargo.toml` swaps it in with `[patch]`. Delete this folder and the
`[patch]` once upstream fixes the spin below, or when moving off the pin.

## The fix

On ALSA, a duplex stream's worker busy-polls while one direction has a full
period and the other does not: `poll_for_duplex_period` returns `Pending`,
the worker polls both sides again, and the ready side makes `poll` return at
once. It is worst on virtual devices such as PipeWire's `default`, whose two
directions cannot be linked and drift apart.

The fix leaves a side with a full period out of the next `poll` (events 0, so
an error or hang-up on it still wakes the thread). Only
`src/host/alsa/duplex.rs` changes.

Measured on Fedora 44, PipeWire, `alsa:default`, 48 kHz, 512-frame periods:

| Duplex worker thread | Before | After |
|---|---|---|
| Silent stream, CPU | 24–80% | under 1% |
| Silent stream, `poll` calls | ~117,000/s | ~280/s |
| Desktop app playing, CPU | 12–15% idle | 1.7% |

Frames still arrive at 48,000 a second, with no stream errors.

## The diff

```diff
diff --git a/src/host/alsa/duplex.rs b/src/host/alsa/duplex.rs
index d23d96e..284a0ea 100644
--- a/src/host/alsa/duplex.rs
+++ b/src/host/alsa/duplex.rs
@@ -75,7 +75,11 @@ pub(super) fn duplex_stream_worker(
         }
         let result = match poll_for_duplex_period(&rx, stream, &mut ctxt) {
             Ok(DuplexPoll::Pending) => continue,
-            Ok(DuplexPoll::Recover) => recover_duplex(stream),
+            Ok(DuplexPoll::Recover) => {
+                ctxt.capture_full = false;
+                ctxt.playback_full = false;
+                recover_duplex(stream)
+            }
             Ok(DuplexPoll::Ready {
                 capture_status,
                 playback_status,
@@ -161,8 +165,14 @@ fn recover_duplex(stream: &DuplexStreamInner) -> Result<(), Error> {
 
 struct DuplexStreamWorkerContext {
     descriptors: Box<[libc::pollfd]>,
+    // The events ALSA asked for, so a side can be left out of a poll and put back.
+    events: Box<[libc::c_short]>,
     capture_range: std::ops::Range<usize>,
     playback_range: std::ops::Range<usize>,
+    // A side with a full period waits for the other: its descriptors are left out
+    // of the poll, or the poll returns at once while it stays ready.
+    capture_full: bool,
+    playback_full: bool,
     capture_buffer: Box<[u8]>,
     playback_buffer: Box<[u8]>,
     poll_timeout: i32,
@@ -214,16 +224,33 @@ impl DuplexStreamWorkerContext {
             .fill(&mut descriptors[playback_range.clone()])
             .expect("Failed to fill ALSA playback descriptors");
         debug_assert_eq!(filled, playback_count);
+        let events = descriptors.iter().map(|fd| fd.events).collect();
 
         Self {
             descriptors,
+            events,
             capture_range,
             playback_range,
+            capture_full: false,
+            playback_full: false,
             capture_buffer,
             playback_buffer,
             poll_timeout,
         }
     }
+
+    // Events 0 keeps a descriptor in the set but wakes only on POLLERR/POLLHUP,
+    // so an xrun or a disconnect on the waiting side is still seen.
+    fn leave_out_full_sides(&mut self) {
+        for (range, full) in [
+            (self.capture_range.clone(), self.capture_full),
+            (self.playback_range.clone(), self.playback_full),
+        ] {
+            for i in range {
+                self.descriptors[i].events = if full { 0 } else { self.events[i] };
+            }
+        }
+    }
 }
 
 #[expect(clippy::large_enum_variant)]
@@ -248,6 +275,7 @@ fn poll_for_duplex_period(
     stream: &DuplexStreamInner,
     ctxt: &mut DuplexStreamWorkerContext,
 ) -> Result<DuplexPoll, Error> {
+    ctxt.leave_out_full_sides();
     let res = alsa::poll::poll(&mut ctxt.descriptors, ctxt.poll_timeout)?;
     if res == 0 {
         for handle in [&stream.capture.handle, &stream.playback.handle] {
@@ -315,11 +343,15 @@ fn poll_for_duplex_period(
         }
         res => res,
     }?;
-    if capture_avail < stream.period_size as alsa::pcm::Frames
-        || playback_avail < stream.period_size as alsa::pcm::Frames
-    {
+    let period = stream.period_size as alsa::pcm::Frames;
+    ctxt.capture_full = capture_avail >= period;
+    ctxt.playback_full = playback_avail >= period;
+    if !(ctxt.capture_full && ctxt.playback_full) {
         return Ok(DuplexPoll::Pending);
     }
+    // Both are taken this pass, so both are polled for the next one.
+    ctxt.capture_full = false;
+    ctxt.playback_full = false;
 
     let capture_status =
         status_with_timestamp(&stream.capture.handle, stream.capture.timestamp_mode)?;
```
