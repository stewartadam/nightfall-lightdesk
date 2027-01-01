# Native CI checks and caching

PR descriptions are independently checked by the **Release notes** job in
`release-notes.yml`, including on description edits. See
[PR release notes](../../docs/contributing/release-notes.md) for the `Notes:` convention,
explicit omission syntax, and required-check activation after rollout.

## Security model

Follow [CI trust boundaries](../../docs/ci-security.md): jobs that execute
repository or dependency code have `permissions: {}` and no release secrets.
The read-only `scope` job acquires source and LFS data without executing project
code. Builds consume its credential-free source artifact. Signing and publishing
use fresh runners, consume artifacts only as data, and restore no build caches.
Read-only metadata jobs fetch PR/release API responses; permissionless jobs use
those snapshots to validate descriptions and generate changelogs.
Keep these boundaries intact when adding checks, tools, caches, or release steps.

Actions are locked in `actions.lock`: after adding a workflow or changing a `uses:`,
run `gh actions-lock` (install it with `gh extension install github/gh-actions-lock`)
and commit the lockfile. Composite actions in `.github/actions/` use the locked tags too:
GitHub rejects a raw commit there that the lockfile does not list. Give each such line a
`# zizmor: ignore[unpinned-uses]` comment, since zizmor does not credit the lockfile for
composite actions yet. Call this
repository's composite actions as `$/.github/actions/...`; reusable workflow calls keep
`./.github/workflows/...` so actionlint checks their inputs. The **Workflow lockfile** job verifies the
lockfile against upstream with a pinned extension release (`GH_ACTIONS_LOCK_VERSION`
in `ci.yml`), which Dependabot does not bump.

## Native checks

The application is split into `app-runtime` (shared native runtime and the
`nightfall-headless` executable) and `app-tauri` (the `nightfall-app` desktop
executable, in `desktop/app-tauri`). `app-tauri` is not a default workspace
member, so Clippy and nextest skip it; the native test job and desktop checks
test it explicitly with its default `full,beat-detection` features.

## Distribution selection

The source-acquisition job captures a NUL-delimited PR diff with rename detection
disabled so deleted paths and both sides of a rename are considered. A separate
permissionless job runs the tested policy in `scripts/ci-scope.mjs`. Repository
scripts never execute in the credentialed acquisition job. When a PR changes
`Cargo.lock`, the acquisition job also saves the base revision's lockfile so
selection can tell external dependency changes from workspace rewiring.

| Changes / event | Desktop check | Desktop installers | Browser distribution |
| --- | --- | --- | --- |
| Runtime implementation, runtime tests, ordinary UI changes | No | No | No |
| Desktop shell or shared startup, shutdown, diagnostics interfaces | Yes | No | No |
| Desktop crate manifest, build script, configuration, capabilities, icons | Yes | No | No |
| Desktop installer tooling | No | No | No |
| Browser runtime or browser packaging tooling | No | No | Yes |
| Shared distribution inputs, root manifests, lockfiles | No | No | Yes |
| `Cargo.lock` changes that only rewire workspace crates, without any crate reaching a different set of external crates | No | No | No |
| Draft PR (any changes) | No | No | No |
| Main push | No | No | Yes |
| Develop push | No (packaging compiles only) | Yes | No |
| Release tag | No (packaging compiles only) | Yes | No |
| Manual dispatch | No (packaging compiles only) | Selectable | Selectable |

Draft PRs validate nothing. Opening one builds only its browser preview (see
below); after that the source-acquisition job skips the draft, so every other job
and the CI gate skip too, like PRs higher in a stack. Pushing to a draft costs no
runner time, and marking it ready for review runs CI in full. Pushes and manual
dispatches run app validation: the two WASM packages, the native job, the WebUI
TypeScript and Node tests, and the Chromium product flows. Ready PRs run it only
when they change an app input, which is any path not listed in `appIndependent` in
`scripts/ci-scope.mjs`. That list covers the manual, contributor and agent docs,
editor and agent configuration, repository metadata, workflows outside PR
validation, script tests, and developer scripts no build or test step runs (such
as `scripts/update-deps.sh`). A PR touching only those runs the source checks and
the gate, and the gate accepts the skipped app jobs. New files count as app inputs
until they are listed; a script test fails if a listed script is referenced from
anything app validation runs. PRs whose app inputs are all worktree dashboard
files (`dashboardSources`) run the WASM packages and WebUI checks, which
typecheck the dashboard page, but skip the native job and the Chromium product
flows; the WASM packages come from cache unless their inputs changed. Ready PRs run the native job's
Rust tests, doctests, desktop shell tests and Clippy only when they touch Rust inputs:
`crates/`, `desktop/`, Cargo manifests and configuration, the toolchain, lint and hook
configuration, the native workflow, and the files outside `crates/` that Rust embeds
with `include_str!` or `include_bytes!` (listed in `rustTests` in `scripts/ci-scope.mjs`;
add new embeds there). Other PRs only build the headless backend the Chromium product
flows run against. Pushes and manual dispatches always run every native step.
The native test job runs
`cargo test -p app-tauri --all-targets` on Linux after nextest, reusing most of the
runtime units it just built. Desktop checks run the same command on macOS and
Windows, without release optimization, frontend generation, or installer creation.
PRs never build desktop installers, so the check is the only desktop
validation a PR gets. A check-only Tauri
configuration clears frontendDist and omits bundled resources, so checks need no
webui/dist output even without a development URL. Packaging validates the actual
frontend and resources using the normal configuration.
The check and release packaging caches are separate.

