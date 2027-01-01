---
type: Specification
title: "Release Process Specification"
description: "Single-version release workflow with CHANGELOG.md."
tags:
  - everruns
  - project
---
# Release Process Specification

## Abstract

This specification defines the release process for Everruns. The process is designed to be coding-agent-friendly while keeping CHANGELOG.md as the single source of truth for release notes. Releases are triggered by asking an agent to prepare a release, which creates a PR. After review and merge, GitHub Actions automatically creates the tag and GitHub Release.

## Requirements

### Workflow

1. **Agent-driven release preparation**: User asks coding agent to release changes (e.g., "release the changes as 0.4.0")
2. **Agent runs `/prepare-release`**: Generates changelog, updates versions, creates PR
3. **User edits CHANGELOG.md**: Add highlights, screenshots, additional notes directly in the PR
4. **CI validates**: All checks must pass
5. **User merges PR**: Squash merge to main
6. **Auto-tagging**: GitHub Action detects release commit, creates tag + GitHub Release using CHANGELOG.md content

The release PR also carries `release-card.yml`, a concise presentation of facts already recorded in the
changelog. CI renders the card through the docs image toolchain for review. At tag time the Release workflow
regenerates the PNG from the trusted commit, attaches it to the GitHub Release, and opens the Release body with
the copy committed in the release's changelog entry. The card is presentation metadata, not a second
release-notes source: it cannot introduce claims absent from `CHANGELOG.md`. The user reviews the highlights
and the rendered card before the release PR merges.

The source-only DO hosting reference is excluded from the publish set. It
demonstrates the public Framework hosting SPI and is built/qualified from source
in CI; Framework does not own vendor DO support.

