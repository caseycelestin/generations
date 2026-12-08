# Rules

## Style

`engine/docs/style.md` says how code is written: how a module is laid out, how a
function is ordered, what a comment says and where an example goes. All
code follows it.

## Roadmap

`engine/docs/roadmap.md` is the record of decisions that stand today. It changes in
the same step as the decision it records.

- One bullet per standing decision: what, why, and what was tried or rejected
  instead, in a sentence, not the full story. The history of how a shape was
  reached is in git.
- A reversed decision is deleted, not annotated.
- What is decided but not built says so.
- A deferred idea is removed once it lands.
- The architecture is documented in the crate, not repeated here.
