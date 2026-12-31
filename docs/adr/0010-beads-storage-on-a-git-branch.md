# 10. Dolt stores the shared Beads database on a Git branch

- Status: Accepted
- Date: 2026-12-31

## Context

Beads is optional. You can keep your own issues entirely local.

- In embedded mode, `bd` runs Dolt in process. No server is required.
- Dolt tracks issue changes on its own `main` branch.
- When you sync through Git, Dolt stores the database under `refs/dolt/data` by default.
  The [Claude Code cloud proxy](https://code.claude.com/docs/en/cloud-environments#github-proxy)
  only accepts pushes to Git branches.

## Decision

Nightfall's Claude Code setup makes two choices for issue sync.

- Store issues in a separate private GitHub repository.
- Use a Git branch, `refs/heads/beads-data`, so Claude Code can push changes.

```text
Nightfall checkout
├── .git/                         Application repository
└── .beads/                       Ignored by Git
    ├── config.yaml               sync.remote holds the private URL
    ├── metadata.json             Embedded database settings
    └── embeddeddolt/beads/
        └── Dolt branch main
              ↕ bd dolt pull / bd dolt push
Private GitHub repository
└── refs/heads/beads-data         Git branch holding the Dolt database
```

## Consequences

If you sync your own issues through Claude Code, consider using a branch
like `refs/heads/beads-data` in your private repository. The
[cloud hook](../../.claude/hooks/cloud-session-start.sh) expects that name.

- `bd bootstrap` in Beads 1.4.2 only checks the default ref and can create
  an empty database. The hook uses `dolt clone --ref` once. Embedded Beads
  reuses the saved ref on subsequent pulls and pushes.
- The [end-of-turn hook](../../.claude/hooks/beads-push.sh) also uses the
  Dolt CLI to check for unpushed commits locally.
- [Reconnect existing clones](../../CONTRIBUTING.md#beads-optional) before
  syncing after a branch rename. Changing the URL alone leaves the saved ref intact.
