# Agent instructions

## General guidance

- Author git commits with signoff.
- Git hooks run on commit and push which compiles the rust project and runs tests, which can take a few minutes. Push is not hanging. Do not try to circumvent this.
- Do not aim for backwards compatibility.
- We prefer architectures promoting long-term maintainability, responsiveness, and readable code.
- Prefer using existing libraries & patterns in the codebase over building custom solutions from scratch. Check what dependencies/utilities are already available before proposing a new implementation.
- Don't fork a dependency or patch an npm package without a maintainer's agreement. Both must be redone or rechecked on upgrades. Work around the problem in app code, fix it upstream, or offer to help publish an upstream fix, and explain what is lost without the fork or patch.
- Place code by what it does, not by which crate or module uses it. Name the job first, then find or create the crate for that job. Prefer small single-purpose crates to a mixed one.
- When you log a failure, also say how the app reacts, such as "OSC input disabled".
- Use Bevy `SystemParam`s to resolve mutually exclusive SystemParam conflicts or encapsulate complex sets of system dependencies.
- Questions are just that, questions. Answer the question, do jump straight to implementation.
- Questions aren't leanings. Read "why not X", "can we X" or "should X" as a question: answer with what X costs, then say whether the current choice still wins and why. Change a recommendation only for a new fact or argument, and name it. Don't offer alternatives you wouldn't recommend.

## Read before you change

These pages hold the rules for each area. Read the ones that match your change before you start:

- Web UI code, or any logic the UI and the engine both need: `docs/internal/src/architecture/web-ui.md`
- Rust code: `docs/internal/src/contributing/rust-conventions.md`
- New crates or crate dependencies: `docs/internal/src/architecture/crate-map.md`
- Tests: `docs/internal/src/contributing/testing.md`
- Architecture: the decision records in `docs/adr/`

## Command execution

- Use the patch tool for source and test edits. Do not use Python, Node, or shell redirection merely to write files.
- Omit `2>&1` unless combining streams is necessary for the command's behavior.
- Prefer direct commands and the execution tool's working-directory parameter over unnecessary shell wrappers or `cd` chains.
- Run Playwright only through the repository wrapper described below.

## Cloud agent setup

The cloud environment's setup script prepares the checkout before you start. `CONTRIBUTING.md` subsection *Nightfall setup* describes it.

- Before you build or commit, check for `node_modules`, `.env` and `webui/types/index.ts`. Setup creates them in that order and installs the Git hooks before `.env`. If any are missing, run `.claude/hooks/cloud-session-start.sh` in Claude Code or `.codex/hooks/cloud-setup.sh` in Codex and tell the user that setup was incomplete.
- Run the same script again after restoring a cached checkout or changing dependency or toolchain versions. Existing hooks can point to a removed prek binary.
- Setup saves its output to `nightfall-cloud-setup.log`, in `~/.cache` in Claude Code and `/workspace/.cache` in Codex. Read it if a tool or file is missing. For Codex provisioning failures, check `/workspace/.cache/nightfall-cloud-install.log`.
- Setup leaves out the WASM packages. Run `pnpm run wasm --dev` before you typecheck or commit TypeScript changes. The Playwright wrapper builds them itself.
- Cloud setup builds our own crates unoptimized, including the dev WASM packages. Set `CARGO_PROFILE_DEV_OPT_LEVEL=1` when you measure engine or browser demo performance.

### Beads

- Never push Beads data to this repository's remote or name the private remote in committed files.
- Run `scripts/sync-beads.sh` before you read issues. It clones the database in a new cloud container and syncs an existing one, which can be days old. Run `bd dolt push` after you change issues. Don't rely on hooks for either: project threads and sessions with several repositories don't run them.

## Local setup

- The backend is accessible on NIGHTFALL_PORT and frontend at http://localhost:{NIGHTFALL_PORT+1}, `.env` defines NIGHTFALL_PORT.
- Do not switch CARGO_TARGET_DIR. If the shared build directory is locked, it's because CPUs are tied up building anyways.
- When using the `oraios-serena - Activate Project` tool, ensure you use the current worktree path if applicable.
- Use the MCP tools `dashboard_worktree_status` to verify server statuses and `dashboard_worktree_manage` to manage app processes.
- Only attempt to start the services yourself if (a) a process is not already bound its port and (b) these MCP tools are not available.
  - Before starting/stopping managed services, record current status for the worktree.
  - Only stop services that you personally started during the current turn.
  - If a service was already running at the start of the turn, leave it running at completion unless the user explicitly asks you to stop it.
  - When reporting completion, mention any services left running.
  - Start any backend you launch yourself (e.g. `cargo run`, a built `nightfall-headless`) with `NIGHTFALL_TIMELINE_AUDIO_ENABLED=0` so timeline playback never plays through the user's speakers. The Playwright wrapper already does this for its backends.

