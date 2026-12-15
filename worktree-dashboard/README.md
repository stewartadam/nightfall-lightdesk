# Worktree dashboard

The worktree dashboard runs every worktree's development services, serves the HTTP API that the dashboard page and the `wt service` alias use, and serves an MCP server for agents at `/mcp`. Only contributors run it, and it doesn't ship with Nightfall.

- [Working in worktrees](../docs/internal/src/contributing/worktrees.md) shows how to use it.
- [Worktree tooling](../docs/internal/src/architecture/worktree-tooling.md) explains how it tracks services and what each route does.

## Layout

- `src/` is the dashboard, a Rust program. It's its own Cargo workspace with its own lockfile and target directory, so it never waits on the app's build or rebuilds when the app's dependencies change.
- `worktree-service.mjs` is the `wt service` alias, and `dashboard-client.mjs` is the client library it uses. They stay in Node.js so the alias runs in any worktree without a build.

## Run and check it

From the repository root:

```shell
pnpm run dashboard                                                   # build and start it
cargo test --manifest-path worktree-dashboard/Cargo.toml             # run its tests
cargo clippy --manifest-path worktree-dashboard/Cargo.toml --all-targets
```

The Git hooks run formatting and Clippy on commit and the tests on push when its files change, and CI runs all three.