Each release also publishes a release entry in the public changelog, with the card, and links the
changelog entries of the features it carries from its `CHANGELOG.md` highlights; feature entries
get the version stamped. See [Public Changelog](../docs/changelog.md#releases).

Release readiness also includes the integration backstops that are intentionally kept off the `pull_request` hot path. Before cutting a release PR or merging it, review the latest push-only live integration workflow runs on `main` and the latest `.github/workflows/integration-live-sweep.yml` result. Do not release through unresolved failures there unless the failure is understood, documented, and explicitly accepted.

Everruns ships **one version for the whole platform** (see [Crate Publishing](#crate-publishing)). The product version and every crates.io package move together, so release preparation carries no per-crate audit: bumping `workspace.package.version` releases the entire publish set. The only crate-level decision a release still makes is recording any crate **retired or absorbed** this cycle, whose orphaned package consumers must migrate off.

### CHANGELOG.md as Source of Truth

1. CHANGELOG.md is the canonical source for release notes
2. GitHub Release notes are extracted from the corresponding version section in CHANGELOG.md
3. Each version section contains:
   - **What's Changed** (required) - List of commits: `- <message> ([#PR](url))`
   - **Highlights** (optional) - Significant user-facing features and changes (user-written, with PR links). Include only items that are genuinely noteworthy on their own. Do not pad the list to hit a target count: maintenance releases may have few highlights, or omit the section entirely. Internal refactors, CI changes, dependency bumps, spec/docs updates, and minor fixes belong in **What's Changed**, not here.
   - **Crate Releases** (required) - One line: every published crate ships at the platform version for this release. List only crates **retired or absorbed** this cycle and where their API moved, since those are the packages consumers must migrate off. Under a single platform version the crates.io version of every package is the release version, so the changelog stays a self-contained record without enumerating 40-odd `old → new` rows.

Release notes should not normally include a dedicated "Migration Notes" section. Migration-specific engineering detail belongs in the migration files and migration spec, which remain the source of truth for upgrade and database-migration behavior. If a release has any operator-visible migration caveat, compatibility limitation, or exceptional upgrade requirement, call it out explicitly in the release PR and release notes.

### Product Version Updates

The `/prepare-release` command updates the product version in:
- `Cargo.toml` (workspace.package.version)
- `apps/ui/package.json` (version field)
- `CHANGELOG.md` (new version section)

This version identifies the whole platform: server, worker, CLI binaries, UI,
Docker images, the GitHub release, **and every crates.io package**. Published
crates inherit it with `version.workspace = true` and never declare a version of
their own, so bumping `workspace.package.version` is the entire version change a
release makes. Internal pins in `[workspace.dependencies]` spell the version out
literally and are moved with `scripts/sync-publish-pin-versions.py --write`.

### Crate Publishing

Every crates.io package ships at the platform version. A crate manifest carries
`version.workspace = true`, never a literal version, and every internal path
dependency pins that same version. A release republishes the whole set.

**Why single-versioned.** Independent crate versions were the source of the
release failures, not a defence against them. `everruns-provider` is a transitive
dependency of 37 of the other 40 published crates and `everruns-model-profiles`
of 38, so at `0.x` — where the minor is the breaking slot — one breaking change
near the base republished almost the entire workspace anyway. Measured across
`0.19.0`–`0.28.0`, the last cycles each bumped essentially every published crate
while only a handful carried a real contract change: `0.27.0` was 8 of 41, and
`0.28.0` was 4 of 42 — the other 38 were pure cone re-pins. The independence was
nominal; the bookkeeping was not.

That bookkeeping is what failed. Cutting `v0.28.0` took two further full cascades
and three `fix(release)` commits inside a day — a stranded facade and 12
stranded dependants ([#3652](https://github.com/everruns/everruns/pull/3652)),
and a host that reached an immutable `0.23.0` tag it could not publish from
([#3656](https://github.com/everruns/everruns/pull/3656)).

The cost was not confined to release week, and it does not track consumer impact
at all. [#3659](https://github.com/everruns/everruns/pull/3659) settled on a name
for a contract nobody had adopted yet — `Judgment` became `Decisions` — plus
folded one crate into another. No consumer was using the old name, so the change
broke nothing in practice. But renaming an exported item in `everruns-core` is
breaking *by decision* at `0.x`, so the machinery charged full price: five
crates with real changes and patch bumps for 23 published dependants that changed
nothing, each a manifest edit, a pin, and a republish. That is the clearest
statement of the problem — the release cost was set by where the symbol lived,
not by what it cost anyone. Under a single version that release is a name and one
number.

**What a single version removes, structurally.** These are not checks that were
relaxed; they are failure modes that can no longer be expressed:

- **Stranding and partial cones.** Every crate pins the version every crate is
  published at, so a published dependant cannot be left pinning an incompatible
  predecessor. `check-publish-cone.py` and the Crate Release `strand-check` job
  are deleted.
- **Under-bumping.** Every release advances the `0.x` breaking slot, which is the
  largest bump any API change could demand. `cargo-semver-checks` had nothing
  left to classify — its own gate already skipped candidates that advance the
  breaking slot — so `check-semver-bumps.py` and the sharded **Crate Semver
  Bumps** job are deleted, along with ~45 minutes of rustdoc builds per release.
- **Cascade planning.** There is no per-crate bump to choose, so
  `plan-crate-release.py` is deleted.
- **Source drift at a published version.** The `--check-source-versions` guard
  existed to stop a crate's source changing while its version stayed put. A
  release now bumps every crate unconditionally, so a forgotten per-crate bump is
  impossible and the guard is gone. Between releases the tree carries the last
  released version while source moves on — exactly how `apps/ui/package.json`
  has always behaved.

**What it costs, deliberately.** A crate's version no longer claims "this crate
changed". `everruns-drivers` moves with the platform whether or not it was
touched, and `CHANGELOG.md` is the record of what actually changed. Every release
is a breaking-slot bump for every consumer — which was already true in practice,
since recent cycles bumped everything regardless. Every package in the active published set is republished
each release; crates.io rate-limits this to roughly one publish per minute after
an initial burst, which the dependency-ordered **Crate Release** workflow absorbs.

**What single-versioning does not fix.** Three failure modes are orthogonal to
version choice and keep their guards:

- A published crate depending on a **private or registry-restricted** workspace
  package. This is [#3656](https://github.com/everruns/everruns/pull/3656), and
  `sync-publish-pin-versions.py` rejects it.
- A **new crate name** without registry publishing access, which fails mid-cascade
  and leaves a partial set. This is
  [#3648](https://github.com/everruns/everruns/pull/3648), and a bigger publish
  set makes it costlier, not cheaper. Bootstrap the first version with an owner
  token and configure its trusted publisher **before** merging the change that
  adds it; until then keep it `publish = false`. The publish set is listed in
  `.github/crates-publish-set.txt`, and `scripts/release-preflight.py` fails when
  a package drops `publish = false` without joining that list, so a new name is
  always a reviewed edit. It also fails when a never-published name is held by
  another crates.io owner, or when one release would create more names than the
  crates.io new-crate burst (5) allows. It cannot verify bootstrap credentials or
  trusted-publisher settings, so it prints the new names for the person merging
  to confirm.
- A crate **joining the publish set between releases**. Crate Release plans by
  crates.io presence, so a crate flipped off `publish = false` mid-cycle looks
  unpublished at the current platform version and is dispatched at once. It
  cannot succeed: its pins name that version, but the siblings already published
  at it came from the older commit, so cargo's verification build compiles the
  newcomer against stale dependency source. That is how
  `everruns-integrations-typesafe` 0.28.0 failed after
  [#3666](https://github.com/everruns/everruns/pull/3666) published it while
  0.28.0 was already cut and `everruns-core` 0.28.0 on crates.io predated the
  `DecisionRequest::model` field it uses. The plan now defers a
  never-published crate to the next platform version, where every crate
  publishes from one commit again; `scripts/test-publish-crates-order.sh`
  exercises that against a stubbed index. Nothing is published wrongly either
  way, since the verification build fails closed, but the release run goes red
  until the version moves.

**Keep additive changes additive: `#[non_exhaustive]` on churn-prone public
types.** The cascade argument for this is gone, but the downstream one is not.
At `0.x` the minor is the breaking slot, so adding an enum variant or a public
struct field is a breaking change for **external consumers**: `LlmErrorKind`
gained a variant in `0.25.0` and another in `0.27.0`, and each hard-broke every
consumer's `match`. On a `#[non_exhaustive]` enum the compiler has already forced
a `_` arm, so the addition cannot break them when they upgrade.

The types carrying it are the ones with a demonstrated break, not every public
type: see [`LlmErrorKind`](../../crates/contracts/src/error.rs), the two
[`ContentPart`](../../crates/contracts/src/runtime/message.rs) enums,
[`CapabilityStatus`](../../crates/contracts/src/runtime/capability_types.rs),
[`ModelCost`/`CostTier`](../../crates/contracts/src/model_profile_data/types.rs),
[`LlmCallConfig`/`ProviderConfig`/`LlmCompletionMetadata`/`LlmStreamEvent`/`LlmContentPart`](../../crates/contracts/src/driver_registry.rs), and
[`AgentAction`](../../crates/server/src/domains/audit_logs/record.rs), which grows a variant whenever an
audited agent action is added, and whose two soft-approval variants were classified breaking
under the previous scheme for a change no consumer could observe.
Two consequences are deliberate:

- A `#[non_exhaustive]` **struct** cannot be built with a struct expression (or
  `..Default::default()`) from outside its crate, so each one owns a constructor -
  `new`, `for_provider`, or `Default` - and callers assign the public fields they
  need.
- Exhaustiveness checking is lost for *sibling workspace crates*, not just
  external consumers, so a new variant now falls into a `_` arm instead of
  failing the build. Every such arm says so and states what it does with an
  unrecognized value; they are unreachable in-workspace, where all crates compile
  against one version of the base crate.

Adding a **required trait method** is breaking for the same reason and is not
covered by `#[non_exhaustive]` (this is what `everruns-capabilities` `0.19.0` hit with
`SandboxCheckpointStore::rollback_current_checkpoint`). Ship a new trait method
with a default body unless breaking implementors is the point.

**`#[doc(hidden)]` is not a private boundary.** If a published crate calls an
item, that item is public contract whatever it is annotated with. The published
`everruns` facade drove a hidden steering surface on `everruns-host`
([`crates/core/src/host/runtime/mod.rs`](../../crates/core/src/host/runtime/mod.rs)) across a
crates.io boundary, which is the whole of
[#665](https://github.com/everruns/yolop/issues/665). That surface is documented
public contract now. Document such an item rather than hiding it.

**Retired and absorbed crates.** A single version cannot republish a package that
no longer exists. When a crate is absorbed into another, keep it for one release
as a deprecated shim that re-exports the new home: crates.io and docs.rs show the
newest version's README and docs, so that release is what tells existing users
where the API went, and a yanked version would hide it. The shim's
`description` and README name the new crate, and its items carry `#[deprecated]`
so dependents see the move as a compiler warning. Delete the shim in the next
release and record the move in the changelog. A crate deleted outright, with no
new home, is **yanked** with the **Yank Crate** workflow so new resolutions stop
selecting it. The repository's `CARGO_REGISTRY_TOKEN` carries publish scopes but
not `yank`: every Yank Crate run so far (0.19.1, `everruns-durable-engine` at
0.48.0) failed with crates.io 403 "this token does not have the required
permissions". Until a crate owner adds the `yank` scope to that token, an owner
yanks by hand with `cargo yank --version <v> <crate>`; record the pending yank
in the release thread rather than treating the release as blocked.

**The gate.** One check enforces all of this:

```bash
python3 scripts/sync-publish-pin-versions.py --check   # --write to fix drift
```

It fails on a published crate that declares a literal version, an internal pin
that does not match the platform version, or a published crate depending on a
private workspace package. CI runs it in the **Lockfile** job and again in
**Publish Crate** before the registry token is used.

**Publishing.** On merge to `main` the **Crate Release** workflow
(`.github/workflows/crate-release.yml`) compares each published crate's version
against crates.io, creates the one platform tag `v<version>` at the release
commit when that version is not yet published, and dispatches **Publish Crate**
for each crate in dependency order, so a
dependant never publishes before the dependency it pins. Dependency order
includes dev-dependencies that carry a version requirement (explicit or
inherited with `workspace = true`): `cargo package` keeps them in the packaged
manifest and resolves them from the index. Version-less path dev-dependencies
are stripped and do not constrain the order. Missing that is how v0.34.0 halted:
`everruns-durable` has no normal dependencies, so it was ordered before
`everruns-core`, which it dev-depends on, and could not package.
`scripts/check-publish-order.py` is the guard: it packages every crate in the
plan and fails if a workspace dependency left in a packaged manifest publishes
at or after its dependant. It runs in the CI **Lockfile** job against the plan
for a fresh version, and in Crate Release against the real plan before the
first tag is created, so a bad order stops the release before anything
publishes. Detection is by
crates.io presence, so re-runs are idempotent and a version already published is
skipped. `workflow_dispatch` with `dry_run: true` previews the set.

**A halted cascade is resumed at the same commit or not at all.** Re-running
Crate Release on the release commit finishes it. A run at any other commit
publishes nothing for that version: once a sibling is on crates.io from a commit
other than the one its release tag names, the plan holds back every crate still
at that version, previously published ones included. A version is published from
one tree, never finished from a later one. Before v0.34.2 only never-published
crates were held back, and runs triggered by later pushes to `main` finished
0.34.1 from three different commits. When the fix has to change source, the
version is lost and only the next patch version can finish it (v0.34.0 was
finished by v0.34.1, v0.34.1 by v0.34.2).

**Spending tags to repair a release is a hard blocker.** An agent never creates,
deletes or re-creates release tags, and never cuts another version, to get past
a failed release. It stops and reports the failure, what it would cost (which
tags or version numbers), and the options, and waits for the user's explicit
decision. A pre-approval to "release" or "ship" does not cover it. 0.50.0 was
lost this way: its crate tags were created at two commits that each failed the
full-CI gate, so 0.50.1 had to finish it. Prevent it instead: before merging the
release PR, run full CI on its head (`ci.yml` `workflow_dispatch` with
`full=true`) and merge only when it is green, so the gate that runs after the
tags exist has nothing new to find.

**The release tag is created up front, before anything publishes.** GitHub refuses a
`GITHUB_TOKEN` push of a ref whose tree has different workflow files from the
default branch, so a tag pushed an hour into a cascade fails as soon as any PR
touching `.github/workflows/` merges. Pushing the tag right after the release
commit lands means a re-run only reuses it, and a refused push fails before
anything publishes. The cloud agent proxy refuses tag deletes, so repairing a
failed release with a re-tag needs the user to delete the tag (0.55.0).

**Release preflight checks the number before it is spent.** 0.34.0 and 0.34.1
were each burnt by a cascade that failed part-way, and a version any crate
already holds can only be finished by the next one. `scripts/release-preflight.py`
runs at three points:

- every PR (CI **Lockfile** job, offline): the publish-set list, and that
  `apps/ui/package.json` and the newest `CHANGELOG.md` section carry the
  workspace version;
- release PRs (`.github/workflows/release-preflight.yml`, when
  `workspace.package.version` changes): the new version is higher than anything
  the publish set has on crates.io and no crate already holds it, new names are
  free, and every published crate packages **with verification** in one
  `cargo package` invocation, which builds each crate against its packaged
  siblings the way Publish Crate will;
- after every Crate Release run and daily (`--audit`, or `just release-status`):
  every crate in the publish set has the workspace version on crates.io, and
  every crate's release tag names the same commit. Before this nothing on
  `main` reported a crate a halted cascade left a version behind, and a version
  published from several commits (0.34.1) looked complete. A never-published
  crate with no release tag at this version joined the publish set after the
  version was cut; Crate Release holds it back until the next version, so the
  audit reports it as a notice rather than a failure (durable-engine after 0.41.0).

**A failed publish is retried once before the cascade halts.** Crate Release
re-runs a failed Publish Crate job once, on the same run. Transient crates.io
index errors halted the 0.34.2 cascade three times. The publish job is
idempotent, because an already-published version passes only when its digest
matches this commit's artifact. Publish Crate also raises cargo's network retry
count and uses HTTP/1.1.

**Index visibility is evidence, not a fixed delay.** Before releasing the next
dependent crate, the controller uses
[`wait-for-crate-index.py`](../../scripts/lib/wait-for-crate-index.py) to confirm
that Cargo's sparse index resolves the exact non-yanked artifact from the clean
release commit. Missing versions and transient transport errors are retried
within a bounded deadline; mismatched artifacts halt the cascade.

**Publish Crate** validates the selected manifest version, derives internal pins
from Cargo metadata, and publishes only that package. Publishing cannot be
completed from a sandbox whose egress policy blocks tag pushes — the CI workflow
is the supported path.

### crates.io trusted publishing

The publishing workflow uses GitHub OIDC instead of a stored registry token.
Each publish job obtains a masked, short-lived token only after the package has
been verified without registry credentials. The pinned official authentication
action revokes the token when the job finishes; only the upload step receives it.
Token issuance alone does not prove a crate was published: retain the existing
registry verification and record the first successful OIDC release separately.

Before enabling the workflow, configure every published crate on crates.io to
trust this repository, the publishing workflow filename, and the `release`
environment. The workflow is [`publish-crates.yml`](../../.github/workflows/publish-crates.yml).
The GitHub `release` environment must allow only the `main` branch: the
controller dispatches from main while the job separately validates the requested
package tag and exact source commit. Configure the entire reviewed
[publish set](../../.github/crates-publish-set.txt) before merging the cutover.
The controller correlates the main-branch workflow by its requested package,
tag, source commit and unique dispatch token. The workflow's own commit may be
newer than the release source; it is not the package provenance anchor.

A new crate needs its first version published by an owner with a suitably scoped
API token before crates.io permits a trusted publisher. Complete that bootstrap
and configure trust before adding a new name to automated publication. Bootstrap
with a `0.0.0` placeholder package that only reserves the name, not the real
crate: the real source pins sibling versions that may not match crates.io yet.
The published-version audit treats a name holding only `0.0.0` as not yet
released, so it waits for the next version instead of reddening main. Trusted
publishing cannot yank versions. Preserve any token needed for separate yank or
bootstrap operations; remove obsolete publishing credentials only after a real
OIDC publication succeeds and their other consumers have been checked.

### Migration Handling

Release preparation does not squash feature migrations into a version-named file. Keep migrations as authored.

Do not rename, rewrite, or delete existing migrations just to align them with the release version. SQLx persists migration version, description, and checksum in `_sqlx_migrations`; changing a migration that may already have been applied breaks startup against existing databases.

Before merging a release PR, run the normal migration validation from `knowledge/operations/migrations.md`: filenames in `crates/server/migrations/` must remain strictly sequential with no gaps or duplicates.

If the release has an operator-visible migration caveat, compatibility limitation, or exceptional upgrade requirement, call it out explicitly in the release PR and release notes. Otherwise, do not add migration-specific release notes.

### Lock File Updates

Lock files must be updated when preparing a release. Under a single platform
version every lockfile that resolves a workspace crate records that version, so
the out-of-workspace ones are not optional — a missed one fails its `--locked`
build against the new version:
- `Cargo.lock` - Run `cargo generate-lockfile`
- `crates/everruns/tests/fixtures/external-consumer/Cargo.lock`,
  `evals/generic/Cargo.lock`, `evals/guardrail-calibration/Cargo.lock`,
  `evals/platform-capability/Cargo.lock`, `evals/tool-search-reveal/Cargo.lock`,
  `evals/shell-code-mode/Cargo.lock`,
  `evals/web-search-providers/Cargo.lock`,
  `examples/weekend-concierge-host/Cargo.lock` - Run `cargo generate-lockfile` in each
- `apps/ui/pnpm-lock.yaml` - Run `pnpm install --lockfile-only` in `apps/ui` to regenerate
- `apps/docs/pnpm-lock.yaml` - Run `pnpm install --lockfile-only` in `apps/docs` to regenerate

This ensures lock files reflect the current version and any dependency updates.

### Commit Convention

Release commits use: `chore(release): prepare vX.Y.Z`

This commit message triggers the auto-tagging workflow on merge to main.

### Manual Release Trigger

If the automatic release workflow fails, you can manually trigger it:
1. Go to **Actions → Release → Run workflow**
2. Enter the version number (e.g., `0.5.0`)
3. Click **Run workflow**

The workflow will extract release notes from CHANGELOG.md and create the GitHub Release.

### GitHub Release

1. Tag format: `vX.Y.Z` (e.g., `v0.4.0`)
2. Release title: `vX.Y.Z`
3. Release body: Extracted from CHANGELOG.md section for that version
4. Release card: `release-card-vX.Y.Z.png`, rendered from the reviewed `release-card.yml`
5. Docker images tagged with version, plus the binaries they carry as
   `everruns-server-<target>.tar.gz` and `agentd-<target>.tar.gz` release assets (both from
   Docker Publish, triggered via `workflow_dispatch` from Release workflow)
6. Pre-built CLI binaries attached as release assets (triggered via `workflow_dispatch` from Release workflow)
7. crates.io packages ship at the same version; each is published by the **Publish Crate**
   workflow from the same trusted `vX.Y.Z` tag. One platform version needs one tag: the
   per-crate `crate/<package>/v<version>` tags of 0.55.0 and earlier came from independent
   crate versions, and 20 of them had to be deleted by hand to re-cut 0.55.0. Crate Release
   creates `vX.Y.Z` before it publishes, and the Release workflow reuses it when it already
   names the release commit (it fails when it names another commit).

> **Note:** Tags created by `GITHUB_TOKEN` don't trigger other workflows (GitHub anti-recursion).
> The Release workflow explicitly dispatches Docker Publish and CLI Binaries
> after creating the product release. Crate publishing validates the
> `v<semver>` tag, the selected package's resolved version, the expected
> commit SHA, and reachability from `origin/main` before the crates.io token is
> used.

### CLI Binary Assets

The `Publish CLI Binaries` workflow builds and attaches pre-built CLI binaries to each GitHub Release:

| Asset | Target |
|-------|--------|
| `everruns-x86_64-apple-darwin.tar.gz` | macOS Intel |
| `everruns-aarch64-apple-darwin.tar.gz` | macOS Apple Silicon |
| `everruns-x86_64-unknown-linux-gnu.tar.gz` | Linux x86_64 |

Each archive contains the `everruns` binary. SHA-256 checksums (`.sha256` files) are included for verification. These assets are used by the Homebrew formula for installation.

### Homebrew Formula Update

After all CLI binaries are built and uploaded, the `Publish CLI Binaries` workflow automatically updates the Homebrew formula at `everruns/homebrew-tap`. It downloads the SHA-256 checksums from the release, generates an updated `Formula/everruns.rb`, and pushes it to the tap repository.

**Auth:** Uses the `HOMEBREW_TAP_GITHUB_TOKEN` PAT from Doppler (via `DOPPLER_TOKEN` secret), which has push access to `everruns/homebrew-tap`.

### Docker Image Tagging

| Event | Platforms | Tags Generated |
|-------|-----------|----------------|
| Version tag (`v*`) / `workflow_dispatch` | `linux/amd64` + `linux/arm64` | `vX.Y.Z`, `latest`, SHA |
| Pull request (Docker-relevant paths only) | `linux/amd64` | SHA |

- **`latest`**: Updated on version-tag builds. Recovery of an older published release does not overwrite the current release channel.
- **SHA tags**: Generated on every build for traceability (short + full SHA).
- **No `:development` tag and no per-main-commit images.** Docker images are a release artifact, not a per-commit artifact. Pin consumers to a released version (`vX.Y.Z` or `latest`).
- **Exception: sandbox images.** `sandbox-images.yml` also publishes `sandbox-dev` and `sandbox-desktop` as `:edge` plus SHA tags when a push to `main` changes `docker/sandbox/` or the sandbox guest, so a deployment can try them before a release (`KUBERNETES_SANDBOX_IMAGE`, `KUBERNETES_SANDBOX_DESKTOP_IMAGE`). The path filter keeps that rare. Releases call the same workflow for `vX.Y.Z` and `latest`.

#### How images are built

Release binaries compile once per architecture on native runners (`ubuntu-latest` for amd64,
`ubuntu-24.04-arm` for arm64), all in parallel, in three groups: the server (with `sqlx` and the
egress proxy), the generic `agentd` with the platform edge `everruns-edge`, and
the static sandbox guest. The server binary carries every product role: the API, `all-in-one`,
the edge (`everruns-server agentd edge`) and the admin tools
(`everruns-server migrate`, `reencrypt-secrets`, `dataplane`). The data plane image carries only
`agentd` (its entrypoint since 2026-12-26) and `everruns-edge`. Decision (2026-12-16): a role of
the server is a subcommand, never a binary of its own, because every extra binary linked the same
crates under other features and compiled them again (SaaS spent about an hour of a two-hour image
build on `everruns-edge` and `everruns-dataplane` alone, and each of `everruns-migrate`,
`reencrypt-secrets` and `everruns-dataplane` paid its own 15-25 minute ThinLTO link). Exception
(2026-12-31): `everruns-edge` is built in the agentd group, because since #6196 its dependency
graph is agentd's plus the edge crate with the same features; it costs one link there and keeps
the 160 MB server binary out of the data plane image. The jobs run inside the same `rust:*-slim-bookworm` image
as `docker/Dockerfile.unified`'s builder, so the binaries link against the bookworm glibc the
distroless and `debian:bookworm-slim` runtime bases ship. `docker/Dockerfile.prebuilt` then
packages them into multi-arch images in minutes, and the same binaries are uploaded as release
assets, so a downloaded binary and the image carry identical files.

Why: until 0.49.0 the images compiled inside Docker. One 4-core runner built amd64 and then arm64
back to back (BuildKit `max-parallelism = 1`), and every release started from an empty cargo cache
because BuildKit cache mounts do not survive ephemeral runners; the GitHub Actions layer cache could
not help since the source layer changes every release. 0.49.0 spent 2h23m there (64 min amd64,
69 min arm64, 6 min exporting a cache that was never reused), the critical path of the whole
release, while a separate workflow compiled the same server and worker natively in 25-35 min.
`docker/Dockerfile.unified` stays for building images from source locally.

#### Trigger rationale

Docker images are expensive to build, even with native per-architecture compilation. Earlier versions of this workflow built on every push to `main` to keep a `:development` rolling tag, and on every PR to validate the build. That produced ~40–60 min of multi-arch build time per merge to main and ~18 min per PR, almost all of which was wasted when the change did not touch Docker infrastructure.

The current trigger shape (`docker-publish.yml`):

1. **Release-only publish.** Multi-arch images are built only on version tag pushes and the `workflow_dispatch` the Release workflow fires after creating the tag. The slow arm64 path runs a handful of times per week instead of on every merge.
2. **Path-filtered PR validation.** The workflow still runs on PRs, but only when Docker-relevant paths change (`docker/**`, `apps/ui/Dockerfile`, `apps/ui/.dockerignore`, `.dockerignore`, `.github/workflows/docker-publish.yml`, and its source resolver/tests). Rust/UI source changes are not validated per-PR; a broken Dockerfile will be caught by this gate, a source regression that only manifests inside the image is caught at release-tag time.
3. **No rolling main-branch tag.** Dropping `:development` removes the hidden-drift problem where `:development` could silently lag main (e.g., under a paths-filter) or produce images for every commit (expensive). Consumers that need a mainline image use an on-demand snapshot (below), build locally, or use a released tag.
4. **On-demand main snapshot.** Dispatching Docker Publish from `main` with an empty `tag` publishes every image (server, worker, admin, shard, UI, sandbox images) for the dispatched commit, multi-arch, under its full and short SHA tags only: never `latest`, a version, or a release asset. It exists so a self-hosted cluster can run current main between releases (`gh workflow run docker-publish.yml --ref main`, then `everruns k8s up --chart charts/everruns --image-tag <sha>` from a main checkout, since the chart must match the images).
5. **Stock-only main snapshot.** For an amd64 all-in-one deployment, dispatch Docker Publish from main with `stock_only=true` and no tag. It builds the server, fsdmount and both UI images, publishes a separate `stock-<full SHA>` image and reports its immutable digest; a repeated dispatch reuses the exact verified stock image. The separate tag also stops PR validation's merge checkout from masquerading as a trusted main snapshot. Generic agentd, standalone admin/server and sandbox image publication remain part of the full snapshot and release path. Stock does not change the version-tagged sandbox images selected by the runtime, or an operator's explicitly configured image. Use a full snapshot when qualifying such changes. Compose and Helm post-publish smokes run on release images, not main snapshots; weekly schedules retain drift coverage. The full-org nightly checks still qualify new main SHAs and rerun a previously passed unchanged SHA at least weekly.

#### Recovering a failed image publication

Dispatch Docker Publish from trusted `main` with the existing release tag to use a
repaired pipeline without moving the release tag. The resolver requires a published
GitHub release, checks the tagged workspace version, and passes its exact commit to
both image jobs. Image revision labels and SHA tags identify that release commit,
not the workflow's main-branch commit. Arbitrary branch dispatches and mismatched tag
refs are rejected before publication jobs start. Older releases retain their version
and SHA tags without updating `latest`.

The shared Rust builder bounds BuildKit solver concurrency so the two architectures
do not compile simultaneously on one hosted runner. The recovery command and source
validation live in [Docker Publish](../../.github/workflows/docker-publish.yml) and
[its resolver](../../scripts/docker-release-source.py).

When a Dockerfile change is the *point* of a PR, the workflow runs and validates the amd64 build before merge. When the Dockerfile has not changed, the workflow is skipped entirely.

### Tooling

- **git log**: Lists commits since last tag for changelog generation
- **GitHub Actions**: Auto-creates tag and release on merge
- **`/prepare-release` command**: Agent-invocable command for release preparation
- **`just release-preflight` / `just release-status`**: crates.io checks before a release merges, and what a cascade left unpublished after

## Non-Requirements

- No automatic version calculation (user specifies version)
- No release branches (releases from main only)
- No release candidates or pre-releases (can be added later if needed)
