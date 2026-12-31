# 10. Dolt stores the shared Beads database on a Git branch

- Status: Accepted
- Date: 2026-12-31

## Context

Maintainers share Beads issues across local checkouts and cloud sessions.
The issues are private, so we use a separate Git repository as a Dolt remote.
Keep its URL out of version control and never push issue data to Nightfall's
source repository.

By default, Dolt stores its database in a Git repository under the custom
ref `refs/dolt/data`. The [Claude Code cloud GitHub proxy](https://code.claude.com/docs/en/cloud-environments#github-proxy)
only accepts pushes to Git branches. It rejected pushes to the default ref
when we [set up issue sharing](https://github.com/stewartadam/nightfall-lightdesk/pull/519).

## Decision

All clients must use `refs/heads/claude/beads-data` on the private remote.
The `refs/heads/` namespace makes this a Git branch. The `claude/` prefix
is part of the branch name and has no special meaning to the proxy.

That Git branch holds Dolt's database files, including its manifest and
data chunks. Inside the database, Beads reads and writes issues on Dolt's
own `main` branch. A push of Dolt's `main` updates the Git storage branch
without touching any Nightfall source branch.

The [Claude Code cloud hook](../../.claude/hooks/cloud-session-start.sh)
reads the private URL from `BEADS_SYNC_REMOTE` and writes it to `sync.remote`
in the ignored `.beads/config.yaml`. The URL identifies the repository.
Beads 1.4.2 has no option to select the Git ref during `bd bootstrap`, so
the hook runs `dolt clone --ref refs/heads/claude/beads-data` into
`.beads/embeddeddolt/beads`. Dolt saves the ref in the clone's remote
configuration. Beads runs Dolt in process and reuses that configuration
for `bd sync`, `bd dolt pull` and `bd dolt push`.

## Consequences

The private repository still has an older copy at `refs/dolt/data`.
Bootstrapping from the URL alone can silently load that history and send
new issues there. On a remote with only the storage branch, the same
command can succeed with an empty database. Use the [contributor setup
instructions](../../CONTRIBUTING.md#git-hooks) to configure existing clones. Before
retiring the old ref, check both histories for changes unique to either one
and reconcile them.

Embedded Beads needs no database server. We keep the standalone Dolt CLI
for the first clone and for the [Claude Code end-of-turn hook](../../.claude/hooks/beads-push.sh).
The hook checks `remotes/origin/main..main` locally and runs
`bd dolt push --no-adopt` only when there are outgoing commits. Beads
1.4.2 cannot make that local check. Codex sessions need a separately
configured database and the same storage ref.

When upgrading either tool, test a clone, write, push and fresh clone
against a disposable Git remote. We can drop the standalone CLI once
Beads can select the storage ref at bootstrap and check for outgoing
commits locally. Moving back to the default ref would require the proxy
to accept it and all clients to switch together.
