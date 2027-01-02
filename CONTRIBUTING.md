<!-- markdownlint-disable MD033 -->
# Contributing <!-- omit in toc -->

For desktop artifact builds and the tagged-release procedure, see [Desktop builds and releases](docs/desktop-releases.md).

Every PR must include user-facing `Notes:` in its description, or explicitly omit
them with `Notes: none (specific reason)`. See [Writing release notes](docs/contributing/writing-release-notes.md)
for what to write, and [PR release notes](docs/contributing/release-notes.md) for the syntax and the
required check. No changelog fragment files are needed.

Detailed contribution guides live in [`docs/contributing/`](docs/contributing/).

- [Legal](#legal)
- [Getting started](#getting-started)
  - [Required setup](#required-setup)
    - [General dependencies](#general-dependencies)
    - [macOS](#macos)
    - [Linux](#linux)
    - [Windows](#windows)
    - [Nightfall setup](#nightfall-setup)
    - [Git hooks](#git-hooks)
      - [Beads (optional)](#beads-optional)
    - [Optional tools](#optional-tools)
  - [Running Nightfall](#running-nightfall)
  - [Error reports](#error-reports)
  - [Quality checks and browser tests](#quality-checks-and-browser-tests)
    - [Chromium graphics and Vite modes](#chromium-graphics-and-vite-modes)
    - [Visualizer optics and performance tests](#visualizer-optics-and-performance-tests)
  - [Building the documentation](#building-the-documentation)
  - [Validating showfile restore idempotency](#validating-showfile-restore-idempotency)
  - [Debugging command parser](#debugging-command-parser)
  - [Performance profiling](#performance-profiling)
  - [Microbenchmarks](#microbenchmarks)

## Legal

Contributions are welcome under the project's [license](LICENSE). Before a contribution can be merged, contributors must accept the [Nightfall Contributor License Agreement (CLA)](https://cla-assistant.io/stewartadam/nightfall-lightdesk) through the project's CLA service and sign off each commit under the [Developer Certificate of Origin (DCO)](https://developercertificate.org/). These are separate requirements: the DCO attests to your right to submit the contribution, while the CLA grants the maintainer rights to use and license it.

A CLA can look intimidating. Its purpose is to make long-term maintenance practical: as a codebase and its contributor community grow, tracking permissions and contacting every past contributor for a license change can become difficult or impossible. The CLA establishes those permissions up front, including the ability to relicense contributions or offer multiple licenses. You retain ownership and can use and license your own contributions independently; the maintainer can also license them under open-source, commercial, or proprietary terms without seeking further permission or owing payment. Third-party material remains subject to its own license.

If the `license/cla` check on your PR stays at "Waiting for status to be reported", ask a maintainer to comment `/recheck-cla` on it.

Please read the linked CLA and DCO before contributing. Those documents contain the full terms; we link to their maintained versions rather than duplicate them here.

To attest to the DCO, add a sign-off to each commit using your configured Git identity:

```sh
git commit -s -m "commit message"
```

This adds a trailer in the following format:

```text
Signed-off-by: Your Name <Your@Email.tld>
```

The sign-off email must match the commit's author email, or the DCO check on the pull request fails. The `commit-signoff` prek hook rejects commits whose sign-off doesn't match, before they reach a pull request.

First-party source files must include the `SPDX-License-Identifier: MPL-2.0`
comment and Mozilla MPL 2.0 notice. The `insert-license` prek hook checks the
complete header using the templates in `config/license-headers/`. When a header
is missing, the hook inserts it and stops the commit so you can inspect and stage
the change. Script shebangs remain first. Imported third-party code retains its
original license; the framepace source file is explicitly excluded.

Run `pnpm exec prek run insert-license --all-files` to check all tracked source files.

## Getting started

### Required setup

#### General dependencies

Install Git, [Git LFS](https://git-lfs.com/), [rustup](https://rustup.rs/), **Node.js 24**, matching `.nvmrc` and the CI environment (`nvm install && nvm use` if you use nvm), and [pnpm](https://pnpm.io/installation) (`corepack enable pnpm` works with Node.js 24). pnpm runs the version pinned by `packageManager` in `package.json`. Keep `pnpm-lock.yaml` and `Cargo.lock`; use `pnpm install --frozen-lockfile` and Cargo's `--locked` flag to reproduce their dependency versions.

Rustup reads `rust-toolchain.toml`, which pins the nightly compiler and installs rustfmt, Clippy, and the `wasm32-unknown-unknown` target. Do not substitute a stable compiler or set `RUSTUP_TOOLCHAIN` when validating a change. Update the pin deliberately with native and WASM validation.

`pnpm run setup`, described in [Nightfall setup](#nightfall-setup), installs the pinned Cargo tools: the type generator used by `pnpm run typeshare`, the Rust test runner used by the push hook, the workspace-hack manager and unused-dependency checker used by the commit hooks, the license collector used by distribution builds, wasm-pack for the WebAssembly packages, mdBook for the documentation, and Worktrunk (`wt`) for Git worktrees. To install or update only these tools, run:

```sh
pnpm run setup:tools
```

`config/cargo-tools.json` pins each tool's version, the way `rust-toolchain.toml` pins Rust, and CI installs the same versions from it. The script installs tools that are missing or at another version, with `cargo-binstall` when you have it and `cargo install --locked` otherwise. Name tools to install only those, for example `pnpm run setup:tools mdbook`. Run it again after the manifest changes. Tools that only some contributors need, such as `bd`, are pinned in `config/optional-tools.json` and installed only when named.

`crates/workspace-hack` is generated by [cargo-hakari](https://docs.rs/cargo-hakari). It enables the union of
third-party dependency features used anywhere in the workspace, so `cargo run`, `cargo test -p <crate>`, and the
commit hooks reuse the same build artifacts instead of recompiling dependencies with different features. After
adding, removing, or changing a dependency or crate, run:

```sh
cargo hakari generate && cargo hakari manage-deps --yes
```

`manage-deps` adds the dependency as a plain `[dependencies]` line. Move it into the crate's
`[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` section: the workspace-hack carries native-only
features (such as Tokio's networking) that break the `wasm32` browser builds, so it must never reach them.
A new proc-macro crate instead belongs in `workspace-members` under `[traversal-excludes]` in `.config/hakari.toml`:
proc macros compile for the host even during a `wasm32` build, so the gate cannot keep the workspace-hack out.

The WASM bridge (`crates/wasm-bridge`) only needs plain types and constants, so keep Bevy out of its
dependency tree. A crate the bridge uses that also defines ECS types puts its Bevy derives behind an
optional, default-on `ecs` feature (`#[cfg_attr(feature = "ecs", derive(bevy_ecs::prelude::Resource))]`),
and the bridge depends on it with `default-features = false`; `nightfall-io` follows this pattern.
Verify with `cargo tree -p nightfall-wasm-bridge --target wasm32-unknown-unknown -e normal -i bevy_ecs`,
which should report that `bevy_ecs` is not in the tree.

Vite, Tauri CLI, Playwright, and prek are project dependencies; `pnpm install --frozen-lockfile` installs them. No other global Node.js packages are required for an ordinary contribution.

#### macOS

Install Apple's command-line developer tools for the native linker and SDK:

```sh
xcode-select --install
```

Add your terminal application (and any IDE or Git client you push from) under **System Settings → Privacy & Security → Developer Tools**, then quit and reopen it. macOS otherwise scans every newly built executable the first time it runs, and because each Rust rebuild produces fresh test binaries, that scan dominates test time: on an Apple Silicon Mac it added 25–45 seconds to every push-hook test run. The setting only applies to processes the application starts after it is relaunched, and hooks inherit it from whichever application runs `git push`.

#### Linux

On Ubuntu/Debian, install the native build and audio dependencies. GTK and WebKit are also needed for the desktop application and the repository's Tauri-inclusive checks:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libasound2-dev libgtk-3-dev libwebkit2gtk-4.1-dev
```

Other distributions need the equivalent development packages. For browser tests, install Chromium and Firefox and their Linux system dependencies through the repository wrapper after `pnpm install --frozen-lockfile`:

```sh
pnpm run playwright:install --with-deps
```

#### Windows

Install the MSVC linker and Windows SDK using Visual Studio Build Tools with the **Desktop development with C++** workload:

```cmd
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools;includeRecommended"
```

The desktop shell also requires the Microsoft Edge WebView2 runtime. Use **Git Bash** for the shell commands in this guide. Package scripts use POSIX syntax; `pnpm-workspace.yaml` enables pnpm's `shellEmulator`, so they run the same way from any Windows shell.

#### Nightfall setup

After you install the dependencies for your platform, run these commands from
the repository root on macOS, Linux or Windows. Keep the `run`: in older pnpm
versions, `pnpm setup` is a built-in command that edits your shell profile.

```sh
pnpm run setup
cargo build --tests --locked
```

`pnpm run setup` configures Git LFS and pulls the assets, then installs the pinned Rust toolchain, the pnpm dependencies, the [Git hooks](#git-hooks) and the pinned Cargo tools. It also creates `.env` and generates the TypeScript types and both WASM packages. Run it again whenever a checkout looks incomplete: it keeps an existing `.env` and skips or quickly repeats finished steps. Pass `--skip-wasm` to leave out the WASM packages, which take most of the time. `scripts/setup-checkout.mjs` lists the steps, and a new step that every machine needs belongs there.

`wasm` builds both WASM packages with the pinned wasm-pack from `pnpm run setup:tools`. Day-to-day, the dev server only needs the
bridge (`pnpm run wasm:bridge --dev`), which is what the post-merge hook,
worktree setup and the dashboard's `wasm` service rebuild. Build the embedded
demo engine with `pnpm run wasm:demo --dev`
when trying demo mode in the dev server, or after changing its exported API,
since `pnpm run typecheck` reads its generated declarations. The Playwright
wrapper rebuilds both packages before every local test run.

Production web and Tauri builds generate dependency notices with the pinned
`cargo-about` from `pnpm run setup:tools`.
See [distribution notices](docs/internal/src/contributing/distribution-notices.md)
for packaging and dependency-update requirements.

`pnpm run setup:env` writes the ignored `.env` and configures the shared Playwright browser location. It keeps the existing backend port or uses 3030 for a new clone. To choose a port, run `pnpm run setup:env --port=3544`. This command rewrites the file. The full setup command leaves an existing `.env` untouched.

On macOS, setup creates a local `.kache.toml` that inherits your [kache](https://github.com/kunobi-ninja/kache) settings and disables executable caching for this checkout. This avoids running `dsymutil` for each test executable. If you already have a project configuration, setup keeps it. To apply the same setting, set `cache_executables = false` under `[cache]` in that file.

The backend port is `NIGHTFALL_PORT` in `.env`; Vite uses the following port. For example, `NIGHTFALL_PORT=3544` gives a web UI at `http://localhost:3545`. Keep the existing Cargo target directory, including when another worktree is building. A build lock means another build is using those artifacts.

The WASM build generates both the application bridge and worker-local browser runtime, including its curated component FX artifact. Generated WASM assets and TypeScript types are prerequisites for running the UI from a clean checkout.

Beatgrid detection uses a Rust mel-spectrogram frontend and the MIT-licensed Beat This model pipeline with RTen. The app offers an optional model download when you first request beat detection, or from Settings → Editors. It verifies the checksum and stores the weights in the application data directory for offline reuse. The download prompt includes the full license notice, also available in `webui/assets/models/beat-this/NOTICE.md`. Existing saved beat grids and playback do not require the model.

A clean clone does not include a personal fixture or object library. Put compatible fixture definitions in the application's data directory, as described in the [Fixture Library guide](docs/src/user-guide/panels/fixture-library.md). Set `NIGHTFALL_DATA_DIR` in `.env` to an isolated writable directory for development. Use `NIGHTFALL_SAMPLE_DATA=1` when you intentionally want the engine's generated sample show data; do not enable it against a show you intend to preserve unchanged.

Setup installs Worktrunk (`wt`) locally and in cloud sessions. To install it on its own, run `pnpm run setup:tools worktrunk`. `wt switch --create <branch>` runs the repository hooks to create the environment, install packages, generate types/assets, and seed build and application data from the main worktree. These hooks assume the general prerequisites above are installed. Check their output before starting services; a background build may still be running.

When a branch's work has landed, run `wt done` in its worktree, or
`wt done <branch ...>` from another worktree. A branch whose commits are already
in origin's default branch is removed without consulting GitHub; offline, the
last fetched copy of that branch is used. Otherwise the alias asks the
authenticated `gh` CLI for a merged PR in the `origin` repository (for example a
squash merge), fetches the PR's actual target (`main`, `develop`, or another
branch), and uses it for Worktrunk's normal merge-safety checks without changing
the repository's default branch or pulling another worktree. Branches with
neither are kept, their unmerged commits are listed, and the command exits with
an error after cleaning up the rest. Local commits that are not integrated into
the target keep their branch, and dirty worktrees are refused. For forced
cleanup, use `wt remove` directly. Run `wt done -- --help` for supported options.

Claude Code creates its own worktrees for `claude --worktree`, desktop app and
Remote Control sessions, and isolated subagents. The `WorktreeCreate` and
`WorktreeRemove` hooks in `.claude/settings.json` route them through
`scripts/claude-worktree-hook.mjs`, so they get the same Worktrunk setup as
`wt switch --create`. New branches start from `origin/HEAD` at Worktrunk's
configured path, with the blocking pre-start hooks (`.env`, `pnpm install`,
typeshare) finished before the session starts. At session end, `wt remove`
stops the worktree's services and removes it. Dirty worktrees are kept, and
branches with unmerged commits survive the worktree. Keep personal Claude Code
settings in `.claude/settings.local.json`.

Cloud agents run `pnpm run setup --skip-wasm` through a script that adds what
their containers need:

| Service | Script | Adds |
| --- | --- | --- |
| Claude Code | `.claude/hooks/cloud-session-start.sh` | Native libraries, `cargo-binstall`, faster and smaller Rust builds, Playwright browsers and the beads database. |
| Codex Cloud | `.codex/hooks/cloud-setup.sh` | Faster and smaller Rust builds, Playwright browsers, and the Beads and Dolt clients. |

For a Debian 13 x86-64 Codex Cloud machine, set **Install script** to the
following commands. Adjust the checkout path if needed. The image must
provide Git LFS, Node.js with Corepack, a C compiler, pkg-config, the ALSA
runtime and the Playwright system libraries.

```sh
cd /workspace/nightfall-lightdesk
bash .codex/hooks/cloud-install.sh
```

The installer prepares the headless development tools without sudo, writes
the shell settings under `/workspace` and runs checkout setup. For desktop
builds, also provide the [Linux desktop dependencies](#linux).

In **Start skill**, instruct the agent to run the first two commands in
each Bash shell. Run the third once on every fresh or restored checkout
and again after dependency updates.

```sh
source /workspace/nightfall-cloud-env.sh
cd /workspace/nightfall-lightdesk
bash .codex/hooks/cloud-setup.sh
```

The installer saves its full output to `/workspace/.cache/nightfall-cloud-install.log`.
Each checkout setup refreshes `/workspace/.cache/nightfall-cloud-setup.log`
without overwriting the install log.

The hook runs `pnpm run setup --skip-wasm`, then installs the browsers and
the pinned Beads and Dolt clients. Run the pnpm command directly for a
checkout that doesn't need those tools. If you use Beads, run
`scripts/sync-beads.sh` after the session starts to keep private issues
out of the snapshot.

Run setup even if the hooks exist. Cached hooks can still point to a version
of prek that pnpm removed. Cache dependencies and tools in the snapshot.
Leave Cargo and WASM builds to the running checkout so the snapshot doesn't
carry stale build artifacts.

**Running Node.js tests in Codex Cloud**

When the container runs `tail` as PID 1, run the test suite under Tini.

```sh
/workspace/.sysroot/usr/bin/tini -s -- pnpm test
```

The process cleanup tests in `scripts/owned-process.node.test.mjs` wait for
descendant process IDs to disappear. When a parent exits first, `tail`
adopts the orphaned processes but never reaps them. Their IDs remain visible
after exit, so the tests can time out. The `-s` flag makes Tini adopt and
reap those processes instead. If PID 1 already reaps orphans, use `pnpm test`
directly.

**Optional HTTP signing in Codex Cloud**

Leave the signing variables unset to keep your existing Git configuration.
To sign commits with an agent account, register its Ed25519 public key as a
GitHub signing key. Configure these settings before running setup.

| Setting | Value |
| --- | --- |
| `HTTP_SSH_SIGNER_URL` | HTTPS endpoint ending in `/v1/sign` |
| `HTTP_SSH_SIGNER_TOKEN` | Network secret scoped to the exact signing host |
| `HTTP_SSH_SIGNER_PUBLIC_KEY` | OpenSSH public key from a trusted source, starting with `ssh-ed25519` |
| `HTTP_SSH_SIGNER_NAME` | Git author and committer name |
| `HTTP_SSH_SIGNER_EMAIL` | Verified account email or GitHub noreply address |

The [reference client](https://github.com/stewartadam/http-sshsig-signer)
works with any compatible service. It posts the raw 64-byte SHA-512 digest
with bearer authentication and expects an armored Ed25519 SSHSIG for the
`git` namespace. It verifies each response against the pinned key.
Keep the private key on the service. Setup configures only this checkout
and preserves an existing allowed-signers file. If you manage that file,
add the agent's email and public key there to verify commits locally.

In Claude Code, the environment's setup script starts in the
directory that holds the checkouts and can't read the environment's variables:

```sh
cd nightfall-lightdesk
# Optionally export BD_SYNC_REMOTE here for private issue sync.
CLAUDE_CODE_REMOTE=true bash .claude/hooks/cloud-session-start.sh
```

`.claude/settings.json` also registers the Claude Code script as a
`SessionStart` hook. That hook covers a cloud session with this repository
alone. Claude Code ignores repository hooks in project threads and in sessions
with several repositories, so those depend on the environment's setup script.
The hook does nothing on local machines.

Sample MP3s are tracked with Git LFS and packaged as external resources. Run
`git lfs pull` before packaging or creating a sample show in development. Rust
compilation does not read or embed these files. Debug backends read the source
assets unless a `sample-audio` directory exists beside the executable. Packaged
desktop apps use Tauri's resource directory; standalone release backends require
`sample-audio/lofi.mp3` and `sample-audio/rap.mp3` beside their executable.

Run `pnpm run package:sample-audio <executable-directory>` to validate and copy
standalone backend resources. Each new sample show receives its own copy, so
saved shows remain portable. Replacing packaged tracks affects future sample
shows without recompilation. Updating a track uses normal `git add`, signed-off
commits, and `git push`; the LFS pre-push hook uploads its contents.

#### Git hooks

This project uses [prek](https://prek.j178.dev) to enforce quality gates during development.
`pnpm run setup` refreshes `pre-commit`, `commit-msg`, `pre-push`, `post-merge`
and `post-rewrite` on each run. With Git 2.54 or later, prek registers them in
Git's config, and `git hook list <hook>` shows them. Earlier versions get files
in `.git/hooks`. Both preserve the Git LFS hooks for `pre-push` and
`post-merge`. Avoid `prek install --force` because it can remove them.

##### Beads (optional)

Make sure the global bin directory from `pnpm bin -g` is on your `PATH`.
Install the same version of `bd` as the cloud hook and chain its hooks to
the existing ones. Repeat this when the pin in `config/optional-tools.json` changes.

```sh
pnpm run setup:tools bd
bd hooks install --chain
```

You can keep Beads local or sync it through your own private repository.
Never push issues to this repository or commit the private URL. For Codex
Cloud or Claude Code cloud, set `BD_SYNC_REMOTE` to the private Dolt remote URL once
you've published the database on `refs/heads/beads-data`. Beads 1.4.2
reads `BD_SYNC_REMOTE` as an override for `sync.remote`, so scope it to
the checkout or cloud environment that uses that database.
[ADR 10](docs/adr/0010-beads-storage-on-a-git-branch.md) explains why the
hook clones that Git branch.

If your remote moved from `claude/beads-data` to `beads-data`, reconnect
each existing clone before syncing. Stop other sessions first. Use the
Dolt CLI (`brew install dolt` on macOS) and set `BD_SYNC_REMOTE` to the
same private URL as before. Substitute your database name for `beads` if
it differs. These commands preserve local commits.

```sh
(
  : "${BD_SYNC_REMOTE:?Set the private Dolt remote URL first}"
  cd .beads/embeddeddolt/beads &&
    dolt remote remove origin &&
    dolt remote add --ref refs/heads/beads-data origin "$BD_SYNC_REMOTE" &&
    dolt fetch origin &&
    dolt branch -u origin/main main
) && bd dolt pull
```

Local Claude Code sessions run `bd sync` on start through
`.claude/hooks/beads-sync.sh`, which pulls other machines' changes and pushes
anything left over, and push unpushed issue writes at the end of each turn
through `.claude/hooks/beads-push.sh`, which needs the dolt CLI and `jq`.

Project threads and cloud sessions with several repositories don't run these
hooks, and other tools don't have them. There, run `scripts/sync-beads.sh` before
you read issues and `bd dolt push` after you change them. In a new cloud
container, the script also clones the database. Setup usually can't, because it
runs before the container can reach private repositories.

Dolt records a commit for every issue write, so run `bd flatten` occasionally
to drop history and keep the synced data small. Flattening rewrites history every other copy shares, so
push it with `dolt push --force origin main` from the database directory and
have other machines clone the database again.

#### Optional tools

```sh
# expands macros
cargo install --locked cargo-expand

# performance profiling
cargo install --locked samply
cargo install cargo-samply

cargo install --git https://github.com/rust-lang/measureme --branch stable summarize
cargo install --git https://github.com/rust-lang/measureme --branch stable crox

# show unused dependencies
cargo install cargo-udeps

# automatically upgrade packages
cargo install cargo-edit

# cleanup cache
cargo install cargo-cache
```

In the future these Cargo commands can be updated with:

```sh
cargo install cargo-update
cargo install-update -a
```

### Running Nightfall

The backend engine can be started with `cargo run`, and the web UI with `pnpm run dev`. The workspace-hack crate
keeps third-party dependency features identical across `cargo run`, `cargo test -p <crate>`, and the commit hooks,
so switching between them reuses build artifacts.

To try the web UI from another device on your network, such as a phone, start
Vite with `pnpm run dev -- --host` and open the printed network URL on the device.
The UI connects to the backend on the same host it was loaded from, so turn on
**External control** in the I/O Transports panel (see the
[user guide](docs/src/user-guide/panels/io-transports.md#external-control)) to
let the backend accept connections from the network. Only enable it on a
trusted network.

Playwright test commands use one parallel worker per available core minus one,
capped at six, and print the chosen count at startup; set
`NIGHTFALL_PLAYWRIGHT_WORKERS` to choose another pool size. Each worker claims a
temporary loopback port pair, and every test starts a freshly seeded backend on
its backend port. The run sanitizes one seed copy,
then uses copy-on-write filesystem clones for each test when supported. The seed
includes only the stable `default`, `sample`, fixture-library, FX-module, and
object-library data from the worktree's `NIGHTFALL_DATA_DIR`, with physical
transports initially disabled. When that directory lacks the `default` or
`sample` showfile, as on a fresh machine or CI runner, both are seeded from
`crates/app-runtime/tests/data/procedural-showfile-parse-data.json` instead, so
every backend starts with saved shows and no show open. This keeps tests from mutating a developer
session or inheriting backend world and undo state from another test. Owned
services and disposable data are removed after each test and swept again when
Playwright exits.

For GPU tests on Linux or to override browser launch flags, see
[Chromium graphics and Vite modes](#chromium-graphics-and-vite-modes).

All workers share one web server per run. Native runs build the web UI once
with `vite build --mode e2e` (while Cargo checks the backend) and serve that
bundle with `vite preview`, so tests exercise production bundles instead of
Vite's per-module dev waterfall. A fixture sets a `nightfall-playwright-backend`
cookie with the test's backend port, and the server's `/api` and `/ws` proxies
route each request by it. e2e builds always send backend traffic to their own
origin, and the dev server does the same with `NIGHTFALL_VITE_PROXY=1`. Requests
without the cookie reach an unused port and fail.
[ADR 1](docs/adr/0001-playwright-page-loads.md) records the design.

A build does not pick up source edits until the next run. For quick
edit-and-rerun loops, pass `--vite-mode dev` to serve the Vite dev server
instead; only the first page load of the run compiles the app. Specs that
exercise hot module replacement skip themselves outside dev mode;
`pnpm run test:webui-hmr` runs them on the dev server.
Embedded-demo runs default to the dev server.

```sh
pnpm run test:webui-playwright --vite-mode dev webui/e2e/command-palette.spec.ts
```

The dev server runs with `NIGHTFALL_VITE_WARMUP_PANELS=1`, which makes Vite
scan every lazily loaded panel for dependencies and pre-transform the app at
startup. Set it yourself when running `pnpm run dev` to trade a slower dev-server
start for faster first panel opens.

Specs observe and drive the app through its test hooks rather than importing
source modules, which only the dev server can serve.
`window.__nightfallTest` offers lifecycle promises (`whenShellInteractive`,
`whenResynced`, `whenLayoutApplied`, `whenShowfileLoaded`) and runtime
handles, and `window.appStores` holds the stores. Browser-side harnesses and
the app internals white-box specs need load with
`await window.__nightfallHarness.load(name)`; `webui/e2e/harness/registry.ts`
lists them, and e2e builds bundle them alongside the blank harness pages under
`webui/e2e/fixtures/`. Dev servers and e2e builds always expose these hooks;
other builds expose them only with `?e2e=1`.

Pass `--target embedded-demo` to run browser-demo tests without building or
starting the native backend. The default target is `native`, which can also be
selected explicitly with `--target native`:

```sh
pnpm run test:webui-playwright --target embedded-demo webui/e2e/browser-demo.spec.ts
```

Pass `--rust-log` through the repository wrapper to set the backend's Rust log
filter for one run. The wrapper consumes this option and forwards the remaining
arguments to Playwright:

```sh
pnpm run test:webui-playwright --rust-log 'nightfall_websocket=trace,nightfall_fx::events=trace,warn' webui/e2e/step-fx-editor.spec.ts --grep 'first-release authoring workflow'
```

Pass `--data-dir` to select the source data directory used to seed a test run
without exporting `NIGHTFALL_DATA_DIR`. The run still copies the stable seed data
into its disposable data root:

```sh
pnpm run test:webui-playwright --data-dir /tmp/nightfall-sample-blueprints webui/e2e/sample-blueprints-visual.spec.ts
```

The Developer Guide covers this tooling in more depth: [working in worktrees](docs/internal/src/contributing/worktrees.md) for day-to-day use and the checklist for adding a service, and [worktree tooling](docs/internal/src/architecture/worktree-tooling.md) for how the hooks, dashboard API, and its clients work.

If you run multiple git worktrees in parallel, start the dashboard API with:

```sh
pnpm run dashboard
```

The dashboard is a Rust program in `worktree-dashboard/` with its own Cargo
workspace and target directory, so it never waits on the app's build. The first
run compiles it, which takes about 30 seconds. It has no hot reload: restarting
it stops every service it started, so restart it by hand after editing its
sources.

Then start the Solid/Vite dashboard UI (with HMR) in a separate shell:

```sh
pnpm run dashboard:ui
```

The dashboard page is served at `/worktree-dashboard.html` and calls the API via Vite proxy (`/worktree-api`).
The API refuses requests whose `Host` isn't this machine or whose `Origin` isn't a
loopback address, so other web pages can't drive it. To open the dashboard page from
another address, such as another device on your LAN, list that origin when you
start the dashboard:

```sh
NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS=http://192.168.1.20:3031 pnpm run dashboard
```
The API discovers all worktrees from `git worktree list`, reads each `.env` (`NIGHTFALL_PORT`), and provides launch/recycle controls plus direct links to each Web UI.
The `docs-user` service runs `mdbook serve docs` on `NIGHTFALL_PORT + 2` and the `docs-dev` service runs `mdbook serve docs/internal` on `NIGHTFALL_PORT + 3`, so each worktree previews its own copy of the user manual and the Developer Guide; both need `mdbook` on the dashboard's `PATH` (see [Building the documentation](#building-the-documentation)).

Each service launch reads that worktree's `.env`, including variable expansion,
and applies it over the environment the dashboard was started with. Start or
recycle the worktree service after changing its `.env`; restarting the dashboard
is unnecessary. The dashboard doesn't load its own checkout's `.env` into its
environment, so that checkout's settings never leak into other worktrees'
services or into the `wt` commands it runs. Set dashboard options such as
`NIGHTFALL_WORKTREE_DASHBOARD_PORT` in the shell that starts it.

New worktrees seed their `.env` from the primary worktree's `.env`, preserving
its settings and comments. Setup then appends the generated port (a block of 10
ports between 3000 and 3999 that no other worktree's `.env` uses, so backend,
web UI and docs ports never collide across worktrees) and shared
Playwright browser path, plus the isolated data directory and disabled network
input/output settings for secondary worktrees. These generated values override
the inherited settings. If the primary `.env` is missing, setup uses only the
generated settings. Later edits to the primary `.env` do not update existing
worktrees.

To manage services from a terminal while the dashboard API runs, use the
Worktrunk `service` alias:

```sh
wt service list                         # every worktree with its port and status
wt service status                       # services of the worktree you are in
wt service restart                      # restart this worktree's backend and wait for it
wt -C ../other service restart -s backend,ui
```

`start`, `stop`, and `restart` target the backend unless `--service` (`-s`)
names others (`backend`, `ui`, `wasm`, `artnet-sender`, `sacn-sender`, `docs-user`, `docs-dev`) or groups (`both` for the backend and web UI, `docs` for both books, `senders`, `all`).
They act on the current worktree; use `wt -C <path>` for another one. Start and
restart wait until each service is reachable (up to `--timeout` seconds, 600 by
default), print the log tail of any service that fails, and exit non-zero on
failure; `--no-wait` returns once the dashboard accepts the request. `--json`
prints the raw result. Removing a worktree first runs
`wt service stop -s all --best-effort`, which gives up after 5 seconds and never
blocks removal. The alias targets `http://127.0.0.1:4780` by default. Set
`NIGHTFALL_WORKTREE_DASHBOARD_URL`, or `NIGHTFALL_WORKTREE_DASHBOARD_HOST` and
`NIGHTFALL_WORKTREE_DASHBOARD_PORT`, to point it elsewhere.

Agents can also manage their own worktree lifecycle through MCP (for example, from Codex or Claude Code). The dashboard serves an MCP server over Streamable HTTP at `/mcp`, so it answers only while `pnpm run dashboard` runs. For Claude Code, run:

```sh
claude mcp add --transport http nightfall-worktree-dashboard http://127.0.0.1:4780/mcp
```

Use `dashboard_list_worktrees` to get paths, then pass a `worktree` path explicitly to:

- `dashboard_worktree_status`
- `dashboard_worktree_manage`
- `dashboard_sender_examples_status`
- `dashboard_sender_examples_manage`

`dashboard_worktree_manage` supports `services=[backend|ui|wasm|artnet-sender|sacn-sender|docs-user|docs-dev|docs|all,...]`.
Use `dashboard_sender_examples_manage` for a sender-focused API with
`senders=[art-net|sacn|all,...]`.

To start the desktop application with Tauri:

```sh
pnpm tauri dev
```

### Testing a taken port

When another program holds the engine's port, the desktop app shows a dialog
instead of starting its engine. The `port_holder` example stands in for that
program. Start it first, then start the desktop application with the same
`NIGHTFALL_PORT`:

```sh
cargo run -p nightfall-websocket --example port_holder -- ignores-quit
```

Run it without a case to list them all. They cover a Nightfall that quits
slowly, refuses to quit, hangs, or freezes, and programs that aren't Nightfall.
Add a port and an address after the case to change where it listens.

To test with real instances, start `nightfall-headless` or the desktop
application twice with a different `NIGHTFALL_DATA_DIR` each. On macOS and
Linux, `kill -STOP <pid>` freezes an instance and `kill -CONT <pid>` resumes it.
The Developer Guide's port conflict requirements list what the dialog must do
in each case.

### Error reports

Only official release builds send error reports. The error service address is
compiled in from the `ERROR_REPORTS_DSN` repository variable when the desktop
workflow publishes a release, so development builds, pull request builds, and
builds from a fork or your own checkout have no address and send nothing, even
when error reports are turned on in **Settings > Privacy**. Building without the
`telemetry` Cargo feature removes error reporting entirely.

To test reporting against your own GlitchTip or Sentry project, set
`NIGHTFALL_ERROR_REPORTS_DSN` to its DSN in `.env` before starting the backend.
An empty value turns reporting off in a build that has an address compiled in.
What reports contain and how operators opt in is described in the
[privacy policy](https://nightfall.live/privacy).

### Package scripts

Run these with `pnpm run <script>`; arguments after the script name are passed
through. Commands for the whole repository use a plain verb; the rest are named
`<area>:<action>`. Keep this table in sync with `package.json`.

| Script | What it does |
| --- | --- |
| `dev` | Start the Vite dev server for the web UI. |
| `build` | Build the production web UI and check that it bundles only the WASM bridge. |
| `tauri` | Run the Tauri CLI, for example `pnpm tauri dev`, `pnpm tauri build [-d]` or `pnpm tauri bundle`. |
| `wasm`, `wasm:bridge`, `wasm:demo` | Build both WASM packages, only the bridge the web UI needs, or only the embedded demo engine. Release by default; pass `--dev` for a faster debug build. |
| `typeshare` | Regenerate `webui/types/index.ts` from the Rust types. |
| `icons:generate` | Regenerate the desktop and mobile app icons from `webui/public/logo.svg`; the macOS icon is placed on Apple's icon grid. |
| `lint` | Run Biome lints on the web UI. |
| `typecheck` | Type-check the TypeScript projects. |
| `autofix`, `autofix:ts`, `autofix:rs` | Apply Biome, rustfmt and Clippy fixes. |
| `knip` | Report unused files, exports and dependencies. |
| `check:command-architecture`, `check:crate-boundaries`, `check:browser-demo-dependencies` | Architecture checks also run by the git hooks or CI. |
| `test` | Run the script tests and the web UI Node tests. |
| `test:scripts`, `test:webui-node` | Run either half of `test`. |
| `test:packet-timing` | Run the sample show with timeline 1 playing and Art-Net and sACN routed from the console for ten seconds, and check each protocol's packets stay on the output tick grid. The test is ignored in normal runs, CI and the push hook because other load on the machine makes it fail, so run it on an otherwise idle machine after changing output scheduling or the engine frame loop. |
| `test:webui-playwright` | Run Playwright specs through the wrapper. Pass `--headed`, `--ui`, `--target embedded-demo` or spec paths. |
| `test:webui-smoke`, `test:webui-hmr` | Run the CI smoke specs, or the dev-server hot-reload specs. |
| `setup` | Set up a fresh clone or repair an existing checkout. `--skip-wasm` leaves out the WASM packages. |
| `setup:env` | Write the checkout's `.env`. Pass `--port=<n>` to choose the backend port. |
| `setup:tools` | Install the pinned Cargo tools, or only the tools you name. |
| `playwright:install` | Install the Playwright browsers into the shared cache. |
| `playwright:install:mesa` | Install the browsers and configure Chromium for Mesa on Linux. |
| `design-lab:build` | Build the design lab as a standalone page in `webui/design-lab/dist/`, from a WASM bridge that is already built. CI publishes it beside the Developer Guide. |
| `demo:build` | Build the WASM packages, then `demo:bundle`. |
| `demo:bundle` | Package the browser demo from WASM that is already built; CI uses this. |
| `demo:test` | Run the browser demo and notice specs against the packaged demo. Run `demo:build` first. |
| `demo:soak` | Loop the demo timeline for five minutes against the packaged demo and check that errors, the engine queue and WASM memory stay bounded. Run `demo:build` first. |
| `visualizer:perf` | Run the optical playback performance benchmark (needs WebGPU). |
| `dashboard`, `dashboard:ui` | Start the worktree dashboard API and MCP server, or its web UI. |
| `gdtf:fetch` | Download the pinned GDTF bench archives from GDTF Share. |
| `gdtf:bench` | Check the pinned bench archives against their committed expectations. |
| `gdtf:corpus` | Check that every GDTF file in `NIGHTFALL_GDTF_CORPUS_DIR` converts or is rejected cleanly. |
| `mvr:samples` | Download the pinned real MVR exports (Capture, Vectorworks) and run the MVR reader tests against them; `mvr:samples fetch` only downloads. |
| `fx-module:install` | Build an FX module and install it into the application data directory. |
| `package:notices` | Generate dependency notices for a desktop target triple (defaults to the Rust host triple). |
| `package:sample-audio` | Copy the sample tracks next to a standalone backend executable. |

### Quality checks and browser tests

Run the checks relevant to your change:

```sh
pnpm run lint
pnpm run typecheck
pnpm run check:command-architecture
pnpm run check:crate-boundaries
pnpm test
cargo fmt --all -- --check
cargo clippy --all-targets --locked
cargo nextest run --tests
cargo test --doc
```

Rust tests run with [cargo-nextest](https://nexte.st/), which executes each test in its own process in parallel and lists tests slower than 10 seconds in its summary. Plain `cargo` commands select every crate under `crates/` and leave out the Tauri desktop shell, which builds with `-p app-tauri`; avoid `--workspace`, which adds it back and changes the feature graph CI uses. The push hook skips doctests, which CI runs; when you change documentation examples, run them the same way CI does with `pnpm exec prek run cargo-doctest --stage manual`. Pass nextest arguments to narrow a run, for example to a crate and everything that depends on it, or to tests whose name matches:

```sh
cargo nextest run --tests -E 'rdeps(nightfall-cues)'
cargo nextest run --tests autocomplete::
```

Each crate links its integration tests into a single `tests/it` binary, because every separate `tests/*.rs` file becomes its own executable. The main reason is macOS: without the [Developer Tools setting](#macos), macOS scans each newly built executable the first time it runs, so every extra test binary adds to each test run after a rebuild (74 integration-test binaries became 20). Each binary also links its own copy of Bevy and the workspace; the link-time saving is smaller and has not been measured separately on Linux. Add new integration tests as a module under `tests/it/` and declare it in `tests/it/main.rs`; shared helpers live in sibling modules and are imported through `crate::`. Only tests that need a custom harness (`harness = false`) get their own target; helpers that such a target shares with `tests/it` live under `tests/support/` and are included by both with `#[path]`.

After changing Rust command parsing or shared types, regenerate with `pnpm run typeshare` and `pnpm run wasm:bridge --dev` before browser validation. Commit and push hooks also run applicable checks and may take several minutes; let them finish and correct failures before retrying.

CI runs prek hooks and script tests independently of native compilation and
WASM builds. TypeScript and WebUI Node checks wait for the WASM assets. Chromium
smoke tests wait for the WASM bridge and the native job, which builds the tested
backend, but not the demo engine or the UI checks. The required `CI gate` check aggregates all these results
and fails if any required job fails or is unexpectedly skipped. Local hook
commands are unchanged.

CI runs only the smoke specs. To run the whole Playwright suite on GitHub, start
the **Full Playwright suite** workflow (`playwright-full.yml`) from the Actions
tab or with `gh workflow run playwright-full.yml --ref <branch>`. It builds the
backend and WASM bridge once, then runs six shards in parallel; its `runner`
input accepts a larger runner label where one is available.

Install test browsers once per shared browser cache:

```sh
pnpm run playwright:install
```

On Linux use the `--with-deps` form in the Linux setup section. Run browser tests only through the repository wrapper, which reads `.env` and manages isolated backend data and services:

```sh
pnpm run test:webui-playwright webui/e2e/command-palette.spec.ts
pnpm run test:webui-playwright --headed webui/e2e/clip-go-button.spec.ts
```

Use `--grep` to select a scenario and `--workers=1` to reduce concurrent load. Inspect screenshots and traces under `test-results/playwright/`; verify the visible result, not just command acknowledgements. Stop timeline playback at the end of a test that starts it. The wrapper disables timeline audio during its test runs.

Tests tagged `@gpu` (`GPU_TAG` from `webui/e2e/gpu-gate.ts`) assert on pixels the app's 3D visualizer rasterized. They run on a GPU or on Mesa's llvmpipe/lavapipe, which GPU-less cloud containers use for WebGL and WebGPU. They are skipped, with the WebGL renderer and WebGPU adapter in the report, when the visualizer would render through SwiftShader (Chromium's built-in fallback, as on a stock ubuntu CI runner) or Windows WARP, when it has neither a WebGPU adapter nor WebGL2, or when the probe fails. A missing WebGPU adapter alone does not skip them, since the visualizer then renders through WebGL2. Set `NIGHTFALL_PLAYWRIGHT_RUN_GPU_SPECS=1` to run them anyway, or pass `--grep-invert @gpu` to leave them out of a run entirely. Tag new app tests that read back visualizer pixels the same way; tests that inspect scene state through the visualizer API stay untagged. A gated test skips before `beforeEach` hooks run, but `afterEach` hooks still run and set up the fixtures they request, so return early from them when `testInfo.status` is `"skipped"`. The optics harness specs below gate on their backend themselves.

#### Chromium graphics and Vite modes

Playwright launches the browser. Vite serves the app. You can change either
independently. For example, to test WebGL on Linux without a GPU, install
Mesa's EGL and GLES libraries (`libegl1 libegl-mesa0 libgles2` on Debian or
Ubuntu) and run a WebGL test with llvmpipe.

```sh
NIGHTFALL_PLAYWRIGHT_CHROMIUM_ARGS="--use-angle=gl-egl --ignore-gpu-blocklist" \
  pnpm run test:webui-playwright --target embedded-demo --vite-mode dev \
  webui/e2e/visualizer-antialias.spec.ts --grep 'distant emitter antialiasing on WebGL'
```

In [playwright.config.ts](playwright.config.ts), `extraChromiumArgs` takes
the first available value in this order.

1. `NIGHTFALL_PLAYWRIGHT_CHROMIUM_ARGS` replaces the installed switches for
   the run. Set it to an empty string to disable all extra switches.
2. Otherwise, Playwright reads `.nightfall-chromium-args` beside its Chromium
   executable. If the file is absent, it uses no extra switches.

Playwright splits the value on whitespace and always keeps `--mute-audio`.
Firefox ignores these switches. Unset the variable to restore the installed
defaults. The cloud hooks run `pnpm run playwright:install:mesa` to configure
WebGL and WebGPU for the current Chromium build. After a Playwright upgrade,
rerun the hook with the same browser cache that tests use.

To select the frontend, pass `--vite-mode` or set `NIGHTFALL_PLAYWRIGHT_VITE_MODE`.
The command-line option takes precedence.

| Mode | What the wrapper serves |
| --- | --- |
| `dev` | Vite dev server with hot reload. Default for `--target embedded-demo`. |
| `e2e` | A fresh test build served by Vite preview. Default for `--target native`. |
| `preview` | An existing distribution. Run `pnpm run demo:build` first for the packaged demo. |

#### Visualizer optics and performance tests

The optics GPU specs render production visualizer components into `/e2e/fixtures/optics.html` without a backend, so run them with `--target embedded-demo`:

```sh
pnpm run test:webui-playwright --target embedded-demo webui/e2e/emitter-volume.spec.ts webui/e2e/optical-surface.spec.ts webui/e2e/optical-shadow.spec.ts webui/e2e/surface-light-budget.spec.ts webui/e2e/gobo-texture-growth.spec.ts webui/e2e/led-bar-optics.spec.ts webui/e2e/emitter-glow.spec.ts webui/e2e/visualizer-strobe-instancing.spec.ts webui/e2e/visualizer-antialias.spec.ts webui/e2e/visualizer-selection-proxy.spec.ts webui/e2e/visualizer-gpu-timing.spec.ts
```

They share `webui/e2e/optics-harness.ts` (Node side) and `webui/e2e/fixtures/optics-harness.ts` (browser side, imported inside `page.evaluate`). Specs that name a backend in their title run once on WebGPU and once on forced WebGL; the WebGPU variant verifies the backend the renderer actually initialized, fails if it fell back to WebGL although an adapter exists, and is skipped when the browser exposes no WebGPU adapter. The remaining specs use the default backend and record it as a `backend` annotation. `visualizer-gpu-timing.spec.ts` is skipped on devices without the `timestamp-query` feature. Captured images and metrics are attached only when a test fails.

Performance specs are opt-in because their timings depend on the machine. `optical-playback-perf.spec.ts` and `visualizer-playback-perf.spec.ts` fail on the percentile and ratio budgets in `webui/e2e/perf-budgets.ts` (p99 frame interval, share of skipped, late or dropped frames) rather than on single outliers. They measure the display's refresh interval first and count a frame as skipped when its interval exceeds 1.5 refreshes. The production visualizer caps its own rendering at 60 FPS, so `visualizer-playback-perf.spec.ts` budgets the renderer's frames at the slower of 60 Hz and the display. Its frame-pacing counters keep their fixed 25 ms and 60 Hz thresholds. Every performance spec attaches its measurements.

- `pnpm run visualizer:perf` runs the synthetic workload of 300 moving optical sources (`optical-playback-perf.spec.ts`) through the High preset's fog, surface, shadow and bloom passes on the embedded-demo target, and checks both its own frame pacing and a Chromium presentation trace over twelve seconds at the display's measured refresh rate. It requires WebGPU on a GPU: it is skipped when the browser exposes no adapter or only a CPU driver such as lavapipe, and fails if the renderer falls back to WebGL.
- `gdtf-bench-argo-perf.spec.ts` measures the Ayrton Argo 6 FX close-up (337 beams) at High quality in both renderer modes on the native target and records its frame rate; it only fails if rendering stops. It needs the curated GDTF bench (see [GDTF regression testing](docs/internal/src/contributing/gdtf-regression-testing.md)); never copy or commit the archives into this repository:

  ```sh
  NIGHTFALL_GDTF_BENCH_DIR=/path/to/bench NIGHTFALL_VISUALIZER_PERF=1 pnpm run test:webui-playwright webui/e2e/gdtf-bench-argo-perf.spec.ts
  ```

- `visualizer-playback-perf.spec.ts` benchmarks timeline 4, beat 47 of the operator's `default` showfile on the native target. It needs that show in the seed data directory, and opens the app with the `visualizer:framePacing=true` URL flag, which publishes frame-pacing diagnostics without attaching the three.js Inspector, so the production GPU timer stays active:

  ```sh
  NIGHTFALL_VISUALIZER_PLAYBACK_PERF=1 pnpm run test:webui-playwright webui/e2e/visualizer-playback-perf.spec.ts
  ```

- The wall-clock latency and jitter specs (`command-ack-latency`, `sequence-store-latency`, `timeline-playhead-jitter`, `perf-repro-observe` and `visualizer-beam-overlap-perf`) fail on fixed millisecond or FPS thresholds that depend on host load. They are skipped unless `NIGHTFALL_TIMING_PERF=1` is set:

  ```sh
  NIGHTFALL_TIMING_PERF=1 pnpm run test:webui-playwright webui/e2e/command-ack-latency.spec.ts
  ```

| Variable | Effect |
| --- | --- |
| `NIGHTFALL_OPTICS_ARTIFACTS=1` | Attach optics images and metrics for passing tests too. |
| `NIGHTFALL_VISUALIZER_ANTIALIAS_SWEEP=1` | Run the full backend × DPR × quality matrix of the antialias motion test instead of DPR 2 with the Medium and High presets. |
| `NIGHTFALL_GDTF_BENCH_DIR` | Directory holding the GDTF bench archives. `gdtf-bench-visual`, `gdtf-bench-evaluation` and `gdtf-bench-argo-perf` are skipped without it. |
| `NIGHTFALL_GDTF_BENCH_SCREENSHOTS=1` | Compare the unlit `gdtf-bench-visual` captures with the reviewed per-platform baselines. |
| `NIGHTFALL_TIMING_PERF=1` | Enable the wall-clock latency and jitter specs (`command-ack-latency`, `sequence-store-latency`, `timeline-playhead-jitter`, `perf-repro-observe`, `visualizer-beam-overlap-perf`). |
| `NIGHTFALL_OPTICAL_PLAYBACK_PERF=1` | Enable `optical-playback-perf.spec.ts` (set by `pnpm run visualizer:perf`). |
| `NIGHTFALL_VISUALIZER_PERF=1` | Enable `gdtf-bench-argo-perf.spec.ts`, together with `NIGHTFALL_GDTF_BENCH_DIR`. |
| `NIGHTFALL_VISUALIZER_PLAYBACK_PERF=1` | Enable `visualizer-playback-perf.spec.ts`. |
| `NIGHTFALL_VISUALIZER_RENDER_MODE=worker` | Render the playback benchmark in the OffscreenCanvas worker instead of the main thread. |
| `NIGHTFALL_VISUALIZER_DISABLE_GPU_TIMING=1` | Disable GPU timestamp queries during the playback benchmark's measured interval. |
| `NIGHTFALL_VISUALIZER_WASH_STRESS=1` | Drive every rotating wash fixture to full intensity before the playback benchmark measures. |
| `NIGHTFALL_VISUALIZER_WASH_ZOOM` | Zoom value used with the wash stress (default `0`, the widest beam). |
| `NIGHTFALL_VISUALIZER_WARMUP_PROFILE=1` | Record a CPU profile of the playback benchmark's warm-up. |
| `NIGHTFALL_VISUALIZER_MESSAGE_PROFILE=1` | Measure worker message deserialization time by message type. |
| `NIGHTFALL_VISUALIZER_CPU_PROFILE=1` | Record a CPU profile of the measured playback. |
| `NIGHTFALL_VISUALIZER_CPU_PROFILE_TARGET=main` | In worker mode, profile the main thread instead of the worker. |
| `NIGHTFALL_VISUALIZER_PRESENTATION_TRACE=1` | Record a Chromium presentation trace of the playback benchmark and check its dropped-frame budgets. |
| `NIGHTFALL_VISUALIZER_DETAILED_TRACE=1` | Add DevTools timeline, V8 execution and GC categories to the presentation traces of both playback specs. |

### Building the documentation

The user-facing manual is an mdBook in `docs/`. Its navigation lives in `docs/src/SUMMARY.md`; add a navigation entry for every new user-facing page. The [panel guide](docs/src/user-guide/panels/index.md) covers first-release panels, with Flows excluded.

```sh
pnpm run setup:tools mdbook
mdbook build docs
mdbook serve docs --open
```

With the worktree dashboard running, `wt service start -s docs-user` (or the first line of the dashboard's Docs column) serves the current worktree's manual on its own port instead.

CI builds every book under `docs/` on PRs that change it, with the mdBook version pinned in `config/cargo-tools.json`, and fails on any error or warning mdBook logs.

Internal design decisions, BRDs, and developer reference live in the Developer Guide, a separate mdBook in `docs/internal/`, with navigation in `docs/internal/src/SUMMARY.md`. Keep internal content in that source tree so it is excluded from the user manual, including its search index and downloadable output. Follow the guide's [writing style](docs/internal/src/contributing/writing-style.md) page when adding to either book, and the [UI design principles](docs/internal/src/contributing/ui-design-principles.md) page when changing the web UI. Developer Guide pages can include Mermaid diagrams in `mermaid` code blocks; the page loads a pinned Mermaid build from jsDelivr to render them.

```sh
mdbook build docs/internal
mdbook serve docs/internal --port 3001 --open
```

With the worktree dashboard running, `wt service start -s docs-dev` (or the second line of the dashboard's Docs column) serves the current worktree's Developer Guide on its own port instead.

`playwright/tests/docs-*.spec.ts` check both built books, including that every Developer Guide diagram renders. Build both books first, then run `pnpm exec playwright test --config playwright/docs.config.ts`.

Add `{{#include ../includes/human-review-disclaimer.md}}` immediately below the title of new user-guide pages (use `../../includes/` for panel pages). Keep this shared disclaimer on each page until a human has reviewed its accuracy and completeness, then remove the include from that page.

Check rendered pages and local links after edits. The generated `docs/book/` and `docs/internal/book/` directories are ignored and should not be committed. Build each book into a clean output directory when validating or publishing so stale pages from previous builds are not retained. Keep the getting-started tutorial aligned with actual labels and commands, and validate changed workflows with the Playwright wrapper.

### Validating showfile restore idempotency

Saves and working drafts store their snapshot as `showfile.json.gz` (gzip-compressed JSON).
Each save is a folder under `<show>.nightfall-show/revisions/`, and its `manifest.json` is plain JSON.
To inspect a snapshot, run
`gzip -dc /path/to/showfile.json.gz | jq .`. Show folders containing plain
`showfile.json` can also be loaded or imported; ZIP exports include plain JSON
and let the ZIP container compress it. Saving a loaded show writes gzip storage.

Use this flow to validate that `save -> restart -> load -> save` restores identical persisted state:

If your default app data directory is not writable in your environment, set
`NIGHTFALL_DATA_DIR` to a writable path for all commands below (for example
`NIGHTFALL_DATA_DIR=/tmp/nightfall-dev`).

1. Seed and save

```sh
NIGHTFALL_SAMPLE_DATA=1 cargo run -p app-runtime
```

Then run `save`, followed by `quit`.

2. Restart without sample data and load

```sh
NIGHTFALL_SAMPLE_DATA=0 cargo run -p app-runtime
```

Then run `load`, wait for restart, then run `save`, followed by `quit`.

3. Verify roundtrip parity

```sh
./scripts/verify_showfile_roundtrip.sh
```

The script compares the two newest saves of the `default` show.
Expected result: script prints `ok: normalized showfile JSON matches backup snapshot`.
If it reports differences, inspect the JSON diff output and treat as a regression in save/load behavior.

### Debugging command parser

Command parsing uses `logos` for tokenization and the strict parser in `nightfall-cmd-parse` for command parsing.
Useful workflows when changing the parser:

```sh
# parser + AST + command conversion tests
cargo test -p nightfall-cmd-parse

# autocomplete behavior/spec tests
cargo test -p nightfall-cmd-parse --test it autocomplete::

# command validation diagnostics tests
cargo test -p nightfall-cmd-parse --test it validation::
```

### Performance profiling

For long samples (>15s) the profiler might crash while loading data.
Consider reducing the sample rate with `-r sample_hz` if running a long profiling session.

```sh
cargo build --profile profiling
samply record cargo run --profile profiling --bin nightfall-headless "$@"
```

### Microbenchmarks

Hot paths have Criterion suites. Run them before and after changes to these
components to catch performance regressions:

| Component | Command | Size overrides |
| --- | --- | --- |
| Compositor | `cargo bench -p nightfall-fixtures --bench compositor` | `NIGHTFALL_COMPOSITOR_BENCH_LAYERS`, `NIGHTFALL_COMPOSITOR_BENCH_TRANSITIONS` (`none`, `all`) |
| Clip lookup | `cargo bench -p nightfall-clips --bench clip_lookup` | `NIGHTFALL_CLIP_BENCH_DEFINED_COUNTS`, `NIGHTFALL_CLIP_BENCH_LOOKUP_COUNTS`, `NIGHTFALL_CLIP_BENCH_ACTIVE_COUNTS` |
| Timeline planning and plan evaluation | `cargo bench -p nightfall-timeline --bench planner` | `NIGHTFALL_TIMELINE_BENCH_ACTION_COUNTS` |
| Sequence lookahead projection and duration summary | `cargo bench -p nightfall-lookahead-projection --bench projection` | `NIGHTFALL_LOOKAHEAD_BENCH_CUE_COUNTS`, `NIGHTFALL_LOOKAHEAD_BENCH_FIXTURE_COUNTS` |
| Runtime timeline lookahead (full backend frames) | `cargo bench -p app-runtime --bench timeline_lookahead` | `NIGHTFALL_TIMELINE_LOOKAHEAD_BENCH_FIXTURE_COUNTS`, `NIGHTFALL_TIMELINE_LOOKAHEAD_BENCH_START_COUNTS` |
| Selection resolution (linear and spatial) | `cargo bench -p nightfall-selection --bench resolve` | `NIGHTFALL_SELECTION_BENCH_FIXTURE_COUNTS` |
| Step FX sampling and full evaluation | `cargo bench -p nightfall-fx --bench step_fx` | `NIGHTFALL_STEP_FX_BENCH_SELECTION_COUNTS`, `NIGHTFALL_STEP_FX_BENCH_LANE_COUNTS`, `NIGHTFALL_STEP_FX_BENCH_FIXTURE_COUNTS`, `NIGHTFALL_STEP_FX_BENCH_FX_COUNTS` |
| DMX universe packing, parameter-state broadcast and fixture parameter lookup | `cargo bench -p nightfall-fixtures --bench frame_output` | `NIGHTFALL_FRAME_OUTPUT_BENCH_FIXTURE_COUNTS` |
| Layer-stack snapshot | `cargo bench -p nightfall-fixtures --bench layer_stack` | `NIGHTFALL_LAYER_STACK_BENCH_FIXTURE_COUNTS`, `NIGHTFALL_LAYER_STACK_BENCH_LAYER_COUNTS` |
| Virtual relations (virtual dimmers) | `cargo bench -p nightfall-fixtures --bench virtual_relations` | `NIGHTFALL_VIRTUAL_RELATIONS_BENCH_FIXTURE_COUNTS` |
| Standalone cue and sequence painting | `cargo bench -p nightfall-cues --bench painting` | `NIGHTFALL_PAINT_BENCH_FIXTURE_COUNTS`, `NIGHTFALL_PAINT_BENCH_PLAYBACK_COUNTS` |

The runtime timeline lookahead suite times whole frames of the live backend
schedule, so compare its `enabled` cases with the matching `disabled` cases to
isolate lookahead's share. `steady` frames reuse cached lookahead state, while
`cues_changed` frames mark cue definitions changed first to force a full
rebuild, as when editing a cue while a timeline is armed.

The parameter-state broadcast and layer-stack snapshot suites also print the
encoded bytes each message sends to clients, so watch that number alongside the
timings. `step_fx_sample` times lane sampling alone, while `step_fx_evaluate`
runs the whole per-frame evaluator, including selection resolution and
parameter lookup.

The compositor's `compositor_show_scale` cases change every assertion before
each frame at sample-show scale, so they measure a full recompute; the steady
cases in `compositor_update` measure frames whose layers did not change.

Size overrides take comma-separated counts and replace the default matrix.
Criterion's `--quick` flag and a benchmark-ID filter keep an iteration loop
short; drop both for a full run before merging:

```sh
NIGHTFALL_CLIP_BENCH_DEFINED_COUNTS=1000,5000 \
cargo bench -p nightfall-clips --bench clip_lookup -- --quick clip_lookup_strategy
```

Criterion compares each run with the previous one on the same machine. To
compare a branch against `develop`, save a named baseline first:

```sh
git switch develop
cargo bench -p nightfall-timeline --bench planner -- --save-baseline develop
git switch -
cargo bench -p nightfall-timeline --bench planner -- --baseline develop
```

Reports are written to `target/criterion/report/index.html`. Treat changes
within a few percent as noise, and close other heavy processes while
measuring.
