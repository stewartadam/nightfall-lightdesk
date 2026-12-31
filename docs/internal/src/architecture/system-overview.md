# How the pieces fit together

{{#include ../includes/human-review-disclaimer.md}}

Nightfall is one engine that several programs can run. The engine is a Rust program that holds the show and calculates every frame. The web UI is a SolidJS app that shows the engine's state and sends it your changes. A host is the program that runs the engine and connects the UI to it. Nightfall has three hosts: a headless server, a desktop app, and a browser demo that runs the engine as WebAssembly (WASM). Knowing how these parts connect tells you where a change belongs, which builds it reaches, and why the UI never calculates the show itself.

This page builds the picture in layers: the engine and the UI, then the hosts, then the inputs and outputs, then the showfile, and finally a primary and backup pair. The [crate map](crate-map.md) lists the Rust crates that implement each part.

## The engine, the web UI, and the lights

The following diagram shows the three things every Nightfall setup has:

```mermaid
flowchart LR
  accTitle: The engine between the web UI and the lights
  accDescr: The web UI sends commands to the engine. The engine publishes state back to the web UI and sends DMX to the lights.
  ui[Web UI] -- commands and updates --> engine[[Engine]]
  engine -- published state --> ui
  engine -- DMX --> lights([Lights])
```

The engine owns all show state. It runs the frame described in [how a show becomes light](../concepts/show-to-light.md), and it is the only part that merges layers or produces DMX. The engine is a [Bevy](https://bevyengine.org/) app. Bevy is a Rust game engine, and Nightfall uses its entity component system (ECS) and scheduler but none of its graphics. The engine has no window and draws nothing.

The web UI is a client. It sends the engine two kinds of messages:

- Commands, which the engine tracks, answers with a result, and can usually undo. Typing `fixture 1 @ 50` in the command line sends a command.
- Updates, which carry continuous values such as a fader position. The engine applies them without tracking or undo.

[Control layers](../engine/control-layers.md) explains how commands and updates differ inside the engine. The engine answers with published state: fixture values, playback status, stored objects, and so on. Every connected UI sees the same show state, so two screens never disagree about the show.

In the running example, typing `fixture 1 @ 50` sends the text to the engine as a command. The engine parses it, and the programmer starts holding `Par 1` at 50% intensity. In the next frame, the engine merges that programmer layer over `First playback`, publishes the new values to every connected UI, and sends the DMX to the lights. The UI shows 50% because the engine published it, not because the UI predicted it.

## Why the UI talks to the engine over a websocket

Even in the desktop app, where the UI window and the engine run in the same process, the window reaches the engine through a websocket on the computer's own loopback address. The desktop shell injects the engine's port into the page before the UI starts, and the UI connects to it like any other client. The design gives Nightfall several properties:

- Every client uses one protocol. The desktop window, a second desktop window, a browser on a tablet, and the `nightfall-cli` terminal client all speak the same messages, so the engine doesn't need to know which kind of client it serves.
- The same UI build runs everywhere. The UI in a desktop window is the same code that a phone loads from the console over the network. Only the lookup of the engine's address differs.
- A slow client can't stall a frame. Messages cross between the engine thread and the network through queues. Each websocket client has its own bounded queue, and when a client falls behind, newer snapshots replace older queued ones. A client that stops reading entirely is disconnected and resyncs when it reconnects.
- Connections outlive a show. The websocket server belongs to the process, not to the loaded show, so loading a showfile keeps every client connected.

Browsers on other devices must pair before they can control the engine. The engine picks a six-digit pairing PIN, and a browser that enters it receives a session cookie. Browsers on the operator's own computer don't need the PIN.

## Inside the web UI

The UI splits its connection work across a main thread and a transport worker. The following diagram shows the path from a panel to the engine on a native host, where the engine process is the headless server or the desktop app:

```mermaid
flowchart TB
  accTitle: Path from the web UI to the engine
  accDescr: In the browser, panels and stores on the UI main thread call the WASM bridge directly for shared logic and exchange messages with the transport worker. The worker holds the websocket connection to the engine process, where the websocket host passes messages through the client bridge into the engine world.
  subgraph browser[Browser]
    direction TB
    main[UI main thread: panels and stores]
    wasm[[WASM bridge]]
    worker[Transport worker]
    main -- calls --> wasm
    main <-->|messages| worker
  end
  subgraph backend[Engine process]
    direction TB
    host[Websocket host]
    bridge[Client bridge]
    world[(Engine world)]
    host <--> bridge
    bridge <--> world
  end
  worker <-->|websocket| host
```

The transport worker is a web worker that owns the connection. It receives the engine's messages and decodes them off the main thread, then hands the main thread batches of decoded messages. This keeps decoding work from delaying the UI's rendering. The UI sends commands and updates as JSON. The engine sends binary messages: one leading byte says whether the message must arrive in order, may be replaced by a newer one, or builds on the previous message of its type, and the rest is the message body in Concise Binary Object Representation (CBOR).

The client bridge is the engine's side of this boundary, and it doesn't know about sockets. It accepts command and update envelopes from a host and hands back encoded messages. The websocket host is one adapter that connects it to the network. The browser demo, described later on this page, plugs in a different adapter with no network at all.

For the message formats, the order of messages after a client connects, and how the engine keeps a slow client from falling behind, see [how the engine and the web UI talk](client-protocol.md).

The message types are Rust types. The `pnpm run typeshare` script generates matching TypeScript types for the UI from them, so the Rust definitions are the source of truth for both sides.

### The WASM bridge shares engine logic with the UI

Some engine logic has to run inside the UI to keep it responsive, and the UI doesn't reimplement it in TypeScript. Instead, the WASM bridge is a small Rust crate that exports functions to the UI. Each function calls logic in other Nightfall crates, and the build keeps only the code those functions reach, rather than compiling whole plugin crates to WebAssembly. The bridge covers:

- Command parsing: completion and error checking as you type, and splitting a line into separate statements.
- Selection: parsing, formatting, and resolving spatial selections on each keystroke.
- Timing previews: Step FX phases, sequence lookahead projections, and sequence durations.
- Fixture profiles: converting DMX channel values into beam colors and positions for the 3D visualizer.
- Boards: checking where a board element fits.

The WASM bridge is a library, not a second engine. It holds no show state and never talks to the engine. When you press <kbd>Enter</kbd> in the command line, the UI uses the bridge to split the line into statements, and then sends each statement to the engine, which parses it again with the same parser and decides the result.

The code the bridge calls must compile for the `wasm32` target. Keep the crates it depends on free of native-only dependencies such as Bevy's runtime, sockets, or threads. The [crate map](crate-map.md#what-the-wasm-bridge-exports) lists each export and the crates it calls. After you change one of those crates, rebuild the bridge with `pnpm run wasm:bridge --dev` so the UI picks up the change.

## Three hosts around one engine

Each host wraps the same engine in a different program. The following diagram shows the three hosts and how the UI reaches the engine in each:

```mermaid
flowchart TB
  accTitle: The three hosts
  accDescr: The headless server runs the native engine session behind a websocket server that browsers and the CLI connect to. The desktop app runs the same session and websocket server, and its Tauri window connects over the loopback address, and paired devices connect over the network. In the browser demo, the web UI's transport worker runs the engine compiled to WebAssembly, with no server.
  subgraph headless[Headless server: nightfall-headless]
    direction LR
    h_clients([Browsers and the CLI]) <--> h_ws[Websocket server]
    h_ws <--> h_engine[[Native engine session]]
  end
  subgraph desktop[Desktop app: nightfall-app]
    direction LR
    d_window[Tauri window with the web UI] <-->|loopback websocket| d_ws[Websocket server]
    devices([Paired devices]) <--> d_ws
    d_ws <--> d_engine[[Native engine session]]
  end
  subgraph demo[Browser demo]
    direction LR
    b_ui[Web UI] <--> b_worker[[Transport worker running the WASM engine]]
  end
  headless ~~~ desktop ~~~ demo
```

### Headless server

The `nightfall-headless` binary runs the engine with no window. It starts an async runtime, runs the engine session on a dedicated thread, and serves the websocket and HTTP routes on `NIGHTFALL_PORT`. It also runs any commands piped to its standard input or set in `NIGHTFALL_STARTUP_CMDS`. <kbd>Ctrl</kbd>+<kbd>C</kbd> or a termination signal asks the engine to save the current draft and exit, and a second signal exits at once.

The headless server doesn't serve the web UI's files. During development, the Vite dev server serves the UI on `NIGHTFALL_PORT` plus one and forwards the websocket and `/api` requests to the backend. This is the setup most contributors run, and the setup the Playwright `native` target uses.

### Desktop app

The `nightfall-app` binary is a [Tauri](https://tauri.app/) shell. Tauri shows web content in the operating system's own webview, so the window displays the same web UI. The shell starts the same engine session as the headless server on a background thread, and adds the parts a desktop app needs:

- A port check before the engine starts. The window opens to its startup splash first. If another program already uses `NIGHTFALL_PORT`, the shell starts no engine and the window shows a dialog with **Try Again** and **Quit**. If that program is another Nightfall, the dialog also offers **Quit Other Instance**, which sends it the normal quit command so that it saves its draft. If it keeps running, the operator can force quit it. [Port conflicts at startup](../requirements/port-conflicts.md) lists every case. A free port stays reserved until the engine listens on it. The headless server exits with an error if the port is taken.
- An ID that the engine and its windows share for each launch. A window connects only to an engine that accepts its ID, so it never shows the show of another engine on the same port.
- Native menus, file dialogs, and commands to export a showfile or a diagnostics bundle.
- More windows. Each window is a separate client of the same engine.
- An updater that downloads new versions and installs them only after the engine has stopped, so an update never interrupts a running show.
- An orderly quit. Quitting pauses DMX output and saves the draft. If the write fails, the operator can retry, cancel or discard the unsaved edits. After a successful save or discard, the shell reports a stall after 10 seconds and keeps waiting for the backend to stop.

Release builds embed the web UI's files in the executable. The shell also hands those files to the engine's HTTP server, so a phone or tablet on the network can load the UI from the console. Development builds load the UI from the Vite dev server and embed nothing.

### Browser demo

The browser demo runs the whole show in a web page, with no separate backend process. The engine still runs, compiled to WASM inside the UI's transport worker, in place of the websocket connection. The worker passes commands and updates to the engine directly and drains its published messages after each frame, in the same binary format a websocket would carry. Everything above the worker works unchanged.

The browser can't sleep a thread until the next DMX tick, so the worker drives the engine's clock itself. It calls the engine about 60 times a second by default, and passes the elapsed time in as the frame's duration. The `fps` command changes the rate within 10 to 120 frames a second. The demo loads a packaged demo show at startup and can't save it.

### What each host includes

The following table compares the hosts. "Yes" for a native host means the default build includes the feature. Cargo features on `app-runtime` can leave parts out, and startup settings can turn off network input, network output, and USB output for the whole process.

| Part | Headless server | Desktop app | Browser demo |
|------|-----------------|-------------|--------------|
| Program | `nightfall-headless` binary | `nightfall-app` binary | WASM package loaded by the web UI |
| Where the engine runs | Dedicated engine thread | Dedicated engine thread | The web UI's transport worker |
| Frame timing | Paced to the DMX output rate, 44 frames a second by default and never fewer than 30 | Same as headless | Worker timer, 60 frames a second by default |
| How the UI reaches the engine | Websocket | Websocket on the loopback address | Function calls inside the worker |
| Serves the web UI files | No | Yes, in release builds | The demo is static files |
| Fixtures, programmer, cues, clips, boards, FX, flows, tempo, timecode, timelines | Yes | Yes | Yes |
| FX modules | Yes | Yes | No |
| Fixture library | GDTF and OFL files in the data directory | GDTF and OFL files in the data directory | Built-in profiles only |
| Object library | Yes | Yes | No |
| MVR rig import | Yes | Yes | No |
| Art-Net, sACN, and USB output | Yes | Yes | No |
| Art-Net and sACN input, MIDI, OSC | Yes | Yes | No |
| Timeline audio | Played by the engine | Played by the engine | Played by the browser from bundled files |
| Beat detection | Yes | Yes | No |
| Saving showfiles and drafts | Yes | Yes | No |
| Loading another showfile | Yes | Yes | No |
| Primary and backup failover | Yes | Yes | No |
| Menus, updater, and exports | No | Yes | No |

The engine reports what it supports to the UI as runtime capabilities, so the UI can hide features the current host lacks. For example, the demo reports that it has no persistence, no FX modules, and only built-in fixture profiles.

### Both hosts share one show plugin list

A Bevy app is assembled from plugins, and each Nightfall domain, such as cues or fixtures, adds itself to the engine as one or more plugins. The `nightfall-composition` crate groups the shared plugins by domain: `CorePlugins` (engine, logging, undo, client bridge, IO, actions, fixtures, scene objects, the fixture compositor, and clips), `DeskPlugins` (controls for masters and faders, programming, park, cues, showfile, boards, and macros), `FxPlugins` (tempo, FX, flow, and references), and `TimecodePlugins` (timecode and timeline). `ShowPlugins` nests the four groups in build order, and every host builds it.

Nesting a group flattens its plugins into the parent's list, so a host can insert its own plugins next to any shared plugin they depend on, or disable one, wherever that plugin's group sits.

- The native hosts build `NativePlugins`. It adds audio after the engine, the websocket server after the fixture compositor, telemetry commands after the websocket server, the backup role after telemetry commands, the fixture library, the object library, and MVR rig import after macros, and FX modules after FX, then appends the output and input groups. The systems that load, save, and swap showfiles are added separately.
- The browser demo builds `ShowPlugins` with a timeline plugin variant that asks the browser to play bundled audio, and adds a built-in fixture library after the fixture plugin. It has no sockets, threads, file system, or WASM runtime of its own, so it leaves out the native plugins above and the showfile handling systems, such as draft autosave and showfile loading.

When you add a show domain plugin, add it to its domain group and both hosts pick it up. A plugin that needs a native-only service belongs in `NativePlugins`, inserted after the plugin it depends on. Report the missing feature through the runtime capabilities so the demo UI can hide it. The `check:browser-demo-dependencies` script confirms that the browser build pulls in no native-only packages, such as Tokio or Wasmtime.

## Inputs and outputs

The engine talks to lighting hardware and other software through IO services. The following diagram shows what flows in and out on a native host:

```mermaid
flowchart TB
  accTitle: Inputs and outputs of a native host
  accDescr: MIDI controllers, OSC senders, and Art-Net or sACN input reach the engine through input services on their own threads. The engine composes one DMX frame per output universe, and output workers send the frames as Art-Net, sACN, or USB DMX. Timeline audio leaves through the audio service.
  midi([MIDI controllers])
  osc([OSC senders])
  dmxin([Art-Net and sACN input])
  inputs[Input services]
  engine[[Engine]]
  frames[(DMX frame per output universe)]
  workers[Output workers]
  wire([Art-Net, sACN, USB DMX])
  audio([Audio device])
  midi --> inputs
  osc --> inputs
  dmxin --> inputs
  inputs --> engine
  engine --> frames --> workers --> wire
  engine -- timeline audio --> audio
```

The IO services live as long as the process. They start once and keep running when you load another showfile, so a show load doesn't drop network sockets or MIDI connections.

### DMX output

In every frame, the engine composes one DMX frame for each output universe. DMX routes decide what goes into it: console universes routed to that output, fixtures patched straight to it, and DMX input passed through. Output workers for Art-Net, sACN, and USB DMX each run on their own thread and transmit on a fixed schedule. Each worker asks the operating system for real-time priority where the platform supports it, so its sends stay on time while the engine keeps every core busy. These workers and the engine's frame limiter share one schedule of send times, a fixed interval apart. The engine starts each frame shortly before a send time, so each transmission carries the most recently finished frame. When the engine is busy and has no new frame, the workers send the previous one again, so a slow command or save never interrupts DMX output. The default DMX output rate is 44 frames a second. Art-Net and sACN can also send a sync packet after each transmission, so nodes that support it apply every universe at once. The [frame loop](../engine/frame-loop.md#dmx-output-runs-on-its-own-threads) describes the workers in detail.

Output transports are off until something routes to them. A console universe reaches the wire only when a DMX route sends it to a transport, as [how a show becomes light](../concepts/show-to-light.md) describes.

### Control and DMX input

The other services bring outside input into the show:

- Art-Net and sACN input receive DMX from another console. The engine merges incoming DMX into the DMX input layer at priority -128, or passes it straight through to an output. For more information, see [priorities and merging](../concepts/priorities-and-merging.md).
- MIDI and OSC input receive messages from controllers and other software. Mappings turn them into actions, such as Go on a clip or a master level, which run through the same commands as the UI. MIDI input also feeds tap tempo.
- Timecode objects provide a clock that timelines can follow. A timecode advances on the engine's own clock, or follows an external source: MIDI timecode, Art-Net timecode, or SMPTE linear timecode (LTC) from an audio input.
- Timeline audio plays through the engine's audio service on the native hosts. Set `NIGHTFALL_TIMELINE_AUDIO_ENABLED=0` to keep it silent while you develop.
- Beat detection analyzes a timeline's audio files to build its beat grid. It uses a machine learning model whose weights you install on request.

Each external source's input service decodes frames on its own thread and stores the latest one in an `ExternalTimecodeFeed`, without waking the engine. In each render pass, a timecode that is started and follows that source reads the feed and chases it, extrapolating from the last frame. When frames stop, the timecode freewheels on the engine clock for its freewheel time, 0.5 seconds by default, then returns to the last received frame and holds there. The browser demo has no input services, so its timecodes always follow the engine clock.

## Where the showfile fits

The showfile is the saved show: the rig, the programming, the controls, and the settings. On the native hosts, the engine reads and writes showfiles in its data directory. The showfile format is versioned JSON, and older showfiles go through migrations when they load.

Loading a showfile doesn't edit the running show in place. The host builds a fresh engine world from the showfile and swaps it in once it is complete. When the new world fails to build, the engine keeps the current world running and reports the failure. [Showfiles and loading a show](showfiles.md) describes what a failed load can still change. The client connections and the IO services belong to the process rather than to the world, so they carry over. After the swap, the engine tells every client that the world was replaced, and each client asks for fresh state, as it does when it first connects.

The engine also keeps a draft of unsaved work. It saves a changed draft every 60 seconds and when the last client disconnects, so closing the last browser tab doesn't lose work.

The browser demo reads its packaged demo showfile, in the same format, when it starts, but it has no storage, so it can't save or load another show.

## A primary and a backup

Two native hosts can run as a failover pair. The primary runs the show and sends output, and the backup follows it so it can take over. The backup stays in step in three ways:

- It downloads a copy of the primary's show whenever the show changes, and loads it with a world swap.
- It replays each command the primary accepts, as it happens, so fades and cues run on both computers at once.
- About twice a second, it applies a checkpoint of the primary's live state, such as what plays, fader levels, tempo, and the programmer.

The two hosts talk over the same HTTP server that clients use. While it follows, the backup sends sACN one priority step below the primary, mutes Art-Net and USB DMX, and refuses changes from its own clients. By default, when the primary stops answering for 3 seconds, the backup takes over and outputs the show as a normal host. Each host's status names the protocol it speaks, which is a message version (`PAIR_PROTOCOL_VERSION`) and the showfile schema version, and hosts whose protocols differ don't pair. Paired hosts whose protocols come to differ forget their pairing. Raise the message version when you change anything the two hosts exchange, such as a field of a forwarded command or of a domain's live state. [ADR 4](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0004-failover-primary-and-backup.md) records the design and its known limits.

Live state isn't part of the showfile, so each domain that holds it registers how to capture and restore it with `register_live_state`. A domain that doesn't register loses its live state when the backup takes over.

## In the code

| Concept | Where to look |
|---------|---------------|
| Native engine assembly | `crates/app-runtime/src/composition.rs` |
| Shared show plugin groups | `crates/composition/src/lib.rs` |
| Native plugin groups | `crates/app-runtime/src/plugin_groups.rs` |
| Engine session loop and showfile swaps | `crates/app-runtime/src/session.rs`, `crates/app-runtime/src/swap_orchestrator.rs`, `crates/app-runtime/src/world_factory.rs` |
| Headless entry point | `crates/app-runtime/src/main.rs` |
| Desktop shell | `desktop/app-tauri/src/desktop_shell.rs`, `desktop/app-tauri/src/updates.rs` |
| Web UI served to other devices | `desktop/app-tauri/src/web_ui.rs`, `crates/websocket/src/web_ui.rs` |
| Browser demo engine | `crates/browser-runtime/src/lib.rs` |
| Runtime capabilities | `crates/engine/src/runtime_capabilities.rs` |
| Client bridge | `crates/engine/src/client_bridge.rs` |
| Websocket host, client queues, origin check, and pairing | `crates/websocket/src/websocket.rs`, `crates/websocket/src/outbox.rs`, `crates/websocket/src/origin.rs`, `crates/websocket/src/pairing.rs` |
| Transport worker | `webui/lib/engine-runtime-worker-core.ts`, `webui/lib/engine-runtime-embedded.ts` |
| Engine address lookup in the UI | `webui/lib/api.ts` |
| WASM bridge | `crates/wasm-bridge/src/lib.rs`, `webui/lib/wasm-bridge.ts` |
| Generated TypeScript types | `webui/types/index.ts` |
| WASM builds | `scripts/build-wasm.mjs` |
| Browser demo dependency check | `scripts/check-browser-demo-dependencies.mjs` |
| DMX output frames | `crates/fixtures/src/output_frames.rs` |
| Shared send schedule (tick grid) and output workers | `crates/service_host/src/tick_grid.rs`, `crates/service_host/src/fixed_rate.rs` |
| Primary and backup failover | `crates/backup/src/lib.rs`, `crates/backup/src/failover.rs` |
| Live state capture and restore | `crates/engine/src/live_state.rs` |
| Startup settings | `crates/config/src/lib.rs` |
| Timecode clock | `crates/timecode/src/systems.rs` |

## Related topics

- [How the engine and the web UI talk](client-protocol.md)
- [Web UI architecture](web-ui.md)
- [Crate map](crate-map.md)
- [The frame loop](../engine/frame-loop.md)
- [How a show becomes light](../concepts/show-to-light.md)
- [Concept map](../concepts/concept-map.md)
- [Control layers](../engine/control-layers.md)
- [Running the app](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/CONTRIBUTING.md) in CONTRIBUTING.md
