# Worktree dashboard in Rust (prototype)

This crate is a Rust version of the worktree dashboard. It serves the same HTTP API as `worktree-dashboard.mjs`, so the dashboard page and the `wt service` alias work with it unchanged, and it serves the MCP server itself at `/mcp`. For how the dashboard tracks services and what each route does, see [worktree tooling](../../docs/internal/src/architecture/worktree-tooling.md).

## What differs from the Node dashboard

- Listener lookup asks the OS through the [`listeners`](https://crates.io/crates/listeners) crate, so it runs no `lsof`, `ss` or `netstat` and parses no tool output.
- Each managed service leads its own process group on macOS and Linux. Stopping a service stops everything it spawned, such as the backend that `cargo run` starts.
- The MCP server runs inside the dashboard over Streamable HTTP, so its tools read the dashboard's state directly. A separate stdio process no longer polls the API.
- The crate is its own Cargo workspace with its own lockfile and target directory, so it never waits on the app's build or rebuilds when the app's dependencies change.

## Try it

1. Stop the Node dashboard if it runs, since both listen on port 4780 by default.
1. From the repository root, run `pnpm run dashboard:rust`. The first build takes about 30 seconds.
1. Point your MCP client at `http://127.0.0.1:4780/mcp`. For Claude Code, run:

   ```shell
   claude mcp add --transport http nightfall-worktree-dashboard http://127.0.0.1:4780/mcp
   ```

1. Open the dashboard page with `pnpm run dashboard:ui` as usual.

`NIGHTFALL_WORKTREE_DASHBOARD_HOST`, `NIGHTFALL_WORKTREE_DASHBOARD_PORT` and `NIGHTFALL_WORKTREE_DASHBOARD_ALLOWED_ORIGINS` work as they do for the Node dashboard.
