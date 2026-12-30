# Laser layer identity and ownership

{{#include ../includes/human-review-disclaimer.md}}

The [laser implementation plan](lasers.md) calls for two independently animated instances of a shared pattern. Store an ordered layer list against the projector fixture UID. Each layer owns a stable `LayerId`, a typed `PatternId` reference and its own control defaults. Both IDs use the compact UUID strings already used for Board elements. Reordering changes drawing order alone. Duplicating an instance allocates a fresh layer ID and retains its pattern reference.

The current implementation stores named procedural patterns and projector assignments in the showfile's `laser_library` section. The engine validates references and control ranges. Each instance owns an intensity, an angular phase in degrees and a signed rotation rate in rpm. Editing a shared pattern updates its instances. Removing a fixture leaves its stack available for undo until the operator explicitly clears the assignment.

The programmer records a discrete LayerMode switch. A cue using that mode follows the current projector stack. Per-layer cue assertions and FX targeting remain planned. The Visualizer evaluates rotations from a common page clock. Timeline seeks, cue restarts and different clients do not currently share a show-time phase.

## Desk integration

Using one fixture element per layer would reuse the existing element selector. It would also couple creative edits to fixture parameter rebuilds and leave us needing a separate typed pattern reference. Choose projector-owned records instead. This keeps the patch stable at the cost of extending the programmer, cue and FX target model with a layer ID.

1. **Patch.** Follow `crates/fixtures/src/fixture_events` and `FixtureDataProviderExt` to create ordinary projector parameters such as intensity. Leave the projector without DMX destinations. Keep layer membership separate from the fixture profile.
2. **Record.** Address each control by projector UID, layer ID and control key. A cue stores only its assertions. An omitted key tracks the previous assertion. A release removes the override and reveals the next source or layer default. Pattern selection is a discrete reference. Use desk priority and latest-takes-precedence for competing selections. Numeric controls such as phase can fade and receive FX independently.
3. **Evaluate.** Follow the [render schedule](../engine/frame-loop.md) in `crates/engine/src/lib.rs`. Generate cue, FX and programmer contributions in `LayerGeneration`, merge in `Compositing` and read fixture values after `OutputProcessing`, including targeted masters and park. Apply the resulting projector intensity once. Publish immutable layer state to workers independently of DMX encoding. The throttled fixtures layer-stack feed reports desk assertions and cannot serve as the laser clock.
4. **Save and restore.** Save each pattern once. Load pattern definitions, then projector layers, then dependent assertions. Audit pattern and layer references through `crates/references` before publishing a complete revision. Abort a destructive edit if dependents have no explicit resolution. A broken loaded reference inhibits the projector. Never silently retarget by position. Restore deleted objects and dependent changes together on undo.

## Board precedent

`BoardsPlugin` registers a shared provider, commands, inverse edits and client feeds. In `crates/boards/src/undo.rs` an element edit captures the previous Board. The contributor in `crates/showfile/src/contributors/boards.rs` saves definitions in stable order and restores them during `ImportDefs`. Mirror that lifecycle for pattern assets and capture the previous projector stack for layer edits. Preserve drawing order within the stack.

`webui/state/layout-switcher.ts` keeps the active Board workspace local to the session while retaining the named layout underneath. Use the same lifecycle for the Designer. Changing the active draft or leaving the workspace must have no effect on live playback.

## Integration test

Use two layers sharing one fan at phase offsets of zero and half a turn. Apply an FX to the second, override the first with a different pattern in the programmer and reorder them. Confirm that the next cue tracks the correct targets and releasing the programmer restores the fan. Save and reload. Verify a referenced pattern cannot be silently removed, then explicitly remove its uses and undo the change. Compare the restored identities, ordering and evaluated controls with the originals.