Desktop checks link test binaries but do not validate the release build or
installers. Installers take long enough on every platform that PRs never build
them: develop pushes package them after merge, so installer, Tauri configuration
and dependency breakage shows up on develop before a release, and release-tag
builds produce the installers that ship. Main pushes skip desktop packaging: the
release tag points at the main merge commit, so packaging both would build the
same installers twice. Use manual dispatch with `desktop`, `browser`, or `all`
when an artifact is needed before merging or tagging. An ordinary lockfile update
selects the browser distribution. Release-note-only changes do not select packaging.

PRs that touch `docs/` (or the CI scope policy and workflow) also run the
**Documentation** job, which builds every mdBook under `docs/` with the mdBook
version pinned in `CONTRIBUTING.md`. It fails on missing chapter files and on any
error or warning mdBook logs, such as a broken `{{#include}}`, because mdBook still
exits successfully for those. Branch pushes and manual dispatches do not run it,
and drafts run it only to publish the books in their preview (see below).

Keep policy tests in sync with added packaging inputs. Validate them with
`node --test scripts/ci-scope.node.test.mjs`, and validate workflow syntax with
`pnpm exec prek run actionlint --all-files`. Hosted runs are still needed to measure
wall-time improvements and confirm Windows/Linux toolchain behavior.

## Browser previews

Once a preview Worker is configured, every ready same-repository PR that changes an
app input or the manual also builds the browser demo and deploys it as a Cloudflare
Workers Preview named `pr-<number>`, independent of the table above. A draft PR
under the same rule builds its preview once, when it is opened, in a run that builds the two WASM packages and the demo, deploys the
preview, and runs nothing else. Later draft pushes refresh the preview only when a
maintainer comments `/republish`, which dispatches `ci.yml` on the PR branch with
the `preview` input set to the PR number for another such preview-only run. These
runs still report `CI gate` on the PR head, so their gate passes only while the PR
is a draft. If the PR was marked ready before that gate ran, it fails instead, so
it can never stand in for the full run's result. A preview-only build skips the browser product
flows, which still run whenever the browser distribution is selected. The
`Browser preview` job starts as soon as that build finishes, publishes it at
`https://pr-<number>-<worker>.<subdomain>.workers.dev/demo/app/`, and keeps one
comment on the PR pointing at the latest preview. It is not part of the CI gate.
When a draft's preview, a `/republish` run, or a rerun fails to build or deploy the
preview, the **Report a failed preview** job comments on the PR with the failed stage
and a link to the run. A ready PR's first run reports a failed build through its
checks instead.
When the PR touches the mdBook inputs, the preview also waits for the
**Documentation** job, including on drafts and `/republish` runs, and publishes the
books beside the demo: the manual from `docs/` at the preview's root (for example
`/user-guide/`), the Developer Guide from `docs/internal/` at `/developer-guide/`, and
any other book at its path under `docs/`. Each preview also serves the design lab at
`/developer-guide/design-lab/`. The PR comment links the lab, the user guide and
the Developer Guide. A book that fails to build holds back the whole preview. A `/republish` run reads the PR's file list
from the GitHub API to decide whether to include the books, since its checkout has
no base to diff against.
Fork and Dependabot PRs never build or deploy a preview, since they cannot read
the deployment secret. The job writes a static-assets-only Wrangler config at
deploy time, so the repository carries no Wrangler project.

One-time setup:

1. In Cloudflare, create a Worker to hold the previews. CI never changes its
   production deployment.
2. On the Worker's **Domains** tab, enable the **Preview** URL
   (`*-<worker>.<subdomain>.workers.dev`). On its **Access** tab, require login
   for **All traffic** and allow only the maintainers. Deploys use the API token,
   so Access never blocks CI.
