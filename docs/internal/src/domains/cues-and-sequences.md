# Cues, sequences, and tracking

{{#include ../includes/human-review-disclaimer.md}}

A sequence is an ordered list of cues, and a running sequence paints one layer in every render pass. To compute that layer, the engine renders the sequence's setup cue and then each cue it still retains, in order, so values from earlier cues can carry into later ones. That carrying is called tracking. The `cues` crate owns the whole path: the authored types a showfile stores, the runtime state built when a clip starts a sequence, the Go, Back, and Goto operations that move it, and the release that fades it out. Read this before you change how cues are stored, how a sequence advances, or what a sequence layer contains.

The examples use the [running example](../README.md#a-running-example): `First sequence` holds `Red`, which sets `Par 1` to full intensity and full red, and `Blue`, whose trigger is **Manual** so it waits for Go. The intensity of `Par 1` merges highest takes precedence (HTP), and its red, green, and blue merge latest takes precedence (LTP), as [priorities and merging](../concepts/priorities-and-merging.md) explains.

## The authored model

A showfile stores sequences and cues as separate objects. A sequence refers to its cues by unique ID (UID), and it embeds two extra cues of its own. The following diagram shows how the authored types nest:

```mermaid
flowchart TB
  accTitle: Authored cue and sequence types
  accDescr: A Sequence lists Cue UIDs as its steps and embeds a setup cue and a release cue. A Cue has body instructions and optional CueParts, which have their own instructions. Each BoundAssertionSet pairs a SpatialSelection with an AssertionSet, which maps attributes to ValueSources.
  sequence[Sequence] -- "steps (cue UIDs)" --> cue[Cue]
  sequence -- embeds --> builtin["setup_cue and release_cue"]
  cue -- body --> bound[BoundAssertionSet]
  cue -- parts --> part[CuePart]
  part -- instructions --> bound
  bound -- selection --> selection([SpatialSelection])
  bound -- assertions --> instruction[AssertionSet]
  instruction -- "values per Attribute" --> source{{ValueSource}}
```

A `Sequence` carries the following fields:

- `steps`, the cue UIDs in playback order. Cue IDs are scoped to their sequence, so two sequences can each have a cue 1. When the engine materializes a sequence, a step whose cue is missing becomes an empty placeholder cue with a `FollowPrevious` trigger, and the engine logs a warning. The placeholder keeps cue positions aligned with the authored steps, so a running chase flows through the gap. Step order is independent of cue numbers: new cues join the end, and the sequence editor can reorder steps.
- `setup_cue` and `release_cue`, two embedded `Cue` values that are not part of `steps`. The setup cue's values sit underneath every step. The release cue only supplies timing when the sequence stops. After cue and sequence edits, programmer stores, and show loads, `sync_release_cue_rows` gives the release cue one row per value-bearing step instruction, with the step's selection and values but none of its timing, so you can set release timing per fixture attribute.
- `default_timing`, a complete `Transition` that fills any timing a step cue leaves unset. [Timing and the override chain](timing.md) explains how timing resolves.
- `tracking_mode`, the tracking behavior that cues inherit.
- `wrap`, which makes Go on the last cue return to the first.
- `timebase`, a `Timebase` of `Seconds` or `Beats`, shown as **Timing** in the **Properties** panel for the **Sequence Editor**. A beat-timed sequence reads every trigger delay, fade, and follow time as beats, one authored second per beat.

A `Cue` holds its `trigger`, its timing (`transitions` and `transitions_by_attribute`), its body `instructions`, optional `parts`, and its tracking settings. A `CuePart` is a subset of a cue's instructions with its own timing, lookahead flag, and tracking mode. Anything a part leaves unset inherits from its cue. Parts fire at the same moment as their cue and render after the cue body, in part order. When the programmer stores into part 0, it writes the cue body.

An `AssertionSet` maps attributes to value sources. It can instead hold a `blueprint_application`, a live reference to a blueprint that the engine resolves each time it materializes the cue, so a blueprint edit reaches every cue that uses it. The assertion set also carries timing overrides and an optional color path.

### Triggers decide when a cue starts

A cue's `trigger` (`CueTriggerType`) controls entry into that cue, measured on the playback's clock:

| Trigger | When the cue starts |
|---------|---------------------|
| `Manual` | Only on Go, Back, or Goto. |
| `FollowPrevious` | When the previous cue's delays and fades finish. This is the default for a `Cue` built in Rust. |
| `AfterDelay(duration)` | The given time after the previous cue started. When wrapping from the last cue to the first, the wait is at least the last cue's duration. |
| `At(duration)` | The given time after the sequence started. |

The first cue is active as soon as the sequence starts, so its trigger only matters when the sequence wraps back to it. `Blue` waits for Go because its trigger is `Manual`.

### Value sources

Each attribute in an instruction has a `ValueSource`:

| Variant | Effect |
|---------|--------|
| `Inline(value)` | Sets one value on every selected fixture. |
| `Fanned { values }` | Spreads values across the selection. Two values make a linear fan, and three or more make an envelope with interpolated waypoints. |
| `Release` | Clears the tracked value for this attribute from this cue forward, so lower layers show through again. |
| `HoldPosition` | Keeps the tracked position value and opts it out of lookahead. |

`Release` is one of several meanings of "release" in the code. The [concept map](../concepts/concept-map.md#words-with-more-than-one-meaning) lists the others.

## Tracking modes and flags

Tracking decides whether a cue's values carry into later cues that don't set those attributes. Two types control it:

- `TrackingFlags` is a bit set with `HTP` (1) and `LTP` (2). The default enables both.
- `TrackingMode` is either `Inherit` or `Flags(flags)`. Sequences, cues, and cue parts each carry one.

A cue's effective flags resolve in this order:

1. The sequence's `tracking_mode` resolves first. `Flags` uses its flags, and `Inherit` falls back to the default flags.
1. The cue's `tracking_mode` resolves against the sequence's flags, so `Inherit`, the default for a cue, takes the sequence's flags.
1. Each part's `tracking_mode` resolves against its cue's flags. The cue body always uses the cue's flags.

The flags apply per parameter, by the parameter's merge rule. An HTP parameter tracks when the flags include `HTP`, and an LTP parameter tracks when they include `LTP`. New sequences from the web UI use `Flags` with both flags, and their step cues and release cue use `Inherit`.

In the running example, suppose `Blue` only stores red at 0% and blue at 100%. With the default flags, `Red`'s intensity at 100% tracks into `Blue`, so `Par 1` stays at full. If `Red`'s flags exclude `HTP`, its intensity doesn't track, because `Par 1` intensity merges HTP. Its green at 0% still tracks, so `Blue` contributes red, green, and blue, and intensity falls to whatever the lower layers or the fixture default give it.

Each part tracks its own values under its own flags. Within one cue, a later part's value replaces an earlier one's only when the later part's flags let it track. A part that doesn't track a parameter leaves the earlier tracked value in place: if the body sets pan to 30% and tracks, and part 2 sets pan to 90% without tracking, the cue shows 90%, and the next cue shows 30%.

A part's `lookahead` works the same way: when a part leaves it unset, the part uses its cue's lookahead setting.

## From authored data to runtime state

When a clip starts a sequence, the clip handlers spawn a playback entity with a `MaterializedSequence` component next to the instance components, such as `InstanceId` and `InstanceClock`. Materializing means resolving each cue's selections, blueprints, and color paths into concrete values per fixture parameter. A `MaterializedCue` holds those values in a layer, with a `MaterializedTransition` for each value.

```mermaid
flowchart TB
  accTitle: Materialized sequence state
  accDescr: A MaterializedSequence holds cue snapshots, a materialized setup cue, a materialized release cue, and a contiguous prefix of materialized step cues. Runtime fields record the current position, the retained composition order, and each cue's activation position.
  stored[(Sequence and cue snapshots)] -- materialize --> mseq[MaterializedSequence]
  mseq --> setup[Setup MaterializedCue]
  mseq --> prefix["mcues: materialized prefix of steps"]
  mseq --> release[Release MaterializedCue]
  mseq --> runtime["position_index, composition_order, cue_activation_positions"]
```

The step cues materialize lazily. Starting a playback materializes only cue 1. Go, Back, and Goto extend the contiguous prefix through their target before they move. A sequence materializes every remaining cue only when lookahead needs a later position value. Before materializing a step cue, the engine places the sequence's default timing underneath the cue's own timing. The setup and release cues materialize without it.

The runtime fields that drive playback are:

| Field | Purpose |
|-------|---------|
| `position_index` | The current cue, as a zero-based index into the steps. |
| `composition_order` | The retained cues, from oldest to newest. Rendering walks this list. |
| `cue_activation_positions` | The clock position where each retained cue became active. |
| `playback_start_position` | The clock position where the playback started. `At` triggers count from here. |
| `render_prefix_cache` | Rendered state for the stable start of `composition_order`. |
| `last_rendered_layer` | The most recent output, which release freezes. |
| `release_layer` | The frozen output that the sequence renders while it releases. |
| `departed_values` | Values of fixtures that left a group, while they release. |

All of these positions are source-local: they come from the playback's `InstanceClock`, which runs at the playback's own speed and can be repositioned by a timeline. The `activation_time` fields hold host wall-clock time and only feed the status that the UI shows.

A beat-timed sequence's positions count beats instead of seconds. `sync_sequence_instance_timebase` copies the sequence's `timebase` onto the playback entity, and the clip playback clock system in the `clips` crate then switches a live playback's clock to the `InstanceClockSource::Tempo` source, which advances one source second per beat of the show tempo. Taps, nudges, and tempo changes therefore move every beat-timed playback together. Because the copy follows rematerialization, switching a running sequence between Seconds and Beats takes effect while it plays.

> [!NOTE]
> The **Cue Editor** shows a cue's own times in seconds even when the cue belongs to a beat-timed sequence, where playback reads them as beats.

A materialized cue holds values resolved from the cue, the blueprints and color paths it uses, the groups it selects, and the patch. When one of those changes while a sequence runs, `rematerialize_cues_after_input_changes` reads the `ObjectChanged` messages and rematerializes only the cues that refer to a changed object. The rebuilt cues keep their activation and release positions, so a running fade continues with the new values.

A sequence edit only reconciles playbacks of that sequence, and skips playbacks that are releasing, because their release fade runs from a frozen snapshot that rebuilding would discard. Programmer stores, cue edits, release cue row sync, the publication of change messages, and rematerialization all run in order in the same pass of the `ApplyCommands` schedule, so a stored cue reaches a running playback in the same update.

Cue preview in the **Sequence Editor** uses the same types at priority 126. It spawns a standalone `MaterializedCue` or a `MaterializedSequence`.

## How a sequence plays

The following state diagram shows `First playback` moving through `First sequence`:

```mermaid
stateDiagram-v2
  accTitle: Playback states of First sequence
  accDescr: Starting First playback enters Red. Go moves to Blue. Back or Goto 1 returns to Red. Go on Blue changes nothing because wrap is off. Stop, or the end of the sequence when the clip deactivates on sequence end, starts the release. The playback is removed when the release completes.
  [*] --> Red: Start First playback
  Red --> Blue: Go
  Blue --> Red: Back or Goto 1
  Blue --> Blue: Go with wrap off
  Red --> Releasing: Stop
  Blue --> Releasing: Stop or sequence end
  Releasing --> [*]: Release complete
```

Three things move a sequence between cues:

- **Go and Back.** A clip command such as `clip 1 go` reaches the clip handlers, which pass a `SequencePlaybackOperation::Go` or `Back` to the running playback. The handler runs in the `EventHandling` set of the `ApplyCommands` schedule, extends the materialized prefix, and moves the position, anchoring the new cue at the clock's current position. Go on the last cue does nothing unless `wrap` is on, and Back on the first cue does the same. [From command to state change](../engine/command-path.md) follows a command along this path.

  While the show's launch quantize mode is on, a live Go, start, or stop doesn't reach the playback at once. `forward_clip_ingress_actions` in the `clips` crate holds it in `ArmedLaunches` and releases it once the show tempo reaches the next beat or bar, or when a **Launch armed clips now** action fires everything waiting. Clip commands from the web UI, fader buttons, boards, MIDI, OSC, and the command line wait this way. A press that lands within 0.05 beat after a beat or bar fires at once. Timelines, flows, macros, held Flash and Swop buttons, and fader moves that start or stop a clip never wait. Command actions a timeline runs carry the `InternalDeskAction` origin, and the command tracker marks each statement a macro runs, so both skip quantize. Loading a show drops every armed launch and reports each one as failed with `clip.launch_dropped`.
- **Goto.** A clip goto names its target as a `GotoCue`: the cue's UID (saved actions and timelines), its number in the clip's sequence (`clip 1 goto 5`), or a step of the sequence (`clip 1 goto step 3`, and engine-internal replays such as a backup server following its primary). The clip handler resolves the target to the step that plays the cue now, so a saved goto keeps landing on the same cue after the sequence is reordered or renumbered, and fails when the cue is no longer in the clip's sequence. It then passes `SequencePlaybackOperation::Goto`, which jumps to that position. The operation can carry a `PlaybackReconstructionTiming`, which also resets the playback clock. A timeline uses this to place a cue at an exact point in its own time; its planner resolves each jump's cue to a position the same way when it plans.
- **Automatic triggers.** In each render pass, `advance_sequences` checks whether the next cue's trigger is due. It advances as many cues as are due, up to 10,000 in one tick, and anchors each cue at the exact position where it became due rather than at the frame's time. Follow chains therefore keep exact timing at any frame rate. A wrapping sequence whose cues all take zero time would come due again at the same position forever, so when a wrap back to cue 1 would complete a cycle that took no time, the sequence holds on its last cue instead. Seek replay for timelines uses the same check, `sequence_wraparound_is_zero_length`.

A cue's duration for these triggers is the longer of its materialized delay plus fade and its authored timing, so an empty cue with a 2-second fade still waits 2 seconds.

A non-wrapping sequence ends once its last cue and the cues it retains have finished their transitions. If every clip attached to the playback has the **Deactivate on sequence end** option, the playback starts releasing. When none of those clips auto-releases, the engine first copies the sequence's output into the manual assertion layer at priority -127, so the look stays after the playback ends.

### Go keeps the retained order, Back and Goto rebuild it

`composition_order` decides which earlier cues still contribute. Go moves the entered cue to the newest end of the list and leaves the other retained cues in place. Back and Goto reset the list to every cue from the first through the target, in cue order.

Rebuilding the list is how jumping computes tracked values. After `Goto 5`, the sequence renders cues 1 to 5 in order, and each earlier cue contributes the values its tracking flags allow. The result matches playing the cues in order, without replaying their timing.

### Seek and replay for timelines

A timeline that seeks, or starts playback partway through a song, needs the sequence state at that moment without playing everything before it. The `playback-planner` crate defines the planning contracts, such as `PlannedPlaybackInterval` with its list of Go, Back, Goto, and Stop interventions. The planner works in two steps:

1. `SequenceTimelineSeekPlayback` replays those interventions and the automatic triggers between them on step timings alone. It produces a target cue position and the position where that cue started, without materializing anything.
1. `spawn_reconstructed_sequence_for_clip` materializes the sequence and calls `set_position_reconstructing_prefix_at_playback_position`. That walks back from the target while each cue was entered by an automatic trigger, and gives each one the activation and release positions it would have had. The walk stops at the first cue with a `Manual` trigger.

A beat-timed sequence on a timeline counts beats at the timeline's tempo. The timeline systems pass its beats per second to `SequenceTimelineSeekPlayback::with_source_scale`, so the replay converts timeline seconds into sequence beats. Lookahead, seeking, and Stop Clip use the same conversion.

> [!WARNING]
> Reconstruction retains only the cues back to the nearest manual boundary, while a live Goto retains every cue from the first. A timeline that seeks into `Blue` retains only `Blue`, because `Blue`'s trigger is `Manual`. Values that `Red` would track into `Blue` aren't in the reconstructed layer.

## How the sequence paints its layer

`MaterializedSequence::to_layer_at_clock` builds the layer. In the `LayerGeneration` set, four systems run in a chain: `advance_sequences`, a command flush, `release_materialized_sequences`, and `paint_materialized_sequences`. The paint system calls `to_layer_at_clock`, adds lookahead assertions, and inserts the result as the entity's `Layer` together with a `LayerCompositingContext` that holds the clock position. [The frame loop](../engine/frame-loop.md) shows where `LayerGeneration` runs.

```mermaid
flowchart TB
  accTitle: Rendering a sequence layer
  accDescr: A releasing sequence returns its frozen release layer. Otherwise the setup cue renders first. The visible pass renders retained cues in composition order with live transitions. Release markers then remove their parameters. The result is cached for the stable prefix.
  start([to_layer_at_clock]) --> releasing{Releasing?}
  releasing -- yes --> frozen[Return the frozen release layer]
  releasing -- no --> setup[Render the setup cue]
  setup --> visible[Visible pass over composition_order]
  visible --> markers[Apply Release markers]
  markers --> cache[Update the retained-prefix cache]
```

The setup cue renders first, onto an empty base, so its values sit at the bottom of the sequence layer.

The visible pass renders the output you see. For each retained cue, it renders the cue body and then each part, in order, against a running base built from the setup cue and the cues before it. The current cue's values always enter the layer. An older retained cue's values enter only where the flags of the body or part that set them allow. Every rendered cue still updates the running base, so the next cue fades from what the earlier cues showed even when their values don't track.

Fades in a sequence run inside the sequence. Each value fades from the sequence's running base, or from the parameter's default value when nothing earlier in the sequence set it. The sequence then hands the compositor a value whose fade-in is already applied.

After the visible pass, the sequence applies the `Release` markers of all retained cues. A marker removes its parameter from the layer once the instruction's delay has passed. The fade time doesn't apply, so the value leaves at once and lower layers show through.

### The retained-prefix cache

Rendering every retained cue in every frame gets expensive in long tracking sequences. The render prefix cache, `RenderPrefixCache`, stores the rendered state after the longest start of `composition_order` whose cues have finished their transitions. The next render reuses that state and renders only the cues after it. When the cache covers the whole order, rendering returns the cached layer directly.

A cache entry is valid only for clock positions at or after the position where it was built, and only while `composition_order` still starts with the cached cues. Navigation, priority changes, rematerialization, and a setup cue that is still fading all drop the cache.

> [!WARNING]
> If you add state that changes what a sequence renders, call `invalidate_render_prefix_cache` wherever that state changes. Otherwise the sequence keeps painting the old output for the cached cues.

### Activation time of sequence layers

The compositor orders layers of equal priority by their activation time. When the painter repaints a sequence layer, whether newly built or returned from the cache, it copies the activation time of the layer it replaces. Equal-priority sequences and FX therefore stack in the order they started. [Priorities and merging](../concepts/priorities-and-merging.md#layers-stack-from-lowest-to-highest-priority) describes how equal-priority layers stack.

## Release

Stopping a clip, or reaching the end of the sequence as described earlier, adds a `ReleaseMarker` to the playback entity. In the next pass, `release_materialized_sequences` advances any automatic triggers up to the release position, renders the sequence there, and freezes that output as `release_layer`. From then on, the sequence renders only the frozen layer while its values fade out.

The release cue supplies the fade timing for each frozen value:

1. If the release cue has instructions for that parameter, their timing applies.
1. If the release cue has no instructions, its cue-wide timing applies, but only when the timing for the parameter's direction is set explicitly.
1. Otherwise the value has no release fade and drops out as soon as the release starts. When the release cue has its own nonzero timing, the releasing playback still lasts at least that long.

HTP parameters use the release cue's out timing, and LTP parameters use its in timing. LTP values on a fixture also wait until that fixture's HTP intensity has finished releasing, so color and position don't visibly change while the light fades. A new sequence's release cue has no timing, so stopping `First playback` removes its values at once.

When every release transition has finished, plus a 10-millisecond grace period, `despawn_materialized_sequences` removes the playback entity.

### Fixtures that leave a group

Taking a fixture out of a group releases it from every running sequence that lit it through that group. The rest of the sequence keeps playing.

The fixture fades from the value it showed when the group changed, with the timing the release cue gave it at that moment. The release cue selects the same groups, so its timing for the fixture is gone once it is rebuilt. That is why the engine keeps the look and its release timing from just before the change. Without release timing the values drop out at once, as they do when the sequence stops.

A parameter that another cue in the sequence still tracks goes back to that cue's value instead. If the fixture returns to the group while it fades, it gets its cue value again. Only group changes release this way: removing a fixture from a cue's own selection drops its values at once.

The releasing values stay in the sequence's layer. Each has a transition that is marked released, which the compositor fades out even though the layer itself isn't releasing.

## In the code

| Concept | Where to look |
|---------|---------------|
| `Sequence`, `Cue`, `CuePart`, `TrackingMode`, and `TrackingFlags` | `crates/cues/src/cue.rs` |
| `AssertionSet` and `BoundAssertionSet` | `crates/engine/src/assertions.rs` |
| `ValueSource` | `crates/common/src/value_source.rs` |
| `CueTriggerType` and trigger timing helpers | `crates/common/src/transitions.rs` |
| `MaterializedCue` and cue materialization | `crates/cues/src/materialized_cue.rs`, `crates/cues/src/materialized_cue/materialization.rs` |
| `MaterializedSequence` and lazy prefix materialization | `crates/cues/src/materialized_sequence.rs`, `crates/cues/src/materialized_sequence/materialize.rs` |
| Go, Back, Goto, triggers, and prefix reconstruction | `crates/cues/src/materialized_sequence/navigation.rs` |
| Sequence playback operation handlers | `crates/cues/src/events/instance.rs` |
| Systems that advance, paint, release, and despawn sequences | `crates/cues/src/materialized_sequence/systems.rs` |
| Visible rendering pass and Release markers | `crates/cues/src/materialized_sequence/rendering/` |
| Tracking policy and `Release` markers | `crates/cues/src/materialized_sequence/tracking.rs` |
| Retained-prefix cache | `crates/cues/src/materialized_sequence/rendering/cache.rs` |
| Sequence release | `crates/cues/src/materialized_sequence/release.rs` |
| Release cue rows and `sync_release_cue_rows` | `crates/cues/src/release_cue_rows.rs`, `crates/cues/src/events/sequence_crud.rs` |
| Release of fixtures that leave a group | `crates/cues/src/materialized_sequence/departures.rs` |
| Changes that make a materialized cue out of date | `crates/cues/src/cue_input_changes.rs` |
| Rematerialization after changes | `crates/cues/src/materialized_sequence/rematerialize.rs` |
| Seek replay for timelines | `crates/cues/src/sequence_planning.rs` |
| Planning contracts and `PlaybackReconstructionTiming` | `crates/playback-planner/src/lib.rs` |
| `InstanceClock`, `InstanceClockSource`, and `Timebase` | `crates/instances/src/lib.rs` |
| Tempo clock for beat-timed playbacks | `crates/clips/src/playback/clocks.rs` |
| Launch quantize and `ArmedLaunches` | `crates/clips/src/launch_quantize.rs`, `forward_clip_ingress_actions` in `crates/clips/src/playback/clip_events.rs` |
| Beat conversion for timeline sequences | `crates/timeline/src/systems/planner_adapter.rs`, `crates/timeline/src/systems/planned_cues.rs`, `crates/timeline/src/systems/seek/sequence.rs` |

## Related topics

- [Timing and the override chain](timing.md)
- [Priorities and merging](../concepts/priorities-and-merging.md)
- [The frame loop](../engine/frame-loop.md)
- [Crate map](../architecture/crate-map.md)
- [Cues and timing](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/src/user-guide/cues.md) in the user manual
