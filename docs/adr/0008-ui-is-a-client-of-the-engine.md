# 8. The UI is a client of the engine, and the web UI stays

- Status: Accepted
- Date: 2026-12-11

## Context

Nightfall's UI is a SolidJS web app. The desktop app shows it in a Tauri webview and runs the engine in the same process. The web UI still talks to that engine the way any other client does:

- An engine runtime worker opens the engine's websocket on localhost and decodes its Concise Binary Object Representation (CBOR) messages.
- On connect, the engine sends the client a full resync: a snapshot of every store. After that, it sends snapshots and deltas as state changes. A per-client outbox coalesces snapshots for a client that reads slowly.
- Nanostores hold the decoded state, and Solid components read it.
- Logic that the UI and the engine both need, such as fixture channel evaluation, color paths and command parsing, runs in the UI through the `wasm-bridge` crate instead of being rewritten in TypeScript.
- The 3D visualizer renders with three.js on WebGPU in an `OffscreenCanvas` worker. It receives DMX values and evaluates them into beams with the shared WASM channel evaluators.

Native Rust UI toolkits look attractive for the desktop app. A native UI in the engine's process could, in principle, read state from the ECS `World` with no serialization, use less memory than a webview, and render the visualizer with `wgpu` next to the engine. Three toolkits were weighed:

- [zgui](https://github.com/zortax/zgui): Leptos-style signals, CSS through Stylo, a shadcn-style component library, AccessKit, input method editor (IME) support, and a browser build that runs the same app as WASM on a canvas. It is version 0.1 and labelled experimental, with breaking changes between releases.
- [Dioxus](https://dioxuslabs.com/) Native: Dioxus components rendered by the Blitz HTML and CSS engine, with web and webview renderers for the same components. Blitz shipped with Dioxus 0.7, Dioxus 0.8 is in alpha, and Blitz's CSS coverage is incomplete.
- Dear ImGui bindings: fast to build tool panels with, but with no screen reader support, limited text editing and styling, and no way to run on a phone.

Three product capabilities decide whether a native UI could skip copying state:

- Multi-client: one shared, server-side programmer serves the desktop window, phones and tablets on the local network, and other computers, all at once.
- Failover: a backup computer follows the primary, and the primary's clients can switch to the backup with **Open the backup** when the primary stops answering. See [ADR 4](0004-failover-primary-and-backup.md).
- The browser demo: the engine runs as WASM in a web worker and the UI runs on the page's main thread.

## Decision

The UI is always a client of the engine. It gets state from the client protocol, as a resync followed by snapshots and deltas, never by reading the engine's `World`. This holds for the window in the desktop app too, whatever toolkit draws it.

Nightfall keeps the web UI. It doesn't adopt a native UI toolkit for the desktop app.

### Copying state is always required

A UI that reads the `World` directly can't replace the client protocol, for these reasons:

- Multi-client: phones, tablets and other computers aren't in the engine's process. The engine has to publish state as snapshots and deltas for them anyway. A desktop UI that reads the `World` adds a second way to observe state next to the protocol. It doesn't remove the protocol.
- Failover: the backup keeps its own copy of the show and live state in another process, from show archives, forwarded commands and live state checkpoints. A client of a failed primary moves to the backup's host and resyncs there. A UI bound to one process's `World` can't follow the show to the other computer.
- The engine's frame: the engine runs its schedules on one thread ([ADR 2](0002-single-threaded-ecs-executor.md)) and owns the `World` while systems run. A UI in the same process either runs as systems inside the frame, where layout and text shaping take time from the DMX frame budget, or copies state out of the `World` once per frame, the way Bevy's own renderer extracts its render world. The second option is still a copy.
- The browser demo: the engine and the UI run in different threads that share no memory, so state crosses between them as messages.

An in-process native UI would therefore save only the encoding step: CBOR encode and decode, the worker's structured clone, and the store reconcile. Measured on the sample show, that cost is concentrated in the initial load. The resync is about 4.2 MB, of which fixture definitions are 2.4 MB and cues 1.1 MB, and the UI settles about 2 seconds after connecting in a cloud container. In steady state the engine sends DMX values and small deltas, and the localhost websocket adds well under a millisecond.

### Native UI trade-offs

The table lists what each option gains and loses compared with the web UI.

| Option | Gains | Loses |
| --- | --- | --- |
| Any native UI in the engine's process | No encoding for the desktop window. Lower memory than a webview. | Still needs the client protocol for other clients. Rewrite of the whole UI, or a second UI to maintain next to the web UI. |
| zgui | Rust types from the engine to the UI, with no `typeshare` and less `wasm-bridge` code. Signals that map closely onto Solid's. Embedded `wgpu` surfaces, so one Rust visualizer could serve the desktop and the browser. | Experimental 0.1 API with breaking changes. The browser build draws to one canvas on one thread, its WASM is large for a phone to download, and screen readers need an opt-in mirror there. Replacing dockview, the data grid package and the Playwright suite. |
| Dioxus Native | Rust components, with web and native renderers for the same code. | The web renderer still needs the client protocol. Blitz is still maturing and its CSS coverage is incomplete. A full rewrite from Solid with a different reactivity model. |
| Dear ImGui bindings | Quick tool-style panels with a small footprint. | No screen reader support, weak text editing and IME, limited styling, and no phone or browser client. Suits a debug tool, not an operator UI. |

### The visualizer

The visualizer is the one part of the UI where a native renderer has a real case. A `wgpu` or Bevy renderer in the engine's process could read fixture state without the DMX round trip and use GPU features that browsers don't expose. Phones and the browser demo still need a visualizer in the browser, so a native one would be a second renderer to maintain. The visualizer stays on three.js until a measured bottleneck appears that three.js can't fix.

## Consequences

- Every state change reaches the UI through the client protocol, so the desktop window, phones, the backup's clients and the browser demo behave the same way and share one set of tests.
- Each engine crate that holds state a client shows must publish it as snapshots or deltas. Each crate that holds live state also registers a capture and a restore for failover.
- UI performance work targets the cost of copying, not its existence. The open items are a smaller resync, such as sending fixture definitions by hash and caching them on the client, CBOR decoding that stays off the critical path, and no structured clone of a decoded resync. These help phones as much as the desktop window.
- Logic that the UI needs from the engine keeps going through the `wasm-bridge` crate, and the UI keeps the TypeScript types that `typeshare` exports.
- Revisit this decision if a native toolkit reaches a stable API and runs well in a phone's browser, and a measured steady-state cost in the desktop app traces back to the webview. Dropping phone, network or browser demo clients would also reopen it, but copying for failover would remain.
