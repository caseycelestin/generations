# Goals

What the generations project is meant to do on top of the engine. None of
it is built or planned yet; it is kept so it is not forgotten. The
engine's own plan is in
[engine/docs/roadmap.md](../engine/docs/roadmap.md).

## Printing

- A print is the committed render of effects heard live, stored as a new
  generation of the sample, with the previous one kept. Replayable
  recipes as presets after that.
- Generation tracking: the lineage of every sample as it is printed, and
  moving between generations.
- An offline bounce's output stored as a new root.

## Storage

- The project on disk, removed for now and in git: WAVs under a manifest,
  ids minted by the project, every write durable when the call returns,
  lineage as parent pointers. It returns, built on samples and a layout,
  when storage is needed.
- Storage tiers on hardware: the active project on eMMC, kept projects on
  the SD card; the project does not know.

## Arrangement

- Structuring sequences into a full piece.