### Protected-branches task workflow

When the user provides implementation tasks while the current worktree is on `main` or `develop`, default to this workflow:

1. Create one isolated worktree per task with `wt switch --create <task-slug>`.
2. Track each task in `bd`; mark active work `in_progress`.
3. Keep each worktree, branch, and commit focused on one small task or tightly related set of changes.
4. Work the task to completion in its worktree.
5. Validate with the relevant quality gates, including Playwright for UI-facing changes and Cargo tests for Rust changes.
6. Commit the validated changes
   - When committing changes, do not add untracked files unless you created them.
7. Perform a formal review pass before handing work back.
   - Run a dedicated code review focused on finding bugs; do not substitute an implicit sanity check.
   - Surface review findings explicitly in the handoff, ordered by severity with file/line references when applicable.
   - If there are no findings, say that clearly and note any remaining test gaps or residual risk.
8. Hand the work over where the user can see it, unless they gave other instructions on pushing:
   - On the user's machine, stop before pushing the branch or opening a PR so the user can review, manually test, and guide the next direction.
   - In a cloud session, push the branch and open a draft PR, because the user can't see work that stays in the container.

When the user explicitly asks to work on multiple items in parallel:

1. Split the request into independent items, with one `bd` issue and one `wt` worktree per item.
2. Use parallel agents/workers only when the items have clearly disjoint ownership and can be validated independently.
3. Keep status, tests, review findings, and handoff notes separate per worktree.
4. Do not merge items together unless the user explicitly directs it.

## Lifecycle commands

The backend is accessible on NIGHTFALL_PORT and frontend at http://localhost:{NIGHTFALL_PORT+1}, `.env` defines NIGHTFALL_PORT.

- `pnpm run lint` - run biome lints
- `pnpm run typecheck` - run tsc to validate typescript
- `pnpm run typeshare` - export typeshare types from Rust to TS
- `pnpm run wasm:bridge --dev` - rebuild the WASM bridge the web UI needs (in particular after adjusting command parsing)
- `pnpm run wasm:demo --dev` - rebuild the embedded browser demo engine; the Playwright wrapper rebuilds both packages before each run
- `pnpm run wasm --dev` - rebuild both WASM packages
- See the package scripts table in `CONTRIBUTING.md` for the other scripts

## Comments

- When adding debug prints, always prefix them with a `// Debug` comment so we can find and remove them later.
- Do not leave comments like `// foo now handles bar` or `// foo now lives in bar`.
- Start each new source and test file with a short summary of what it does or what behavior it verifies. Put it after the license header and before imports or declarations.
  - Use a standalone `/** ... */` block in JavaScript and TypeScript and a `//!` module comment in Rust. Leave a blank line after the summary to separate it from the first declaration's docstring.
- Include docstrings for ALL functions (public or not), solidjs effects and memos (inline jsdoc syntax), and tests.
  - Docstrings should describe the method's purpose and behavior, not a low-effort sentence version of the method name.

## Writing and UI design

- Follow `docs/internal/src/contributing/writing-style.md` for all prose: docs, interface text, commit messages, and PR descriptions.
- Follow `docs/internal/src/contributing/ui-design-principles.md` when you add or change web UI screens and components.

## Web UI logging

- Log messages at the appropriate level using the LogLayer logger abstraction (`lib/logger.ts`), not `console.log`. Loggers should be created via `const log = getLogger(import.meta.url);`.
- When debugging, you can enable console messages for specific modules via `nightfallLog.setModuleLevel('foo', 'debug')`, or several at once via `nightfallLog.configure('warn,foo=debug,bar=trace')`.

## Application data

Application data (fixtures, fx modules, showfiles, etc) can be found at:

- Linux: ~/.local/share/nightfall/fixtures/
- MacOS: ~/Library/Application Support/live.nightfall.lightdesk/fixtures/
- Windows: %APPDATA%\live.nightfall.lightdesk\fixtures\

## Interacting with the Browser/UI

- Validate changes in the UI flows with Playwright. If you need interaction instructions, ask.
- Run browser automation through the repo wrapper instead: `pnpm run test:webui-playwright <spec-or-dir> [--grep <pattern>]`.
  - Use `--target embedded-demo` for browser-demo tests that do not need a native backend; the default is `--target native`.
  - On macOS, run browser-launching Playwright commands using approved escalated execution outside the agent sandbox, including both headed and headless runs. Request escalation before the first launch.
  - If escalation is unavailable, provide the wrapper command for the user to run in Terminal. Do not retry browser launches inside the sandbox after an application-registration failure (`_RegisterApplication`, `TransformProcessType`, or `SIGABRT`).
  - The wrapper rejects browser launches on macOS when `CODEX_SANDBOX=seatbelt`. Do not unset or override this indicator to bypass the guard; it does not remove the operating system's restrictions. Help, installation, and test listing remain available inside the sandbox; put `--help` or `--list` immediately after the command (for example, `pnpm run test:webui-playwright --list`).
  - Playwright browser path is already configured in `.env`, don't try to override it.
  - Do not use ad hoc Playwright invocations such as `node -e 'const { chromium } = require("playwright"); ...'`.
  - Remember to stop timeline playback once at the end of your test if you start it for a test so it doesn't keep running in the background.
