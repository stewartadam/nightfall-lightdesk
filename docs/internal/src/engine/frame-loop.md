# The frame loop

{{#include ../includes/human-review-disclaimer.md}}

The engine is a Bevy app, and one frame is one call to Bevy's `App::update`. Every frame applies the commands and input that arrived since the last one. Most frames also run a render pass, which advances playback clocks, builds layers, merges them, applies masters, and hands DMX to the output transports. A frame limiter sleeps between frames so that render passes finish just before the DMX output workers send, and wakes the engine early when a command arrives. This page retells [how a show becomes light](../concepts/show-to-light.md) with that machinery visible, following the same running example through each schedule and system set.

The order of these stages, and the rules that keep them apart, decide whether your system sees a command in time, whether its output reaches the lights in the same frame, and whether it silently misses input. Read this page before you add a system that touches playback or output.

## Terms this page uses

The earlier parts of the guide avoid Bevy vocabulary. This page uses the following terms:

- A **system** is a Rust function that the engine calls once per frame with access to the Bevy world's components and resources.
- A **schedule** is an ordered collection of systems that runs as a unit. Bevy runs a fixed list of schedules in each frame, such as `First`, `PreUpdate`, `Update`, `PostUpdate`, and `Last`.
- A **system set** is a named group of systems inside a schedule. Plugins order whole sets against each other, so a plugin crate places its systems by joining a set instead of naming another crate's functions.
- A **message** is a typed notification that one system writes and others read later, such as a `CommandEnvelope` or an `EngineOperationEnvelope`. [Control layers](control-layers.md) explains how commands become operations.
- A **render pass** is the part of a frame that computes and sends output. It is a custom schedule called `Render`.

## One frame at a glance

Each frame runs the same three stages in order. The render stage runs only when sufficient time has passed and the frame limiter marks the frame as a render pass:

```mermaid
flowchart TB
  accTitle: The stages of one engine frame
  accDescr: Update applies commands and input. If the frame renders, the Render schedule computes and sends output. PostUpdate acknowledges commands, and the frame limiter sleeps until the next frame.
  update["Update: apply commands and input"] --> decide{Render pass?}
  decide -- yes --> render["Render: clocks, layers, merge, masters, output"]
  decide -- no --> post
  render --> post["PostUpdate: command feedback, then the frame limiter sleeps"]
  post -.-> update
```

`Update` and `PostUpdate` are standard Bevy schedules. `Render` is Nightfall's own schedule. The engine inserts it into Bevy's main schedule order right after `Update`, so a render pass always sees everything that `Update` applied in the same frame, and `PostUpdate` always sees what the render pass changed.

The frame limiter, which the framepace crate provides, runs after `CommandFeedbackEgress` at the end of `PostUpdate`. It sleeps until the next frame should start and decides whether that frame renders. The rest of this page walks through the three stages, then explains the limiter's timing.

## Update applies commands and input

`Update` runs in every frame, whether or not the frame renders. Commands pass through a fixed pipeline. The middle of it, from expansion to the domain handlers, is its own schedule, `ApplyCommands`, which `Update` runs from the `CommandApplication` set:

```mermaid
flowchart TB
  accTitle: System sets in the Update and ApplyCommands schedules
  accDescr: In Update, InputHandling drains commands and input from the hosts and ActionInvocationHandling dispatches bound actions. CommandApplication then runs the ApplyCommands schedule, where PendingCommandExpansion rewrites wrapper commands, PendingCommandProcessing captures undo and dispatches commands as messages, and EventHandling applies them to world state. Back in Update, ResyncHandling resends state to clients that asked for it.
  input[InputHandling] --> actions[ActionInvocationHandling]
  actions --> apply
  subgraph apply[CommandApplication runs ApplyCommands]
    expand[PendingCommandExpansion] --> process[PendingCommandProcessing]
    process --> events[EventHandling]
  end
  apply --> resync[ResyncHandling]
```

Each set has one job:

| System set | What runs there |
|------------|-----------------|
| `InputHandling` | Drains the channels that hosts write to: command and update envelopes from the web UI, client disconnects, and MIDI and OSC events. Commands arrive already decoded, and the submit step that their domain registered puts them in the pending command buffer or writes them as messages. Updates, such as a fader drag, apply directly. |
| `ActionInvocationHandling` | Dispatches actions that MIDI and OSC mappings, keyboard shortcuts, the command palette, board buttons, web clients, or timeline events invoked. Actions that lower to commands queue them in the pending command buffer. |
| `PendingCommandExpansion` | Replaces wrapper commands with the concrete commands they stand for. For example, command-language eval text such as `clip 1 go` becomes a typed clip command here. Scheduled commands that are now due move into the buffer just before, in `Update`. |
| `PendingCommandProcessing` | Drains the pending command and operation buffers, captures undo inverses for registered command types, and writes each command as a typed message. |
| `EventHandling` | Domain handlers read those messages and change world state: they spawn playbacks, store cues, change masters, and so on. |
| `ResyncHandling` | Plugins resend their full state to clients that requested a resync. |

The `ActionInvocationHandling` set belongs to the actions crate, which orders it after `InputHandling` and before `CommandApplication`. Inside `ApplyCommands`, the engine's `DeskEventSet` clip and blueprint sets hang off `EventHandling` for domain plugins to order their handlers against. Systems that finish commands, or keep state that handlers read, such as the reference index, run in `ApplyCommands` after `EventHandling`. Systems that only publish or save what commands changed, such as showfile handling, run in `Update` after `CommandApplication`.

Ordering only applies within one schedule. An `Update` system that orders itself against `EventHandling` gets no ordering at all, so order `Update` systems against `CommandApplication`. A test in `app-runtime` fails when either schedule orders against a set whose systems live in the other.

Resync runs in `Update` on purpose. The resync completion message goes out before clock and layer work starts, so a slow first render after a show load doesn't delay the moment a client knows it has the full state.

> [!WARNING]
> A system in `Update` that queues commands outside `InputHandling` must order itself before `CommandApplication`. Otherwise its commands wait in the buffer until the next frame, and they miss undo capture for this frame.

### What happens to `Par 1` in `Update`

Suppose you press Go on `First playback` while the programmer already holds `Par 1` at 50% intensity. The web UI sends a clip command, and `Update` applies it:

1. `InputHandling` receives the Go command envelope and registers it with the command tracker, so its result can be reported later.
1. `PendingCommandProcessing` writes it as a clip Go command message.
1. In `EventHandling`, the clip handlers start the playback. They spawn a playback entity for `First sequence`, with cue `Red` materialized and ready to render.

Nothing about the light has changed yet. The new playback has no clock and no layer until the next render pass.

The example assumes launch quantize is off. When the Tempo panel sets it to **Beat** or **Bar**, the clip handlers hold the Go as an armed launch instead. They check armed launches in `EventHandling` of every frame and release the Go in the first `EventHandling` after a render pass moves the show tempo to or past the target beat. The show tempo advances only in the render pass, so the release lands one frame after the beat.

## Render computes and sends output

`Render` runs only in render passes. Its sets run in this order:

```mermaid
flowchart TB
  accTitle: System sets in the Render schedule
  accDescr: ClockUpdate advances playback clocks. LayerGeneration builds each playback's layer. Playback levels scale those layers. Compositing merges the layers. OutputProcessing applies masters, virtual dimmers and relations. DmxOutput and ClientOutput both run after OutputProcessing.
  clock[ClockUpdate] --> layers[LayerGeneration]
  layers --> level[[Playback levels and held buttons]]
  level --> merge[Compositing]
  merge --> output[OutputProcessing]
  output --> dmx[DmxOutput]
  output --> client[ClientOutput]
```

The stages map onto the journey from [how a show becomes light](../concepts/show-to-light.md):

| Stage | What runs there | What happens to `Par 1` |
|-------|-----------------|----------------------------------|
| `ClockUpdate` | The show tempo advances first, and the timecode generators also advance here. After the tempo, `clips` adds a clock to new playbacks, `controls` applies speed masters, and `clips` advances each free-running clock. The tempo and the clocks advance to the DMX output tick that this render's frames go out on, so consecutive render passes sample playback exactly one frame period apart. A seconds-timed clock advances by the time between the two ticks, and a beat-timed clock by the beats the show tempo moved in that time. Without a frame limiter, they advance to the current time instead. | `First playback` gets its clock and moves up to one frame period into the `Red` cue's fade. |
| `LayerGeneration` | Each playback type paints its layer: sequences, cues, FX, Step FX, FX modules, flows, timelines, and the programmer. Incoming DMX also lands in its input layer here. | `First playback` paints a priority 0 layer with intensity and red partway up the fade. The programmer paints a priority 127 layer with intensity at 50%. |
| Between layers and compositing | `controls` resolves held Flash and Swop buttons and scales each playback's intensity values by its level. These systems belong to no set. They order themselves after `LayerGeneration` and before `Compositing`. | If `First playback`'s fader sits at 50%, its intensity contribution halves. The programmer layer is unaffected. |
| `Compositing` | The compositor sorts layers by priority and activation time, merges them, and writes the final value into each fixture parameter. | Intensity comes out at 50% from the programmer, and red follows `First playback`'s fade. |
| `OutputProcessing` | Applies intensity masters, then virtual dimmers, then virtual relations to the merged values. Last, `park` writes each parked parameter's parked value over the result, so a parked value is exactly what goes out. | An intensity master that targets `Par 1` scales its intensity. Virtual dimming does not apply, because `Par 1` has a real intensity channel. `Par 1` isn't parked, so its values pass through. |
| `DmxOutput` | Resolves DMX routes, packs parameter values into console universes, composes output frames, and hands them to the Art-Net, sACN, and USB outputs. | Intensity, red, green, and blue land in channels 1 to 4 of console universe 1. If a DMX route sends that universe to Art-Net, the Art-Net worker receives the new frame. |
| `ClientOutput` | Publishes render-derived state to clients: parameter values, layer stacks, playback status, and changed show objects. | The 3D visualizer and the **Fixtures** panel receive the new values. |

`DmxOutput` and `ClientOutput` both run after `OutputProcessing`, but the engine doesn't order them against each other. The client systems that publish DMX and parameter state order themselves after `DmxOutput`, so they report the values that went to the outputs.

Some sets in `Render` skip work when nothing changed. The compositor returns early when no layer and no parameter changed since its last run, so an idle show costs less than a fading one.

### DMX output runs on its own threads

The output systems in `DmxOutput` don't transmit anything themselves. The Art-Net, sACN, and USB outputs each replace the frames that their worker thread sends, and each worker transmits the latest frames on its own fixed-rate clock. When a render pass runs late, the Art-Net and sACN workers send the previous frames again on their tick. The USB worker hands each tick's frames to the interface's driver. uDMX and DMX USB Pro interfaces hold their last universe, so the worker writes to them only when channels change, and Open DMX dongles get a writer thread of their own that repeats the latest frame continuously.

The following diagram shows which thread does what, from an input to the wire:

```mermaid
flowchart TB
  accTitle: Data flow between the input, engine, and output threads
  accDescr: The web UI, MIDI, OSC, Art-Net, and sACN inputs each receive on their own threads and queue what arrives. The engine thread, which runs the Bevy world and its ECS systems, takes the queued input, applies commands and show edits, runs playback and merging, and packs DMX frames. It publishes the frames to buffers in memory that hold only the latest ones, and publishes state to the web UI. The Art-Net, sACN, and USB workers run on their own threads, read the latest frames on every tick, and send them to the lighting hardware.
  inputs["Input threads:<br/>web UI, MIDI, OSC,<br/>Art-Net, sACN"]
  subgraph engine["Engine thread: Bevy world + ECS"]
    direction LR
    apply["Commands, edits,<br/>patching"] --> playback["Clips, cues, FX,<br/>timelines"]
    playback --> merge["Merge layers,<br/>pack DMX"]
  end
  latest[("Latest DMX frames,<br/>held in memory")]
  outputs["Output threads:<br/>Art-Net, sACN, USB"]
  hardware([Lighting hardware])
  ui([Web UI])
  inputs -- "queued input" --> engine
  engine -- "replaced after each render" --> latest
  engine -- "published state" --> ui
  latest -- "read on every tick" --> outputs
  outputs -- "DMX" --> hardware
```

Everything inside the engine thread runs one step at a time, so a slow step delays the steps after it. Saves and autosaves only copy the show on the engine thread, and [write their files on a thread of their own](../architecture/showfiles.md#writing-in-the-background). The latest DMX frames are the only connection between the engine and the output workers. They stay in the memory of the Nightfall process, and nothing writes them to disk. Art-Net, sACN, and USB each have their own buffer, which the engine and that output's worker share. The engine replaces the contents of a buffer in one short step after each render, so reading it never waits for a frame to finish.

Each worker asks the operating system for real-time priority when it starts, so a tick runs on time even when every core is busy with the engine. When the request is denied or fails, the worker logs that and runs at normal priority, where ticks can run late under load. Intel Macs don't make the request at all.

When universe sync is on in the IO settings, the Art-Net worker ends each tick with an ArtSync broadcast, and the sACN worker sends a synchronization packet on the sync universe. Nodes that support sync then apply every universe of that tick at once, so an effect that spans several universes never shows parts of two frames. Both are off by default.

> [!WARNING]
> Running a system under `ClientOutput` doesn't guarantee that DMX packing has run. If your system requires DMX output values, order it after `DmxOutput`.

### A slow frame never stops DMX output

A frame that takes too long delays the next new look, not the DMX output. Suppose a large patch keeps the engine thread busy for 300 ms at 44 Hz. During that time, the Art-Net and sACN workers continue to transmit on every tick, and USB interfaces hold or repeat their last universe. All of them have only the last look the engine published. The lighting hardware receives about 13 identical frames, holds the look still, and then jumps to where playback has moved in the meantime. It never loses its DMX signal.

The following diagram shows a patch that takes longer than two frames:

```mermaid
sequenceDiagram
  accTitle: DMX output during a slow patch
  accDescr: The engine publishes look A and the Art-Net worker sends it on tick 1. A large patch then keeps the engine busy. The worker sends look A again on ticks 2 and 3. After the patch, the engine renders and publishes look B, and the worker sends look B on tick 4.
  participant EN as Engine thread
  participant LF as Latest DMX frames
  participant AN as Art-Net worker
  participant HW as Lighting hardware
  EN->>LF: Publish look A
  AN->>LF: Tick 1: read
  AN->>HW: Send look A
  Note over EN: A large patch keeps the engine busy
  AN->>LF: Tick 2: read
  AN->>HW: Send look A again
  AN->>LF: Tick 3: read
  AN->>HW: Send look A again
  Note over EN: The patch is done, so the engine renders
  EN->>LF: Publish look B
  AN->>LF: Tick 4: read
  AN->>HW: Send look B
```

This separation decides which slow work matters:

- A one-off pause that the operator causes, such as patching a rig, is acceptable. The look holds until the change is ready.
- Work that repeats during a show belongs on a background thread, as autosaves do. Each pause makes running fades and movement stutter, even though output continues.
- Code that runs on an output worker's thread must never wait for a frame to finish. A blocked worker does stop DMX output.

## PostUpdate acknowledges commands

`PostUpdate` runs in every frame, after `Render` when the frame renders. Two sets matter here:

- `ClientFeedback` forwards input-derived client messages, such as command echoes, notifications, and state changes that commands made. It runs in every frame, so a client doesn't wait for the next render pass to see that its command took effect.
- `CommandFeedbackEgress` publishes the notices and terminal results of commands that finished during the frame. The frame limiter runs after it, so results reach clients before the engine sleeps.

In the running example, the Go command's result goes out in `CommandFeedbackEgress` of the same frame that applied it, even when that frame doesn't render.

Undo history closes the command's undo group in `Last`, which runs after the frame limiter's sleep.

> [!WARNING]
> Put messages that acknowledge input in `ClientFeedback` and render-derived state in `ClientOutput`. A command acknowledgement in `ClientOutput` is delayed until the next render pass.

## When a frame renders

A frame skips its render pass only when the frame limiter woke early for input. The next section describes these input-only frames.

While the engine builds and swaps in a new world for a showfile, it pauses command processing (`InputHandling`, `ActionInvocationHandling`, `EventHandling`, and showfile handling) and client and DMX output (`ClientOutput`, `DmxOutput`, and `ClientFeedback`) in the outgoing and staged worlds. On native hosts the swap happens between two frames, so neither world runs a frame while it is paused. For the whole swap, see [showfiles and loading a show](../architecture/showfiles.md).

Hosts without a frame limiter render in every frame. `RenderPass` defaults to rendering, so tests, and the embedded browser runtime, whose worker calls `update` on its own timer, render on every update.

## The frame limiter and the shared send schedule

The engine's frame rate follows the DMX output rate. The showfile's IO settings set the DMX output rate between 1 and 60 Hz, with 44 Hz by default. When the rate is 30 Hz or more, the engine renders once per output interval. Below 30 Hz, the engine renders an equal division of the output interval that keeps it at 30 frames per second or more, so clients and timeline playback stay responsive. At 20 Hz output, for example, the engine renders twice per output interval, at 40 frames per second. When a showfile load changes the output rate, the limiter follows.

### Every scheduler shares one schedule

The DMX output workers and the frame limiter compute their deadlines from one process-wide schedule, which the code calls the tick grid. Its send times, called ticks, fall at `epoch + n * period`, from an epoch fixed when the process first asks for it. Two schedulers with the same period therefore tick at the same instants, on different threads, and across world swaps.

The frame limiter starts each render pass a short lead before a tick, so the render finishes just before the output worker sends on that tick. It records that tick in `RenderPass`, and `ClockUpdate` advances playback to it. The lead is twice the recent average render time plus 1 ms, at least 2 ms and at most nine tenths of the frame period. A 3 ms render gets a 7 ms lead, and at 44 Hz a render of 10 ms or more gets the longest lead, about 20 ms. A longer lead means that the render uses older input, so only heavy shows get one. If a render still runs past its tick, its frames go out on the following tick.

The following diagram shows two frames at 44 Hz, with a Go command arriving between render passes:

```mermaid
sequenceDiagram
  accTitle: Render passes, an input-only frame, and DMX ticks
  accDescr: The engine renders a lead before tick N and the Art-Net worker sends on tick N. A command arrives and wakes the limiter, which runs an input-only frame that applies it and replies. The engine then sleeps until the lead before tick N plus one, renders the new playback, and the worker sends it on that tick.
  participant WS as WebSocket host
  participant FL as Frame limiter
  participant EN as Engine frame
  participant AN as Art-Net worker
  FL->>EN: Start render pass (lead before tick N)
  EN->>AN: Publish frames
  AN->>AN: Send on tick N
  WS->>FL: Command queued, wake
  FL->>EN: Start input-only frame
  EN->>WS: Command result
  FL->>EN: Start render pass (lead before tick N+1)
  EN->>AN: Publish frames with First playback
  AN->>AN: Send on tick N+1
```

### Input-only frames

Commands should be processed immediately instead of waiting for the next full frame. Each command sender holds a `FrameWaker`, and queuing a command wakes the limiter. The following senders wake it:

- The client bridge, for every command and every client disconnect.
- The MIDI and OSC input services, for every incoming event.

A wake ends the limiter's sleep and starts an input-only frame. That frame runs `Update` and `PostUpdate` but notably not `Render`, so the command is applied and acknowledged right away, and the pending render tick stays on its original schedule. Input-only frames are cheap, because they skip all rendering. Three limits keep them from disturbing the render pass:

- An input-only frame starts no sooner than 2 ms after the previous frame started, which bounds what a burst of input can cost.
- A wake that arrives within 3 ms of the next render start waits for the render pass instead, because the render pass handles input too.
- The last 2 ms before a render start is a precise sleep that doesn't check for wakes, so render passes start on time.

The input-only frame changes nothing on the DMX output or 3D visualizer. In the running example, the Go command spawns the playback and returns its result in the input-only frame, and `Par 1` starts its fade in the next render pass.

Untracked updates, such as a fader drag in the web UI, don't wake the limiter. They wait for the next frame, which keeps a stream of updates from turning into a stream of extra frames.

### How long input takes to reach the output

Each render uses the show state from the moment it starts. Input that arrives during a render waits for the next one. The time from an input to the DMX packet that carries its result therefore has two parts:

1. The wait for the next render to start. Renders start once per frame period, so this is half a period on average.
1. The render lead, from the start of that render to the tick that sends it.

At 44 Hz a period is about 23 ms. The following table shows the average time for renders that reach their tick, calculated from the lead rule above:

| Render time | Lead | Average time to output |
|-------------|------|------------------------|
| 3 ms | 7 ms | 18 ms |
| 5 ms | 11 ms | 22 ms |
| 10 ms or more | 20 ms, the longest lead | 32 ms |

An average of up to 1.4 frame periods, about 32 ms, is acceptable for a heavy show. Input that arrives just after a render starts takes up to 1.9 periods, about 43 ms. A render that misses its tick adds one more period, which is why the lead favors reaching the tick over using the newest input.

These times start when the engine receives the input and end when it sends the packet. The control surface, the network, and the fixture add their own delays.

## The cost of one thread

The engine runs every schedule on Bevy's single-threaded executor. The workspace builds Bevy without its `multi_threaded` feature, so systems run one after another on the engine thread, even when they touch disjoint data. The compute task pool that the app configures doesn't change this. [ADR 2](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0002-single-threaded-ecs-executor.md) records why: Bevy's multi-threaded executor measured slower, used more CPU, and would run thousands of pairs of conflicting systems in no defined order.

Every system therefore adds directly to frame time. A profiling run in October 2026 on the sample show, with 101 fixtures, measured the following:

| Scenario | Frames per second | Engine thread |
|----------|-------------------|---------------|
| Idle | 44, the frame limit | 0.42 of a core |
| Every sample clip running | 10.5 | 1.0 core, saturated |

When the render pass overruns the frame period, the frame rate drops, and the output workers resend stale frames until a new render publishes, as [a slow frame never stops DMX output](#a-slow-frame-never-stops-dmx-output) describes.

A few heavy systems spread their own work across cores with `orx-parallel` on native hosts. The compositor splits a large pass into up to eight parameter shards and composites them in parallel, the FX painter renders attributes in parallel, and Step FX samples large selections in parallel runs of fixtures. The compositor and Step FX keep small workloads on one thread, and the browser demo on WASM runs all of them on one thread. The engine thread still waits for this work to finish, so it adds to frame time like any other system.

Keep render systems cheap, and keep expensive work out of the per-frame path. A system that runs every render pass but only needs to react to changes should check change detection first and return early. When a system needs more than one core, parallelize its work inside the system, as ADR 2 describes, rather than changing executors.

## Rules for system authors

These rules follow from the frame structure. Each one prevents a class of bug that is easy to introduce and hard to see.

### Render systems read world state, not messages

A render system must not read messages written outside the render pass, and must not read `RemovedComponents`. Any number of input-only frames can run between two render passes. Bevy drops a message after two buffer swaps, and with Bevy's time plugin, buffers swap only after a fixed-timestep tick. It drops removals after two updates. A message written in an input-only frame can therefore expire before the next render pass reads it, and the render system never sees it.

Apply input that render systems depend on to components or resources in the `Update` sets instead. Change detection works across skipped render passes: a component changed in an input-only frame still reads as changed in the next render pass, because change ticks compare against the last time each system ran. To react to removals, register an observer that records the removal in a resource when it happens. The compositor does this for removed parameters and layer state.

Messages that a render system writes and another reads within the same render pass are fine. Incoming DMX does this: the Art-Net and sACN input systems write accepted frames, and a later system in `LayerGeneration` reads them in the same pass.

### Messages from a render pass reach the next frame

A render system can write messages for command handlers. The timeline does this when its playhead crosses a clip action: it writes clip operations during `LayerGeneration`, and the clip handlers apply them in `EventHandling` of the next frame. The resulting layer appears one render pass later. Account for that delay when output timing matters.

### Order command producers before processing

Systems that queue commands must run before `PendingCommandProcessing`: in `Update`, in `InputHandling` or `ActionInvocationHandling` or otherwise before `CommandApplication`, or in `ApplyCommands`, in `PendingCommandExpansion`. That is where undo capture and dispatch happen. A command queued later waits a frame.

### Put feedback in the right set

Acknowledgements of input go in `ClientFeedback` in `PostUpdate`. Render-derived state goes in `ClientOutput`. A client system that reports DMX or parameter values orders itself after `DmxOutput`.

### Don't assume every frame renders

`Update` systems run in input-only frames too, so they must not assume time has passed since the last render. Clocks advance only in `ClockUpdate`, by the time or show tempo beats since the previous render pass's output tick, so playback timing stays correct however many input-only frames ran in between.

`ApplyCommands` can run more than once in a frame. A system in it whose work waits on a handler's next run, such as an undo that replays a group one entry at a time, calls `CommandRerun::request`, and `CommandApplication` runs `ApplyCommands` again before the rest of `Update`, for at most 8 ms per frame. Nothing else reruns, so input, timers, publication and the render pass still run once. Every system in `ApplyCommands` must therefore be safe to rerun: a run with no new input changes nothing and publishes nothing. The `rerun_safety` test in `app-runtime` checks this on the sample show. For the design, see [ADR 5](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0005-undo-replays-step-by-step.md).

### Register the engine's schedules in plugin tests

`EnginePlugin` adds the `Render` schedule to the main schedule order, and adds the `ApplyCommands` schedule with the `Update` system that runs it. A plugin test that builds an app without `EnginePlugin` must call `add_render_schedule` and `add_apply_commands`, or its render systems and command handlers never run.

## In the code

| Concept | Where to look |
|---------|---------------|
| Update and Render system sets and their order | `crates/engine/src/lib.rs` |
| `ApplyCommands`, `CommandApplication`, and `CommandRerun` | `crates/engine/src/command_apply.rs` |
| Test that every `ApplyCommands` system is safe to rerun | `crates/app-runtime/src/tests/rerun_safety.rs` |
| `Render` schedule, `RenderPass`, and the module rules for render systems | `crates/engine/src/render_pass.rs` |
| `FrameWaker` | `crates/engine/src/frame_waker.rs` |
| Command and disconnect senders that wake the limiter | `crates/engine/src/client_bridge.rs` |
| Frame limiter, render lead, and early-frame limits | `crates/framepace/src/lib.rs` |
| Shared send schedule (tick grid) | `crates/service_host/src/tick_grid.rs` |
| Fixed-rate output worker and its real-time priority | `crates/service_host/src/fixed_rate.rs` |
| Art-Net and sACN workers and universe sync | `crates/output_artnet/src/service.rs`, `crates/output_sacn/src/service.rs` |
| USB output worker | `crates/output_usb/src/service.rs` |
| Frame rate from the DMX output rate, and the 30 Hz floor | `crates/app-runtime/src/composition.rs` |
| Default, minimum, and maximum DMX output rate | `crates/io/src/settings.rs` |
| Pausing input and output during show loads | `crates/app-runtime/src/swap_orchestrator.rs` |
| Undo capture in `PendingCommandProcessing` | `crates/undo/src/lib.rs` |
| Clock, playback level, and master systems | `crates/clips/src/playback.rs`, `crates/clips/src/playback/clocks.rs`, `crates/controls/src/lib.rs` |
| Armed launches for launch quantize | `forward_clip_ingress_actions` in `crates/clips/src/playback/clip_events.rs`, `crates/clips/src/launch_quantize.rs` |
| Compositor and its removal observers | `crates/compositor/src/lib.rs`, `crates/compositor/src/system.rs` |
| Virtual dimmers and virtual relations | `crates/fixtures/src/relations.rs`, `crates/fixtures/src/library/virtual_dimmer.rs` |
| Parked output | `crates/park/src/output.rs` |
| DMX packing and output frames | `crates/fixtures/src/lib.rs`, `crates/fixtures/src/output_frames.rs` |

## Related topics

- [How a show becomes light](../concepts/show-to-light.md)
- [Priorities and merging](../concepts/priorities-and-merging.md)
- [From command to state change](command-path.md)
- [Control layers](control-layers.md)
- [How the engine and the web UI talk](../architecture/client-protocol.md)
- [Bevy schedules](https://docs.rs/bevy_ecs/0.20.0/bevy_ecs/schedule/index.html)
