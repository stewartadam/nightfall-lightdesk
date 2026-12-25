# Web UI architecture

{{#include ../includes/human-review-disclaimer.md}}

The web UI is a SolidJS app in `webui/` that shows engine state and sends the operator's commands back to the engine. It holds no authoritative show state: the engine decides what a cue, clip, or fixture is, and the UI mirrors what the engine sends. The code is split into folder layers with import rules, and node tests fail when you break those rules. This page explains the layers, the shape of a feature folder, how panels are registered, where state lives, and how data travels between the engine and a rendered panel, so you know where new code belongs before a test tells you.

## The UI is a view of the engine

The engine runs the show and the UI renders it. The following diagram shows the parts of the UI and the two directions of traffic:

```mermaid
flowchart TB
  accTitle: Engine and web UI
  accDescr: The engine sends state messages to the message handlers in the web UI. The handlers write the Nanostores stores. Panels, which are Solid components, subscribe to the stores and render. Panels send commands and updates back to the engine, and call the WASM bridge for read-only access to shared Rust logic.
  engine([Engine])
  subgraph webui [Web UI]
    handlers[Message handlers]
    stores[(Nanostores stores)]
    panels[Panels<br/>Solid components]
    wasm[[WASM bridge]]
  end
  engine -- state messages --> handlers
  handlers -- write --> stores
  stores -- subscribe --> panels
  panels -- commands and updates --> engine
  panels -- parse, validate, project --> wasm
```

The stores are the UI's copy of engine state. Message handlers write them when a state message arrives, and Solid components subscribe to them, so a panel re-renders when the engine sends new state. The [where state lives](#where-state-lives) section describes the stores in more detail.

State flows one way. A panel never changes engine state by writing a store. It sends a command, the engine applies it, and the engine's next state message updates the store. This keeps every connected screen consistent, because each one renders the same messages. The [control layers](../engine/control-layers.md) page describes what commands and updates are on the engine side.

When the UI needs Rust logic before it sends anything, such as autocompleting a typed command or projecting a sequence's timing, it calls the WebAssembly (WASM) bridge instead of reimplementing the rule in TypeScript. The [WASM bridge section](#shared-logic-through-the-wasm-bridge) explains when to use it.

## Folders form layers

Most of `webui/` is organized as layers, where a lower layer knows nothing about the layers above it. The `components/` folder holds exactly five shared layers, and a node test fails if any other file or folder appears there. Domain code lives in `features/`.

The following table lists the top-level folders under `webui/`:

| Folder | Layer | Contents |
|--------|-------|----------|
| `components/ui` | UI primitives | Buttons, menus, popovers, dialogs, tables, segmented controls, and the visual language. Primitives know nothing about Nightfall's domain. |
| `components/widgets` | Widgets | Reusable composite components such as the app's wrapper around the data grid package, color picker, CRUD panel helpers, and the context-menu widget. Widgets render data passed to them and don't read app state. |
| `components/providers` | Providers | App-wide Solid context providers without their own presentation, such as keyboard shortcuts, the command registry, context menus, and the panel capability registry. |
| `components/shell` | Shell | The app frame: startup, header, status bar, command palette, Dockview docking, layouts, and the compact (phone-width) shell. |
| `components/overlays` | Overlays | App-wide floating presentation: the connection overlay, the global context-menu host, the shortcuts popup, and pairing. |
| `features/<domain>` | Features | One folder per domain, such as `cues`, `clips`, or `visualizer`, holding that domain's panels, components, and logic. |
| `lib` | Not classified | Runtime services and pure helpers: the engine runtime, message handlers, panel registry, logger, WASM bridge, and keyboard shortcuts. |
| `state` | Not classified | Global Nanostores (`appStores.ts`) and app-level state such as settings, notifications, and showfile transitions. |
| `types` | Not classified | TypeScript types generated from the Rust crates by typeshare. Don't edit by hand. Run `pnpm run typeshare` instead. |
| `styles`, `assets` | Not classified | Theme CSS, form defaults, and generated assets such as the WASM packages. |
| `design-lab` | Not classified | The [design lab](../design-lab/index.html), a page that demonstrates the shared components with sample data. |
| `e2e` | Not classified | Playwright specs. |

The data grid itself lives outside `webui/`, in `packages/data-grid`, as the pnpm workspace package `@stewartadam/nightfall-data-grid`. Panels render it through the `nightfall-data-grid` widget, which re-exports the package and applies the app's defaults: performance metrics, empty and loading states, and the app's dropdown editor. The package can be published on its own, so it imports nothing from the app and keeps its own copy of the Solid 2.0 shims in `src/solid-compat.ts`.

The layers stack from top to bottom. The following diagram shows the stack, where an arrow means "may import from":

```mermaid
flowchart TB
  accTitle: Web UI layers and allowed imports
  accDescr: The layers stack from top to bottom as shell and overlays, features, providers, widgets, and UI primitives. Each layer may import from the layer below it and from every layer further down, but never from a layer above it.
  shell[Shell and overlays] --> features[Features]
  features --> providers[Providers]
  providers --> widgets[Widgets]
  widgets --> ui[UI primitives]
```

A layer may import from the layer below it and from every layer further down, but never from a layer above it. For example, features may import UI primitives directly, but not the shell. Files within one layer may import each other, and the shell and overlays may import each other.

Access to `lib/` and `state/` depends on the layer. The following rules apply:

- UI primitives import nothing outside `components/ui`, not even `lib/`.
- Widgets may import `lib/`, apart from the engine runtime (`lib/engine-runtime*`), and may not import `state/`.
- Providers, features, the shell, and overlays may import both `lib/` and `state/`.

One more rule applies across features: code outside a feature, including the shell and overlays, may import that feature only through its public `index.ts`.

`lib/` and `state/` sit outside the layer model. The boundaries test doesn't classify files there, so they may import anything, and a few do: the panel manifest in `lib/` imports every feature's panel definition, and `appStores.ts` imports a type from the visualizer feature. Treat `lib/` and `state/` as shared infrastructure and keep feature-specific code in `features/`.

## Import and component rules

Node tests scan the source tree and fail when code breaks a layer rule or bypasses a shared component. Run them with `pnpm run test:webui-node`. The following table lists each rule and the test that enforces it:

| Rule | Enforced by | What it means |
|------|-------------|---------------|
| `ui-must-only-depend-on-ui` | `architecture-boundaries.node.test.ts` | Files in `components/ui` import only other files in `components/ui`. They can't use `lib/`, so primitives don't log or read app state. The one exception is `lib/solid-compat.ts`, which every layer may import. |
| `widgets-must-not-depend-on-application-runtime` | `architecture-boundaries.node.test.ts` | Widgets don't import providers, shell, overlays, features, `state/`, or `lib/engine-runtime*`. |
| `providers-must-not-depend-on-presentation` | `architecture-boundaries.node.test.ts` | Providers don't import features, shell, or overlays. |
| `features-must-not-depend-on-shell` | `architecture-boundaries.node.test.ts` | Features don't import shell or overlays. |
| `cross-feature-imports-must-use-public-entrypoints` | `architecture-boundaries.node.test.ts` | Code in `components/` or one feature imports another feature only through `features/<domain>` or `features/<domain>/index`. |
| Component root has five layers | `architecture-boundaries.node.test.ts` | `components/` contains only the `ui`, `widgets`, `providers`, `shell`, and `overlays` folders. |
| Dialog chrome stays in `Dialog` | `shared-dialogs.node.test.ts` | Only the shared `Dialog` renders `Modal`, `DialogBackdrop`, or `DialogCloseButton`. The connection overlay and the palettes are listed exceptions. |
| Portals mount on an explicit host | `shared-overlays.node.test.ts` | Every `<Portal>` passes a `mount` that isn't `document.body`, apart from the shared `Modal` and a listed few. Use `overlayHost()`. |
| Menu roles stay in shared menus | `shared-overlays.node.test.ts` | Only `components/ui` and the context-menu widget assign `menu`, `menubar`, or `menuitem*` roles, apart from a listed few. |
| Tab and radio roles stay in segmented components | `shared-segmented-controls.node.test.ts` | Outside `components/ui`, only three listed files assign `tablist`, `tab`, `radiogroup`, or `radio` roles. Use `SegmentedTabs` or `SegmentedControl`. |
| Native tables stay in `Table` | `shared-tables.node.test.ts` | Only the shared `Table` component renders a native `<table>`. |
| Capability hooks stay in non-JSX modules | `components/providers/panel-capabilities/context-boundary.node.test.ts` | Panel capability hooks come from `context-core.ts`, not from the provider's `.tsx` file, so hot reload can't create a second context. |
| Injected contexts aren't looked up again | `features/sequences/controllers/sequence-editor-context-boundary.node.test.ts` | The **Sequence Editor** controller uses the context passed to it as a prop, for the same hot-reload reason. |
| Data grid stays standalone | `architecture-boundaries.node.test.ts` | Files in `packages/data-grid/src` import only each other and the npm packages the package declares, and declare the same version ranges as the web UI for packages both use, such as `solid-js`. |
| Packages are imported by name | `architecture-boundaries.node.test.ts` | Web UI files import a workspace package by its package name, never by a relative path into `packages/`. |

The boundaries test compares the violations it finds with the list in `config/architecture/webui-boundary-exceptions.json`. That list is empty today, and the test also fails on stale entries, so an exception must be removed once the code is fixed. Each exception needs a kebab-case ID and a reason.

The other tests keep their allowed files in an exact list inside the test. The list must match the code in both directions: when you move a listed file onto the shared component, remove its entry too.

Be aware of what the tests don't see:

- The layer rules check relative imports in `components/` and `features/` only. Package imports and files in `lib/` and `state/` are never checked against them.
- The `shared-*` tests scan `.tsx` and `.jsx` files only. A role assigned in a plain `.ts` file isn't caught.

`lib/solid-compat.ts` provides Solid 2.0 style APIs built on Solid 1.x, so the 2.0 upgrade only swaps the import. Biome rejects importing `createEffect`, `createComputed`, `createResource`, and `on` from `solid-js`. Use these instead:

- The two-function `createEffect(compute, effect)` from `lib/solid-compat.ts`. `compute` is tracked and returns what the effect needs. `effect` runs untracked and may return a cleanup.
- `createTrackedEffect`, only where the reads can't be separated from the side effect.
- `createProjection`, instead of an effect that copies derived data into a store.
- `createAsyncValue` from `lib/async-value.ts`, instead of `createResource`.

`effect` runs only when `compute` returns a different value, compared with `===`. A value from `useStore` keeps its identity across updates, because each update is reconciled into it, so a `compute` that returns the store object never runs the effect again. Read the fields the effect needs inside `compute`, or return a shallow copy.

The [shared UI components README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/README.md) explains how to use each shared component that these rules point you to, and the [dialog presentation README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/dialog/README.md) explains dialog kinds and close behavior.

## Feature folders

A feature folder owns one domain end to end, from its panels to the commands it sends. Folders share a common set of subfolders, though small features skip the ones they don't need. The following subfolders are common:

- `panels/` holds each panel component and its `<name>.definition.ts` file. Features with a single panel may put `definition.ts` and `panel.tsx` at the feature root instead, as `masters` and `history` do.
- `components/` holds the feature's own Solid components.
- `controllers/` holds the logic behind a panel, such as selection, search, and Properties registration, so the panel component stays a thin boundary. The **Clips** panel, for example, renders only its controller.
- `model/` holds pure domain logic and data shaping, which is where most of a feature's node tests live.
- `services/` holds functions that send commands to the engine, such as starting or storing a clip.
- `state/` holds UI-only state, such as panel preferences kept in browser storage.
- `context/` holds Solid contexts that a feature's components share, such as the cue editor context.

The feature's `index.ts` is its public surface. Other features, and the shell, import only what `index.ts` exports. For example, the `property-inspector` feature exports the provider, `usePropertiesInspector`, and `usePropertiesContext`, and keeps everything else private. A feature without an `index.ts` can't be imported by another feature at all. Its panels still reach the app through their definition files, because the panel manifest in `lib/` isn't subject to the boundary rules.

## Panels

Every dockable view in the app is a panel. The shell docks panels with [Dockview](https://dockview.dev/).

### How a panel is registered

A panel is described by a definition file and listed in one manifest, `PANEL_MODULES`. The following diagram shows how a definition is registered at startup and then opened:

```mermaid
sequenceDiagram
  accTitle: Panel registration and opening
  accDescr: A feature's definition file default-exports definePanel, and the panel manifest imports it. At startup, registerAllComponents registers every manifest entry with the panel registry by component name. Later, an opener such as an Open command reads the definition and asks Dockview to add the panel by ID and component name. Dockview asks the panel registry for the component, which loads the panel code on first mount.
  participant Def as Definition file
  participant Manifest as Panel manifest
  participant Registry as Panel registry
  participant Opener
  participant Dock as Dockview
  Def->>Manifest: definePanel({ ... }), listed in PANEL_MODULES
  Note over Manifest,Registry: App startup
  Manifest->>Registry: registerAllComponents() by componentName
  Note over Manifest,Dock: The operator opens the panel
  Opener->>Manifest: look up the definition
  Manifest-->>Opener: panelId, componentName, title
  Opener->>Dock: addPanel, or focus the open panel
  Dock->>Registry: component for componentName
  Registry-->>Dock: focus-tracked component
  Note over Dock: Panel code loads on first mount
```

The panel registry only holds components for Dockview. Many other parts of the app read the same definitions, by panel ID or component name, which is why each fact about a panel lives in one place. The following code reads panel definitions:

- Open commands. The shell registers an **Open** `<title>` action for every definition with `showInPalette`. The command palette lists these actions, and the definition's `shortcut`, if any, opens the panel from the keyboard.
- The compact (phone-width) shell's panel sheet, which lists the same panels.
- The default layout, which builds the first arrangement from definitions.
- Dockview group sizing, which applies each panel's `minWidth` and `minHeight`.
- The panel capability registry and the focus wrapper, which check the capabilities a definition declares.
- The showfile object palette, which finds the panel that reveals each kind of show object.
- Features that open their own panels, such as the command line and boards.

A definition file default-exports the result of `definePanel`. The definition holds:

- `panelId`, the Dockview ID of the panel, such as `panel-ClipList`.
- `componentName`, the name Dockview uses to find the component, such as `ClipList`.
- `title`, and an optional `icon` and `shortcut`.
- `minWidth` and `minHeight` for the dock group.
- `loadComponent`, a dynamic import of the panel component, so panel code loads only when a panel first opens.
- `showInPalette`, which controls whether the panel gets an **Open** command and appears in the compact shell's panel sheet.
- `singleton`, which is `singleton` for a panel that opens once or `multi` for a panel that can open several instances.
- `capabilities`, the optional features the panel supports.

At startup the shell calls `registerAllComponents`, which wraps each component with focus tracking and registers it by `componentName`. When Dockview restores a layout or opens a panel, it asks the registry for the component by name. An unknown name renders a "component missing" placeholder instead of failing the whole layout.

A panel component receives its Dockview panel ID as `props.id` and the Dockview panel API as `props.panelApi`. Use the panel ID when you register capabilities, because multi-instance panels get a different ID per instance.

### Capabilities and the Properties panel

A capability is an optional service a panel offers to the rest of the app. Nightfall has three:

- `focus-panel` lets the app focus the panel. Every panel gets it unless its definition sets `focusable: false`.
- `render-properties` lets the panel show content in the **Properties** panel.
- `reveal-object` lets the panel scroll to and select a show object, which the showfile object palette uses to jump to a cue, clip, or fixture.

A panel declares its capabilities in its definition and registers a handler for each one at runtime through the panel capability registry in `lib/`, which the provider in `components/providers/panel-capabilities` exposes.

The **Properties** panel shows settings for whatever the operator is working with in another panel. It renders nothing of its own. Instead, each panel that has properties registers a renderer with `usePropertiesInspector(panelId, label, component)`. The properties provider watches Dockview's active panel and shows the renderer registered for it. When the operator focuses **Properties** itself, it keeps showing the panel that was active before.

In the running example, selecting `First playback` in the **Clips** panel makes **Properties** show that clip's settings. The **Clips** controller registers a renderer labeled "Clip" that renders the selected clip, so the content follows the selection.

Renderers register only while their panel's workspace is active, so a hidden layout's panels don't compete for **Properties**.

### Layouts

A layout is a saved arrangement of panels. Named layouts are stored in the showfile and shared by every device that opens it, and changing one sends a settings command to the engine. Each device also keeps its own working arrangement in browser storage, so moving panels on a tablet doesn't rearrange the desktop.

## The fixture editor window

The fixture editor isn't a panel. It opens in a window of its own: a native window in the desktop app, and a browser window or tab on the web. Both load the same web UI build with `?window=fixture-editor`, and `main.tsx` then renders `FixtureEditorApp` instead of the workspace shell, so the window has no Dockview, layouts, or startup prompts. The window connects to the engine as a separate client, limited to the message types it handles, and loads its drafts and the fixture library with its own commands instead of a full resync. [Clients that choose their message types](client-protocol.md#clients-that-choose-their-message-types) describes that connection. Drafts live in the engine, so every open window sees the same drafts change.

## Where state lives

State lives in one of three places, depending on who owns it and who reads it. The following table compares them:

| Place | Owner | Lifetime | Use it for |
|-------|-------|----------|------------|
| Global stores in `state/appStores.ts` | Message handlers in `lib/ws`, plus some shared UI state | The whole session | Engine state that several panels read, such as cues, clips, fixtures, and parameters. Also shared UI state such as the Dockview API and navigation requests between panels. |
| Feature `state/` folders | One feature | Usually persisted in browser storage | UI preferences that only one feature reads, such as a panel's column settings or the height of the clip controls. |
| Solid contexts | A provider component | The provider's subtree | State scoped to part of the tree. App-wide providers, such as keyboard shortcuts and the panel capability registry, wrap the whole app. Feature contexts, such as the cue editor context, wrap one panel. |

The global stores are [Nanostores](https://github.com/nanostores/nanostores) atoms and deep maps. A Solid component reads one through a hook that turns the store into a Solid accessor. Two hooks do this, and they differ in what each update costs.

`useStore`, from `webui/lib/use-nanostore.ts`, gives each calling component its own Solid copy of the store's value. On every store update, each copy runs Solid's `reconcile`, which walks the new value, compares it with the old one, and keeps unchanged objects in place so that keyed lists re-render only the rows that changed. For a small value, such as a flag or a selected ID, that walk is cheap. For a large snapshot, such as every fixture in the show, the walk is expensive, and with `useStore` it runs once per component that reads the store.

`useSharedStore`, in `lib/use-shared-store.ts`, keeps one Solid copy per Nanostores store and hands the same accessor to every component that calls it. Each update is reconciled once, however many components are mounted, and the copy and its listener are released when the last of those components unmounts. Components read the same values either way, so only the cost changes.

Follow this rule when you choose:

- Use `useSharedStore` for a large collection store that several mounted components read, such as `fixtures`, `groups`, `fx`, or `sceneObjects`.
- Use `useStore` for everything else. It is the default.

In development builds, end-to-end test builds, and the browser demo opened with `?e2e=1`, the stores are also available in the browser console as `window.appStores`. Other shipped builds don't expose them.

Put a value in a context, not a global store, when two instances of the same panel must not share it.

## From engine message to rendered panel

Engine state reaches a panel through a transport worker, a typed handler registry, and a store. The following diagram follows one message, using the clip definitions that the engine sends after you store a change to `First playback`:

```mermaid
flowchart TB
  accTitle: From engine message to rendered panel
  accDescr: The engine publishes a ClipDefinitions message. The websocket host sends it to the transport worker in the browser, which decodes it. Once per animation frame the main thread pulls decoded messages from the worker. The handler registry routes ClipDefinitions to the clip handler, which writes the clips store. The Clips panel reads the store and Solid updates the rendered rows.
  engine([Engine publishes ClipDefinitions]) --> host[Websocket host]
  host --> worker[Transport worker<br/>decodes and stages messages]
  worker -- pulled once per animation frame --> main[Main-thread engine runtime]
  main --> registry{{Message handler registry}}
  registry --> handler[Clip handler]
  handler --> store[(clips store)]
  store --> panel[Clips panel controller]
  panel --> dom([Updated rows on screen])
```

Each step has one job:

1. The engine publishes a message. Every message type is a Rust enum variant, and typeshare generates the matching TypeScript type, so handlers are typed against the engine's own definitions.
1. A web worker owns the connection and decodes each binary message, which uses Concise Binary Object Representation (CBOR). Decoding off the main thread keeps rendering smooth. The worker keeps ordered, lossless messages in a queue and keeps only the newest copy of each droppable snapshot type, so a slow frame never builds up stale snapshots.
1. The main thread pulls staged messages once per animation frame and dispatches each one. Parameter values also go straight to the 3D visualizer's fast path before dispatch.
1. The handler registry looks up the handler for the message type. Each domain registers its handlers in one `lib/ws/<domain>-handlers.ts` file, registering the same type twice throws, and an unhandled type logs a warning.
1. The handler writes the store with a named action, so the Nanostores logger shows which message changed it.
1. Components that read the store re-render only the parts that changed.

When you add a message type on the engine side, add a handler for it and add the type to the list in `main-thread-handlers.node.test.ts`, which checks that every listed type reaches a handler.

In the browser demo, the same worker runs the engine itself, compiled to WASM, instead of opening a websocket. Everything from the main-thread pull onward is identical. For the connection, resync, and delta encoding, see [how the engine and the web UI talk](client-protocol.md).

## Sending commands

A panel sends work to the engine as a command or an update, the same split that [control layers](../engine/control-layers.md) describes on the engine side. Commands go through the shared `commandClient` from `lib/engine-commands.ts`, and updates go through the engine runtime. The following table lists the ways to send:

| Method | Returns | Use it when |
|--------|---------|-------------|
| `commandClient.emit` | The command ID right away, or `null` if the command wasn't sent | The panel doesn't need the result, because the engine's next state message shows the outcome. Most services use it. |
| `commandClient.invoke` | A promise of the `CommandResult` | The caller needs to know whether the command succeeded before it continues, such as closing a dialog only after a save. |
| `engineRuntime.sendUpdate` | Whether it was sent | Continuous, untracked state, such as watching a DMX universe. Updates have no command ID and no undo. |

Both command methods take a module name and a typed command. Don't call the runtime's own `sendCommand` or `sendCommandAndAwait` from a feature. `pnpm run check:command-architecture` fails when you do.

The following diagram shows a command's round trip when you press play on `First playback` in the **Clips** panel:

```mermaid
sequenceDiagram
  accTitle: Command round trip
  accDescr: The Clips panel calls a clip service, which emits a StartClip command through the command client. The command client passes it to the engine runtime, which adds a command ID and posts it to the transport worker, which sends it to the engine. The engine replies with a CommandResult and with new state, which the handlers apply to stores.
  participant Panel as Clips panel
  participant Client as Command client
  participant Runtime as Engine runtime
  participant Worker as Transport worker
  participant Engine
  Panel->>Client: emit(ClipCommand, StartClip)
  Client->>Runtime: command envelope
  Runtime->>Worker: submit with command ID and undo ID
  Worker->>Engine: command
  Engine-->>Worker: CommandResult and state messages
  Worker-->>Runtime: pulled on the next frame
  Runtime-->>Panel: stores update, waiter resolves
```

Every command gets a command ID, which also serves as its undo ID unless the caller sets one. When the `CommandResult` arrives, its handler resolves any waiting promise, updates the console scrollback, and shows an error toast for a failed command. You don't need to report failures yourself unless you want a more specific message.

> [!WARNING]
> Don't change a store to predict what a command will do. If the engine rejects the command, or applies it differently, the UI shows something the engine doesn't have. Wait for the engine's state message.

## Shared logic through the WASM bridge

Some rules must behave the same in the UI and the engine, such as the command grammar, spatial selection, and sequence timing projections. The `wasm-bridge` crate compiles those Rust functions to WebAssembly, and `lib/wasm-bridge.ts` wraps them in typed async functions for the UI. The UI uses the bridge to:

- Autocomplete, validate, and split command-line input.
- Parse and format spatial selections and Step FX phase expressions.
- Project sequence lookahead and duration summaries for display.
- Read reserved output target keywords.

The bridge gives the UI the engine's answer without a round trip. It doesn't make the UI authoritative: anything the operator commits still goes to the engine as a command, and the engine checks it again.

> [!WARNING]
> Don't reimplement an engine rule in TypeScript. A copy drifts from the engine and shows the operator something the engine won't do. If the UI needs the rule, expose it through the bridge, or ask the engine with a command and use its result.

After you change a crate the bridge calls, such as `cmd-parse`, rebuild it with `pnpm run wasm:bridge --dev`. The [crate map](crate-map.md#what-the-wasm-bridge-exports) lists the bridge's exports and the crates behind them.

## Logging and error reporting

Use the module logger in `lib/logger.ts`, not `console.log`. Create one logger per file with `const log = getLogger(import.meta.url)`. The logger derives the module name from the file's path below `webui/`, with slashes replaced by colons, so `lib/engine-runtime.ts` logs as `lib:engine-runtime`.

Log levels use the same syntax as `RUST_LOG`. The default is `debug` in development and `info` in other builds. You can change levels at runtime from the browser console with `nightfallLog.configure('warn,engine-runtime=debug')`, which persists in browser storage. A `logLevel` URL parameter applies a level for one page load only and isn't saved. A module override matches a module's full name or its trailing path segments.

When you add temporary debug output, put a `// Debug` comment above it so it's easy to find and remove.

Uncaught errors are handled once for the whole app. The entry module installs a reporter before the app's modules load, so even errors while they load are caught. The reporter shows the operator a fatal error dialog and, on native hosts, forwards the error to the engine, which decides whether to send an error report based on the operator's consent.

## Overlays and dialogs

A modal dialog in Nightfall is a native `<dialog>` opened in the browser's top layer, and everything outside it becomes inert. A menu or tooltip mounted on the document body would render beneath an open dialog and ignore clicks. To avoid this, all floating UI mounts through `overlayHost(anchor)`, which returns the dialog that contains the anchor, else the frontmost open dialog, else the document body. The shared `Popover` already does this. Call `overlayHost()` yourself only when you build floating UI that can't be a `Popover`.

Build modal dialogs with the shared `Dialog` component, which owns the backdrop, the close button, and every way to close. App-wide overlays that aren't tied to one panel, such as the connection overlay and the global context menu, live in `components/overlays`.

## Add a panel

The following steps add a panel to a feature. For a small working example, compare with the `history` feature's **Undo Stack** panel, which keeps its two files at the feature root because it is the feature's only panel:

1. In `features/<domain>/panels/`, create the panel component as the default export of `<name>-panel.tsx`. Type its props as `BasePanelComponentProps`, and read engine state from the stores in `state/appStores.ts`.
1. Next to it, create `<name>.definition.ts`, which default-exports `definePanel({ ... })` with a `panelId` of the form `panel-<Name>`, a unique `componentName`, a `title`, an `icon`, `minWidth`, `minHeight`, `showInPalette`, `singleton`, and `loadComponent: () => import("./<name>-panel")`.
1. Import the definition in `lib/panel-manifest.ts` and add it to `PANEL_MODULES`.
1. If the panel has properties, add `RENDER_PROPERTIES_CAPABILITY.id` to its `capabilities` and call `usePropertiesInspector` with the panel's ID from the component or its controller.
1. If the panel can reveal show objects, add `REVEAL_OBJECT_CAPABILITY.id`, register a handler with `useRevealObjectCapability`, and add the panel ID to the expected list in `lib/panel-definitions.node.test.ts`.
1. Put command senders in `services/` and pure logic in `model/`, and export anything other features need from the feature's `index.ts`.
1. Run `pnpm run lint`, `pnpm run typecheck`, and `pnpm run test:webui-node`.
1. Open the panel with **Open** `<title>` from the command palette (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>), and check it with a Playwright spec as the quality checks section of `CONTRIBUTING.md` describes.

## In the code

| Concept | Where to look |
|---------|---------------|
| Layer import rules and the exception list | `webui/architecture-boundaries.node.test.ts`, `config/architecture/webui-boundary-exceptions.json` |
| Shared component rules | `webui/shared-dialogs.node.test.ts`, `webui/shared-overlays.node.test.ts`, `webui/shared-segmented-controls.node.test.ts`, `webui/shared-tables.node.test.ts` |
| Panel definitions and the manifest | `webui/lib/panel-module.ts`, `webui/lib/panel-manifest.ts`, `webui/lib/panel-definitions.ts` |
| Panel registration and Dockview | `webui/lib/panel-registration.ts`, `webui/lib/panel-registry.ts`, `webui/components/shell/docking/dockview/dockview-app.tsx` |
| Panel capabilities | `webui/lib/panel-capabilities/`, `webui/lib/panel-capability-registry.ts`, `webui/components/providers/panel-capabilities/context-core.ts` |
| Properties panel | `webui/features/property-inspector/` |
| App-wide providers | `webui/components/shell/app/app-providers.tsx` |
| Layouts | `webui/lib/layout-management.ts`, `webui/lib/layoutStorage.ts` |
| Global stores | `webui/state/appStores.ts`, `webui/lib/use-nanostore.ts`, `webui/lib/use-shared-store.ts` |
| Solid 2.0 style effects | `webui/lib/solid-compat.ts`, `webui/lib/async-value.ts`, `biome.jsonc` |
| Data grid package and its app wrapper | `packages/data-grid/`, `webui/components/widgets/nightfall-data-grid/index.tsx` |
| Fixture editor window | `webui/components/shell/app/fixture-editor-app.tsx`, `webui/features/fixture-editor/services/editor-window.ts` |
| Transport worker | `webui/lib/engine-runtime-worker-core.ts` |
| Main-thread runtime and command sending | `webui/lib/engine-runtime.ts`, `webui/lib/command-client.ts` |
| Message handlers | `webui/lib/ws/message-registry.ts`, `webui/lib/ws/main-thread-handlers.ts`, `webui/lib/ws/<domain>-handlers.ts` |
| Command results | `webui/lib/ws/command-result-handlers.ts` |
| Generated message types | `webui/types/index.ts` |
| WASM bridge | `crates/wasm-bridge/src/lib.rs`, `webui/lib/wasm-bridge.ts`, `webui/lib/wasm-module.ts` |
| Logging | `webui/lib/logger.ts` |
| Error reporting | `webui/lib/report-uncaught-errors.ts`, `webui/lib/error-report-forwarding.ts` |
| Overlay host | `webui/components/ui/modal/dialog-stack.ts` |
| Example panel | `webui/features/history/definition.ts`, `webui/features/history/panel.tsx` |

## Related topics

- [How the pieces fit together](system-overview.md)
- [How the engine and the web UI talk](client-protocol.md)
- [Control layers](../engine/control-layers.md)
- [UI design principles](../contributing/ui-design-principles.md)
- [Shared UI components README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/README.md)
- [Design lab README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/design-lab/README.md)
- [Quality checks and browser tests in CONTRIBUTING.md](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/CONTRIBUTING.md#quality-checks-and-browser-tests)
