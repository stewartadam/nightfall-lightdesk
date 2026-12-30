# Laser layer identity and ownership

{{#include ../includes/human-review-disclaimer.md}}

The [laser implementation plan](lasers.md) calls for two independently animated instances of a shared pattern. Store an ordered layer list against the projector fixture UID. Each layer owns a stable `LayerId`, a typed `PatternId` reference and its own control defaults. Both IDs use the compact UUID strings already used for Board elements. Reordering changes drawing order alone. Duplicating an instance allocates a fresh layer ID and retains its pattern reference.

The current implementation stores named procedural patterns and projector assignments in the showfile's `laser_library` section. The engine validates references and control ranges. Each instance owns an intensity, an angular phase in degrees and a signed rotation rate in rpm. Editing a shared pattern updates its instances. Removing a fixture leaves its stack available for undo until the operator explicitly clears the assignment.

The programmer records a discrete LayerMode switch. **Apply layers** selects the current projector stack. **Live pool** can override an individual layer's pattern reference, angle, rotation rate and gain. Clear values releases those edits to the underlying cue. A cue records typed overrides in `laser_layers` alongside its ordinary fixture instructions. Cue parts use the same representation. Replace, merge, update and remove match fixture UID, layer ID and control. A programmer edit never rewrites the pattern defaults.

The playback publisher resolves retained sequence cues, standalone cues and live programmer edits for projectors in layer mode. It uses the sequence's actual retained order and LTP tracking flags. It sends a new effective library on source changes. A broken reference suppresses the affected stack. The editor checks cue and part references before removing a layer or pattern. The simulation and visualizer read the same winning projector clock sampled at composition. A paused clock can have fresh publications. A publication gap of 500 ms blanks preview and latches a simulation fault.

The Live pool records the selector and its sparse edits in a single programmer command. Playback starts from the sequence setup cue, respects the delay of the materialized selector in each part and checks that a part tracks LTP before carrying it forward. Each recorded layer control cuts at the selector's activation time.

**Current limits.** Layers on a projector share the LayerMode owner's time. The live programmer uses session time. Timed intensity, RGB, zoom and aim transitions and Step FX operate on projector controls. Independent layer FX, continuous integration of speed changes and separate per-layer time origins still require dedicated scheduling.

## Phase 0 prototype

`nightfall_laser_model::playback` models an ordered batch of sparse `LayerAssertion` records. The wire format uses compact fixture and layer UUIDs and a tagged value. For example, a pattern change carries a `PatternId` and a release names just the control being released. Save the assertions with their owner. Rebuild the transient `LayerTrack` for each source by replaying those batches in cue order, including on seek. A failed edit leaves the previous track intact.

Resolve a validated library and active tracks with `LaserLibrary::resolve_layers`. Order tracks by ascending desk priority and activation order. The latest assertion wins independently for each control. Releasing a control in the programmer reveals the next active source, while releasing an entire source drops its track. Missing references fail evaluation even when hidden by a later override. The prototype copies a library to model a revision boundary. Keep that work off the per-point path.

The tests in `crates/laser-model/src/lib.rs` use two projectors with matching local layer IDs. They exercise a sampled FX phase, a programmer pattern override, tracking, selective release, reordered layers, JSON restoration, invalid edits and reconstruction at the same show position. Run `cargo test -p nightfall-laser-model`. These tests cover the portable model only. Desk commands, actual FX generation, savefile contributors and the playback clock require separate integration tests.

## Desk integration

Using one fixture element per layer would reuse the existing element selector. It would also couple creative edits to fixture parameter rebuilds and leave us needing a separate typed pattern reference. Choose projector-owned records instead. This keeps the patch stable at the cost of extending the programmer, cue and FX target model with a layer ID.

1. **Patch.** Follow `crates/fixtures/src/fixture_events` and `FixtureDataProviderExt` to create ordinary projector parameters such as intensity. Leave the projector without DMX destinations. Keep layer membership separate from the fixture profile.
2. **Record.** Address each control by projector UID, layer ID and control key. A cue stores only its assertions. An omitted key tracks the previous assertion. A release removes the override and reveals the next source or layer default. Pattern selection is a discrete reference. Use desk priority and latest-takes-precedence for competing selections. Numeric controls such as phase can fade and receive FX independently.
3. **Evaluate.** Follow the [render schedule](../engine/frame-loop.md) in `crates/engine/src/lib.rs`. Generate cue, FX and programmer contributions in `LayerGeneration`, merge in `Compositing` and read fixture values after `OutputProcessing`, including targeted masters and park. Apply the resulting projector intensity once. Publish immutable layer state to workers independently of DMX encoding. The throttled fixtures layer-stack feed reports desk assertions and cannot serve as the laser clock.
4. **Save and restore.** Save each pattern once. Load pattern definitions, then projector layers, then dependent assertions. Audit pattern and layer references through `crates/references` before publishing a complete revision. Abort a destructive edit if dependents have no explicit resolution. A broken loaded reference inhibits the projector. Never silently retarget by position. Restore deleted objects and dependent changes together on undo.

## Engine boundaries and time

Keep layer instructions alongside the owning cue or cue part. The existing `BoundAssertionSet` pairs a spatial selection with an `AssertionSet` keyed by fixture attribute. That key cannot distinguish two instances of a pattern. Keep sparse typed instructions with the live and blind programmer buffers separately, and resolve group selections to explicit target IDs before recording. Honor the sequence's resolved tracking flags when deciding whether to carry the prior track forward.

The sequence and cue materializers, FX painter and programmer painter all run in `LayerGeneration`. Collect contributions there and order them explicitly at compositing time. Bevy system execution order within the set cannot establish desk priority. Apply sampled FX values to the intended numeric control, never to a pattern reference.

For timeline-owned playback use `MaterializedTimeline::get_playback_position` after `ClockUpdate`, observing the timeline start offset, pause, loop, seek and stop policies. Live sources need their own activation anchor. `LaserLayer::phase_at` evaluates a constant-speed segment in degrees from elapsed show time, including reverse rotation. A speed change starts a new segment anchored to the phase at that instant. For a linear speed fade integrate its average speed over the elapsed part of the fade. Reconstruct the same anchors on seek. Publish the resulting phase and time origin to clients together. A paused or reversed show clock never extends a publication's monotonic freshness deadline.

## Board precedent

`BoardsPlugin` registers a shared provider, commands, inverse edits and client feeds. In `crates/boards/src/undo.rs` an element edit captures the previous Board. The contributor in `crates/showfile/src/contributors/boards.rs` saves definitions in stable order and restores them during `ImportDefs`. Mirror that lifecycle for pattern assets and capture the previous projector stack for layer edits. Preserve drawing order within the stack.

`webui/state/layout-switcher.ts` keeps the active Board workspace local to the session while retaining the named layout underneath. Use the same lifecycle for the Designer. Changing the active draft or leaving the workspace must have no effect on live playback.

## Integration test

Use two layers sharing one fan at phase offsets of zero and half a turn. Apply an FX to the second, override the first with a different pattern in the programmer and reorder them. Confirm that the next cue tracks the correct targets and releasing the programmer restores the fan. Save and reload. Verify a referenced pattern cannot be silently removed, then explicitly remove its uses and undo the change. Compare the restored identities, ordering and evaluated controls with the originals.
