# Rules

## Style

`engine/docs/style.md` says how code is written: how a module is laid out, how a
function is ordered, what a comment says and where an example goes. All
code follows it.

## Decisions

What shapes the whole project is in `README.md`, under "How it is built"; what
shapes the engine is in `engine/README.md`, under "What shapes it". Each changes
in the same step as the decision it records.

- One bullet per decision that shapes work still to come, in a sentence or two.
  The history of how a shape was reached is in git; the architecture is in the
  crate.
- A reversed decision is deleted, not annotated.
- No plan or backlog is kept: what the app needs next decides the next work.