3. Create an API token with only **Account → Workers Scripts → Edit**.
4. In this repository's Actions settings, add the secret
   `CLOUDFLARE_PREVIEW_TOKEN` and the variables `CLOUDFLARE_ACCOUNT_ID` and
   `CLOUDFLARE_PREVIEW_WORKER` (the Worker's name).

Previews stay off while `CLOUDFLARE_PREVIEW_WORKER` is unset. Cloudflare keeps at
most 100 Previews per Worker on the Free plan and 100 deployments per Preview,
deleting the oldest automatically, so no cleanup job is needed.

## PR commands

`pr-commands.yml` lets maintainers comment a command on a PR. Only commenters with
write or admin access can run one. The workflow reacts 👀 when it starts, then 👍
or 👎 when it finishes.

| Comment | Effect |
| --- | --- |
| `/recheck-cla` | Asks cla-assistant.io to revalidate the PR, then waits up to two minutes for the `license/cla` status. Use it when the check is stuck on "Waiting for status to be reported". Works on fork PRs. |
| `/republish` | On a draft PR, reruns the preview job of an earlier preview-only run for the same commit (from opening the draft or an earlier `/republish`), or else starts a manual CI run that builds and deploys only the preview from the PR branch. On a ready PR, reruns the **Browser preview** job of the PR's latest CI run. If that run's demo artifact expired, it reruns the whole run; if a failed job skipped the preview, it reruns the failed jobs. When CI is still running or never selected a preview, it explains why in a comment instead. If the run it starts fails to build or deploy the preview, CI comments a link to that run. |
| `/review` | Reruns the [Claude mergeability review](#claude-mergeability-review) for the PR's current commit, or runs it on a draft. `/review skip-policy` also waives the size and path check for that commit. Runs from `claude-review.yml`. |

They run from the default branch's copy of their workflow, never the PR's, and
none executes PR code. The steps are gated by
[github/command](https://github.com/github/command), pinned to a commit.

## Claude mergeability review

`claude-review.yml` lets small, low-risk PRs merge without waiting for a maintainer. When a
same-repository PR from someone with write access is opened ready or marked ready for review, or a
PR into `develop` gets new commits while ready:

1. A size and path check (`scripts/merge-policy.mjs`) blocks auto-merge for PRs over 20 files or
   800 changed lines (not counting lockfiles and other generated files), PRs changing binary files,
   and PRs touching risky areas: CI, build and test tooling (which the required checks run from
   the PR itself), dependencies and toolchain,
   licensing, agent instructions (any `CLAUDE.md`) and Git attributes. A blocked PR always needs a human, and
   the check's reasons lead the verdict as a failed "Auto-merge scope" check, or as plain reasons
   when Claude could not review it.
2. Claude reviews every PR whose diff the GitHub API returns, blocked or not, against the rubric
   in `.github/claude-review.md`, so a finished review reports every check. It judges
   risk by blast radius, reversibility, user impact and test coverage rather than by which code
   changed, and checks for likely bugs, tests for behavior changes (browser tests for UI behavior
   fixes), a showfile migration when saved data changes shape, docs that still match the app, a
   description that matches the diff, release notes that follow the guide, and the written
   conventions in `CLAUDE.md`. It can only read files: the default branch at the workspace root
   and the PR head in `pr-head/`. Its instructions come only from the default branch:
   `claudeMdExcludes` keeps it from loading `CLAUDE.md`, `AGENTS.md` or rules files from
   `pr-head/`, and the Skill tool is denied, so agent files in the PR are only data.
3. The verdict is posted as one comment that later runs update, listing each check as passed or
   failed with a note. On "ready to auto-merge", the PR gets the `low-risk` label and GitHub
   auto-merge, so it merges only once the required checks pass. A reported bug or a failed check
   overrides an auto-merge verdict. Only PRs into `develop` auto-merge. A PR into any other
   branch, such as one higher in a stack or one built on another PR's branch, is reviewed on its
   own diff against that branch, and a clearance only gives it the `low-risk` label for a
   maintainer to merge by hand. It is reviewed when it becomes ready or reopens, but not on its
   pushes or when it is retargeted, so a restack does not review every PR in the stack. Once it
   targets `develop`, its next push is reviewed like any other. The lowest PR of a stack targets `develop` and
   is reviewed like any other PR, but GitHub refuses auto-merge for any PR in a stack, so a
   clearance only gives it the `low-risk` label too.

Pushing to a cleared PR, reopening it, moving its base away from `develop` or converting it to
draft disables its auto-merge and removes the label before any new review starts. The review comment keeps its
content and gains a line naming the commit it reviewed. This keys off the label:
removing the label by hand leaves auto-merge on, so disable auto-merge itself to stop a merge. To keep a PR out of the review entirely, add the
`no-auto-merge` label before marking it ready. Drafts and bot PRs are only reviewed on request.

A maintainer can comment `/review` on a PR to review its current commit again, for example
after the rubric changed or a review failed, or to review a draft. The request shows on the PR as
a **Claude review** check that links to the run and ends with the verdict, while the verdict
comment updates as usual.
`/review skip-policy` waives the size and path check for that commit: the "Auto-merge scope" check
passes with a note naming who waived it, so a PR Claude clears gets auto-merge. The waiver lasts
until the next push, whose automatic review applies the check again. Requested reviews work on bot
PRs too, but never on fork PRs or PRs labelled `no-auto-merge`; the workflow says why in a
comment instead. On a PR in a stack or into a branch other than `develop`, `/review skip-policy`
can earn the `low-risk` label but still never auto-merge. A request on a cleared PR first
withdraws its auto-merge, and a newer request or push cancels a running one.

A requested review of a draft posts its verdict but never adds the `low-risk` label or turns on
auto-merge. Marking the draft ready starts its usual automatic review, which can clear it and which
applies the size and path check again even if the draft's review waived it.

The workflow runs on `pull_request_target`, so the workflow, the rubric and the policy script
always come from `develop`: a PR cannot loosen the rules it is judged by, and changes to them take
effect only after they merge. PR code is never executed. Reviews use the maintainer's Claude
subscription and count against its usage limits, including reviews of PRs the size and path check
blocks.

One-time setup:

1. Run `claude setup-token` and store the token as the repository **secret**
   `CLAUDE_CODE_OAUTH_TOKEN` (a variable is not read).
2. Create a fine-grained personal access token for this repository with **Contents** and **Pull
   requests** read and write, and store it as the secret `AUTO_MERGE_TOKEN`. GitHub does not start
   workflows for merges made by the built-in workflow token, so without it merged PRs would skip
   the `develop` push CI. Until it is set, reviews still post verdicts but never enable auto-merge.
3. Keep **Allow auto-merge** on, and make sure the branch ruleset for `develop` requires every
   check a merge must wait for, including **Release notes**.

## Native execution and caching

`ci.yml` runs all native Rust validation in one Linux job so the
dependency graph compiles once per run. The job runs the `cargo-nextest` push hook,
uploads the tested backend for Playwright, then runs the desktop shell tests
(`cargo test -p app-tauri --all-targets`), Rust doctests through the
`manual`-stage `cargo-doctest` hook, and finally the `cargo-clippy` commit hook.
Each later step reuses the build scripts, proc macros and dependencies the test
build produced; Clippy still compiles metadata-only dependency units of its own.
Later steps run even when an earlier one fails, so every result reports. The local
push hook skips doctests because rustdoc processes every library crate. TypeScript
and Node hooks run once in the downstream WebUI job after the shared WASM assets
are available. The browser demo job does not compile native Rust, because the
browser runtime is a default member and its tests already run here.

Jobs cache Cargo state through the [Rust cache action](../actions/rust-cache/README.md),
which wraps `Swatinem/rust-cache`, keys caches on the pinned compiler only, and
reports reused and rebuilt crates in each job summary.

The native job uses a stable shared key, `native`. The key
deliberately omits a manifest hash so a version bump or profile change restores
the newest native cache instead of starting cold.
The action adds runner architecture/OS, toolchain, compiler environment and
Cargo dependency/configuration hashes; it can restore compatible caches from
older lockfiles. Native profile environment variables apply to the whole job,
including cache restore/save and all Cargo commands.

Only `main` and `develop` runs save caches, which PRs targeting those branches and
release tags restore. PRs and tags never save: GitHub scopes their caches to the
PR or tag itself, so the saves would only fill the repository's cache limit.
Develop pushes run validation without desktop/demo packaging, so desktop
packaging restores no compiled dependencies. Cache warming
starts once this workflow reaches the base branch; the first run for a new
compiler or profile can still be cold.

The cache retains dependencies and installed Cargo tools using the action's
standard cleanup policy. Workspace artifacts and incremental data are not
persisted. Merely retaining workspace artifacts is insufficient when a fresh
checkout changes source timestamps: Cargo may rebuild them. Workspace-artifact
reuse is deferred pending a verified content-based freshness mechanism for the
pinned toolchain.

Validate syntax with `pnpm exec prek run actionlint --all-files`. On the first hosted
run, confirm that a failure in any native step fails the downstream check. After a
successful base-branch run, a PR with unchanged Rust inputs should report an exact or
partial cache hit with no rebuilt dependencies in its job summary.