- For one-off interactive checks, add or update a spec under `playwright/tests/` and run it with `pnpm run test:webui-playwright --headed <spec>`.
- Reuse Playwright artifacts under `test-results/playwright/` for screenshots, traces, and debugging instead of hand-rolled scripts.
- The frontend takes 2-3s on page load to connect to the backend.
- Clicking the Search icon in the top toolbar (or Ctrl/Cmd+Shift+P) opens the Command Palette, which is the primary way of opening panels.
- The 'Properties' panel will display content relevant to the active panel.
- *Visually* validate your work. Console logs are not enough, since render bugs show code paths executing but the visualizer not updating as we'd expect.
- If you need to validate raw data received by the websocket, all nanostores are available under `window.appStores`.

# Validating your changes

- Validate workflows in Playwright (see above)
- Commit your work after validating it works using conventional commit format, e.g. `feat(component)`, `refactor(component)`
  - Format component names using `engine:crate-name` or `webui:panel-name` for changes to engine or web UI respectively, e.g. `feat(engine:fixture-library)` or `refactor(webui:visualizer)`.
  - Commit messages should have a one-line summary alongside a description of changes.
  - Leave links to AI chats or sessions out of commit messages and PRs.
- Name branches after the change, e.g. `fix-dialog-enter-key`, not with a random or generated name.
- Rebase your branch onto `develop` instead of merging `develop` into it, and only when it conflicts or needs a newer change. Squash fixups so every commit compiles.
- When opening pull requests, use the same conventional commit naming style for the PR title.
  - Open PRs as drafts. A low-risk PR can merge automatically soon after it's marked ready, so leave it a draft until the user has read it.
  - Write the description in plain language: what was wrong and what happens now. Keep file paths, internal names and regexes to one short line at most.
  - Make the description stand alone. Don't mention chats, audits or plans that a reader of the PR can't see.
  - Don't list every file or value. Give one example and link to the full list.
  - Before closing a PR without merging it, comment with the reason and link to any replacement.
  - Do not prefix PR titles with `[codex]` or other agent markers.
  - Every PR description must include a `## Release notes` section with a `Notes:` declaration for the release changelog. Read and follow `docs/contributing/writing-release-notes.md` every time you write or edit one: only new behavior a user notices, stated as the capability rather than the steps, one short sentence per entry (160 characters max, 3 entries max) tagged `type(area):` from the guide's tables, no cosmetic polish, how-to steps or implementation detail.
  - For changes with no user-visible impact, explicitly use `Notes: none (specific reason)`; do not omit the declaration.
  - Keep the release notes current when updating a PR's scope, and verify the declaration before creating or handing off the PR.
- If commit fails, resolve and retry until it succeeds
- Run a code review at the end of every work session, including follow-up work on an existing branch or PR, before handing back.
  - Make it a dedicated review focused on finding bugs; do not substitute an implicit sanity check.
  - Address findings or surface them in the handoff, ordered by severity with file/line references. If there are none, say so.
- Attach screenshots or videos of completed UI-visible work to the handoff or PR.
  - Capture them with the Playwright wrapper (see above) against the real app, showing the actual end result rather than mockups or intermediate states.
  - Walk each flow step by step so every state, anchor, and target the user would see is actually rendered in the capture, not skipped or jumped to.
  - For changes with no visible UI, say so instead.
- Use 'bd' for tracking work you skipped for implementation later

<!-- BEGIN BEADS CODEX SETUP: generated by bd setup codex -->
## Beads Issue Tracker

Use Beads (`bd`) for durable task tracking in repositories that include it. Use the `beads` skill at `.agents/skills/beads/SKILL.md` (project install) or `~/.agents/skills/beads/SKILL.md` (global install) for Beads workflow guidance, then use the `bd` CLI for issue operations.

### Quick Reference

```bash
bd ready                # Find available work
bd show <id>            # View issue details
bd update <id> --claim  # Claim work
bd close <id>           # Complete work
bd prime                # Refresh Beads context
```

### Rules

- Use `bd` for all task tracking; do not create markdown TODO lists.
- Run `bd prime` when Beads context is missing or stale.
- Keep persistent project memory in Beads via `bd remember`; do not create ad hoc memory files.
<!-- END BEADS CODEX SETUP -->
