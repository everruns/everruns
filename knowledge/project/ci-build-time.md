---
type: Specification
title: "CI Build Time"
description: "Why the Rust CI jobs spend most of their wall-clock compiling, and which levers actually move it."
tags:
  - everruns
  - project
  - build
  - ci
---
# CI Build Time

## Abstract

The PostgreSQL integration shards were the longest jobs on PR runs, and the obvious
reading — that the tests are slow — was wrong: they spent roughly six times longer
compiling than executing tests. This concept records the measured breakdown so the
question does not have to be re-investigated, and separates the levers that work from
the ones that look plausible and do not. The shape generalises to the other Rust jobs,
which share the same cache and linker characteristics.

## Local pre-push linting

Local Clippy checks changed packages and their reverse Cargo dependencies,
including optional and dev dependencies, with all targets and features retained.
This avoids linting the server's large library and test targets for an agentd-only
change. Cross-package renames select both owners. Manifest, toolchain, build
configuration and lint-workflow changes, unknown Rust owners, failed selection,
and explicit full runs retain workspace-wide linting. CI's full lint gate stays
unchanged. Selection and fallback regression tests live in
[`scripts/test-pre-push-rust.sh`](../../scripts/test-pre-push-rust.sh) and the
[`pre-push context test`](../../scripts/test-pre-push-context.sh).

## Native migration filesystem fixtures

Positive native migration tests require same-volume reflink semantics. Existing
agentd affected tests and the main `llm-core` unit leg use a disposable 8 GiB sparse
XFS image, with no extra job or larger runner. The helper verifies mount UUID and
loop-image association before unmounting, resets TMPDIR for subsequent actions,
and refuses a foreign or changed mount. Its control-path tests use fake tools;
only the actual Linux CI run proves the positive storage behavior. Unsupported
filesystems still exercise primitive refusal without weakening the positive
migration assertions.

## Validation policy

Pull requests run formatting, linting, repository guards, affected workspace tests,
and relevant UI/docs checks. The affected set includes reverse Cargo dependencies;
server persistence, authorization, and migration changes add focused contracts.
Idempotent admission and request-transaction changes also execute the real Agent API and Console cancellation/replay contracts.
MCP adapter, shared command-catalog and MCP domain-test changes execute the endpoint protocol and tenant-isolation contracts in focused PR validation.
Shared MCP client, event-trigger service, and event egress fixture changes also
execute the event-trigger lifecycle contracts before merge, including subscription
refresh and signed webhook delivery through the streaming client boundary.
History and manager-context changes exercise the real REST/command revision
contract before merge, including the first mutation's restorable baseline.
API and command changes also exercise the production-router scope sweep;
declaring a command's HTTP operation in OpenAPI does not mount its handler.
The durable isolation job provisions its own source scanner. Missing or failed
scans are incomplete checks, never evidence of a clean architecture boundary;
the [scanner regression](../../scripts/test-durable-isolation.sh) exercises both
failure paths alongside matching and clean source fixtures.
MCP credential and worker-transport changes also exercise the gRPC identity and
connection-required contract before merge.
The integrations offline configuration also selects Discord, Slack and webhook drivers, so
provider bridge and signed-ingress regressions execute rather than merely compile.
Hosted capability graph validation selects both portable builtins and environment
capabilities, matching server/worker composition; either catalog alone can omit
dependencies supplied by the other.
Database-backend changes also exercise production-router fixtures that configure
their own environment outside the shared API harness.
API integration test, capability rollout and shared database fixture edits execute
the API integration contracts in focused PR validation, preserving serial fixture isolation.
Changes to the pool-isolation fixture execute that domain contract in focused PR
checks; the [offline selector regression](../../.github/scripts/ci/test_policy.py)
proves selection through actual Rust compilation and filtered execution.
Ordinary Rust changes do not build the server/worker/CLI binaries, full PostgreSQL
shards, SDK cohorts, or Docker images. Public API and packaging inputs retain their
specific consumers. Chaos functional coverage uses the existing shared CI binaries
in broad batches and PRs touching the harness or cancellation controls; its
separate release-profile build is a manual benchmark. See
[selection](../../.github/scripts/ci/focused.py) and
[workflow routing](../../.github/workflows/ci.yml).

Main uses push-triggered coalescing: one batch runs to completion while only the
newest pending revision survives. There are no code-validation scheduler ticks when
main is idle. Change detection compares the selected revision against the last
successful ancestor batch, covering intervening merges. Failed, cancelled, PR, and
label-only runs never advance the baseline. Without a baseline every surface runs.
Actions history records attempts; a failed revision receives no automatic same-SHA
retry. See [baseline selection](../../.github/scripts/ci/plan.py).

Nightly validates feature-isolation shapes and portability/MSRV when code changed
since the previous nightly attempt. Provider health still runs without source
changes because external behavior can change independently. Dependency advisories
retain their independent schedule. Explicit full validation always runs all surfaces.

Functional PR/main database tests use native PostgreSQL and private template copies.
Nightly/full suites supply a disposable external PostgreSQL service with durability
on. Durable-store tests keep their external service in every broad batch. Tests that
share process-global state retain serialization within each process. Native domain
and API integration targets use a few independent serial batches, each with its own
PostgreSQL cluster; explicitly configured external databases retain one serial
process because raw-pool fixtures share them. A fixture readiness handshake warms
the native installation before other batches start. The executable is compiled once
and its inventory is partitioned without dropping tests or creating a process per
test. Private-database server unit tests retain bounded thread concurrency. See [Embedded PostgreSQL](embedded-postgresql.md).

Release workflows require successful full validation of the exact main revision
before publishing. A successful ordinary batch or a different revision cannot
satisfy that gate. A manual full run can select a main ancestor while main advances;
every consumer checks out that selected revision. See
[release gate](../../.github/scripts/ci/wait_full.py).

A trusted completion workflow maintains one owned Linear issue per failing check,
with revision range, run/check links, and candidate PRs. It preserves human analysis,
ignores stale events, and resolves only after a later successful batch containing
the failing revision passes the check. A same-revision green rerun needs human
infrastructure triage. See [failure tracking](../../.github/scripts/ci/track_failures.py).

The accepted tradeoff is that cross-component regressions can be found after merge.
Target ordinary PR wall time below ten minutes; measure it rather than infer savings
from removed jobs. Compare warm runs with warm runs and record both wall time and
runner minutes. Broader workspace artifact caching and larger runners need
warm-run benchmarks after workload reduction; experiment keys must not become the
normal CI cache baseline without evidence, accounting for repository cache pressure.

## Measured Baseline

Taken from the domain shard before any change ([run 35165812202](https://github.com/everruns/everruns/actions/runs/35165812202), 16.2 min total):

| Step | Build | Tests |
|---|---|---|
| blob offload | 5m36s | 1.0s |
| domain integration | 3m07s | ~50s |
| previously-unenumerated | 3m18s | ~110s |
| **Total** | **12m01s** | **~2m45s** |

After the levers below, on a warm cache: domain 16.2m to 7-9m, server 14.3m to 10m,
durable 9.1m to 2-3m.

## Constraints

- **Server release builds bound compiler concurrency.** The product server's
  release library compiler was killed with two jobserver slots on a standard
  runner. Its image build retries at one slot after a two-slot attempt while
  retaining the production optimization and LTO settings. Other packages
  retain their existing parallelism; this is not an alternate release profile.
- **Release binaries build on free standard runners.** Decision (2026-12-24):
  the paid 8-core runner tried from 2026-12-17 built the amd64 server in 21-33
  minutes against 43-58 on `ubuntu-latest`, at about $0.65 a build. That buys
  speed only, so it is gone; the CI policy check rejects bringing it back.
- **Server and tools image completion have bounded headroom and progress evidence.** The
  [amd64 server job](https://github.com/everruns/everruns/actions/runs/48357756934/job/148495794584)
  reached its 120-minute deadline after about 85 minutes without a Cargo progress
  line; the log showed neither a Rust diagnostic nor a completed build. The
  [tools job](https://github.com/everruns/everruns/actions/runs/48431598329/job/148759603623)
  also exhausted that deadline before producing its binaries. Both groups get
  the same bounded build allowance and observer; exact limits live in the
  [image workflow](../../.github/workflows/docker-publish.yml). A 60-second
  observer reports descendant CPU, summed RSS, and compiler/crate or linker labels
  without logging full arguments or environment. Samples cannot identify an
  internal LLVM pass, prove a hang, or guarantee completion within the new limit.
  Cancellation terminates and reaps only owned children with bounded escalation.
  Production profiles, features, compiler concurrency and required checks stay
  unchanged. No native Cargo cache is introduced by this deadline change.
- **Core has no workspace-docs build dependency.** Its old build script
  emitted a documentation-presence flag with no consumers in the core crate
  and watched the entire documentation tree. Cargo consequently rebuilt the
  library after unrelated changelog edits. Removing that unused script keeps
  the core cache independent of those edits; crates that embed documentation
  declare their own inputs. A small Cargo reproduction with the original
  script confirms that the library stays fresh after the script is removed.
- **Generated descriptors are outputs.** The [E2B build](../../crates/integrations/build.rs)
  generates a descriptor before calling ConnectRPC codegen. Registering that same
  descriptor as a Cargo input invalidated warm integration and downstream builds.
  Track the source proto and decoder environment setting instead; cache-hit claims
  require a second unchanged invocation, not just a successful compile.
- **Invocation count drives build time.** Each `cargo test` invocation pays its own
  codegen and link pass, so CI keeps the count per shard to a minimum: the domain shard
  runs one invocation. The server shard builds library, contracts and repository
  artifacts together, then directly executes them with target-specific concurrency.
- **`Compiling <pkg>` does not mean the crate was rebuilt.** Cargo prints it whenever it
  builds any unit of a package, including a single test binary. Reading those lines as
  rebuilds is what first made this look like a 3x redundant compile.
- **`--lib` and `--test` need different lib builds.** `--lib` compiles a test-mode lib,
  `--test` a plain one. They are distinct compilation units, so splitting them across
  invocations forces one genuine extra compilation. That cost is inherent to cargo.
  Server test compilation bounds Cargo to one build job: the large library and
  integration targets must not compete for hosted runner memory. This preserves
  the selected targets, cached profiles and test execution concurrency. The shared
  [compiler helper](../../.github/scripts/ci/libtest.py) applies the limit after
  cache selection for both focused PR and broad main runs.
  Clippy uses the same compiler-memory bound for its large library and test
  targets. Its bounded cold-build margin accommodates serialized linting;
  target selection, feature flags, profiles and cache ownership stay unchanged.
- Measured on `everruns-server`: `--lib` cold 6m00, the first `--test` after it 3m41,
  each further `--test` ~29s. The residue is linking that test binary, which is
  unavoidable — the crate has 51 of them. CI shows the same shape (4m25 then 3m00 for
  three binaries). The current layout is close to the floor; do not re-cut it without
  new measurements.
- **Fewer test binaries, fewer links.** The domain shard's server tests are one target,
  `crates/server/tests/domain/main.rs`, with each former file as a module; it replaced 40
  binaries that each linked the whole server crate. A test file stays its own binary only
  when it installs process-global state (a metrics recorder, env vars), since those leak
  across tests sharing a process. New server integration tests go into `domain/` by default. The same shape
  holds for the server shard (`contracts`, `server_integration`), `everruns` (`facade`,
  `local`, `host`, `consolidated`), `everruns-core` (`consolidated`), `everruns-capabilities`
  (`consolidated`), `everruns-ard` (`consolidated`), `everruns-cli` (`consolidated`) and
  `everruns-test-support` (`integration`).
  Core consolidation replaces the former engine/builtins/MCP/AG-UI host binaries.
  Two narrow host-shim feature runs intentionally verify MCP and host-shell without
  feature union hiding their transport or integration dependencies; the legacy host
  fixtures retain serial execution.
- **A `--no-run` prebuild does not help.** It was tried and removed: the targets it
  builds are not reused by later `cargo test` steps, so it only adds a wave.
  Focused server PR tests and the broad server shard instead compile their selected targets in one invocation
  and execute Cargo's emitted libtest binaries directly, retaining each target's
  filters, package working directory, and manifest environment. This avoids a
  second Cargo build without dropping the authorization contracts. The runner
  reports compilation and per-target execution separately; other affected-crate
  groups retain Cargo execution and their doctests.
- **Compile workflow tests before binaries are ready.** The workflow suite used to
  start compiling only after the server/worker build completed. Its libtest producer
  now runs alongside that build, using the integration dependency cache read-only.
  Execution downloads the same-run executable, verifies its checksum and supplies
  Cargo's package context. Provider credentials remain confined to trusted-main
  execution. See [artifact execution](../../.github/scripts/ci/libtest.py).
- **One producer per `rust-cache` `shared-key`.** Cache entries are immutable, so the
  first job to finish writes the key. When ten jobs shared one key, a light job could
  store a `target/` shaped for a different workload and every heavy consumer rebuilt on
  top of it — the key reported a full match while 490 of 532 crates recompiled. Keys are
  now split by workload with the heaviest consumer pinned as the sole producer.
- **Keep large CI Rust cache writes on main.** PRs restore the canonical
  dependency caches but do not retain their own Rust copies. Immutable generations
  already compete under a fixed repository budget; branch copies can evict the
  useful main baseline. The offline eval workflows follow the same writer rule;
  their independent Cargo workspaces still share the repository's cache budget.
  Source policy changes apply when a workflow adopts them, not retroactively to
  older PR heads. The trusted [closed-PR cleanup](../../.github/workflows/ci-cache-cleanup.yml)
  also removes remaining Node and tool caches of closed PRs when main moves, rechecking current PR
  state and accepting only exact PR merge refs. It never deletes branch caches or
  executes PR code. It does not use `pull_request_target`, which GitHub blocks by
  default in public repositories. No periodic tick or paid cache-capacity increase
  is required.
- **Retire secret-bearing build outputs, not just vulnerable versions.** After a
  dependency build-script disclosure, invalidate affected compiled-target caches
  and remove contaminated local build output. A new lockfile hash alone is not
  containment: prefix restores can carry the old files into a new generation.
  Registry-only and binary-only caches have a different content boundary. The
  [libz-sys advisory](https://rustsec.org/advisories/RUSTSEC-2026-0418.html) is the
  concrete case; dependency selection remains owned by `Cargo.lock`.
- **A cache miss must still fit the job.** A focused server run with no Rust
  cache spent 33m48s compiling; all 3,706 unit, 65 persistence, one router and
  85 selected domain tests passed before the forty-minute job timed out
  ([run](https://github.com/everruns/everruns/actions/runs/40613751449/attempts/1)).
  Its unchanged retry spent 35m16s compiling and was interrupted during units.
  The focused server matrix leg therefore retains bounded cold-build headroom.
  The main PostgreSQL server shard needs the same protection: a 33m35s compile
  plus 3,812 passing unit tests and 66 passing contracts exhausted its forty-minute
  budget before persistence validation completed
  ([run](https://github.com/everruns/everruns/actions/runs/40816428430)).
  The domain shard also exhausted forty minutes after a 4m33s release build and
  27m35s test compilation left too little time for serial execution
  ([full run](https://github.com/everruns/everruns/actions/runs/41169505295/attempts/1)).
  Both server and domain therefore have bounded sixty-minute budgets; durable
  keeps forty minutes. The domain run also reported a failing MCP test before
  cancellation; more compilation headroom does not resolve or waive that failure.
  Test selection, cache keys, compile memory limits, profiles and execution
  concurrency are unchanged. This margin is not evidence
  of a warm-cache latency improvement or a guarantee that a cache remains resident.
  The focused server leg also needs sixty minutes: a later cache miss spent
  43m03s compiling, then timed out at fifty minutes while its 4,331 unit tests
  were still running, before contracts and selected domain tests
  ([run](https://github.com/everruns/everruns/actions/runs/43303479124/job/131480765761)).
  That run exposed an obsolete Browserless opt-in fixture, removed separately;
  additional headroom does not waive a failing test.
  The foundation leg also has a sixty-minute ceiling: a cold run reached its
  forty-minute limit during documentation tests after 170 completed test
  summaries reported no failures
  ([job](https://github.com/everruns/everruns/actions/runs/47959687336/job/147118841484)).
  Its cancellation left the PR without a verdict despite its other checks
  passing. The commands, selected tests, cache keys, and build parallelism stay
  the same; the larger bound permits completion without excusing test failures.
  The broad llm-core unit leg also needs sixty minutes: its 14m58s build
  followed by serial test suites exhausted forty minutes during the 10,000-schedule
  case, after all 19 install cases and all five recovery cases had passed
  ([job](https://github.com/everruns/everruns/actions/runs/48253692761/job/148130321663)).
  Qualification artifact packaging was not reached, leaving the real control-plane
  custody consumer skipped. The broad facade-cli leg also needs sixty minutes:
  its forty-minute deadline cancelled the penultimate no-hosted TypeSafe check
  after 85 passing test summaries; the final OpenAI Decisions suite had not run
  ([job](https://github.com/everruns/everruns/actions/runs/48354538661/job/148484566091)).
  Completed compile/check invocations included 10m14s for the facade build and
  7m48s for bare-facade linting. Provider-engine and host-mcp retain forty minutes.
  Test selection, assertions, profiles, invocations and serialization are unchanged;
  additional job time does not turn either cancelled run into a passing verdict.
  The S3 blob backend job (a `save-if: false` consumer of `integration-v2`) found
  neither its Rust nor its sqlx-cli cache, and thirty minutes cancelled it seconds
  after both suites passed
  ([nightly](https://github.com/everruns/everruns/actions/runs/42979283876/job/130385796334));
  it now has forty-five.
- **Docs notebooks share the site job's budget.** In the same full run, notebook
  execution took 15m40s and the site finished building and checking links just
  as the twenty-minute job expired. Release-card checks never ran. The docs job
  allows thirty minutes for notebook compilation, the site and those final checks;
  successful site output alone is not complete validation.
- **Rotate the key name when changing producers.** Immutability means a pinned producer
  cannot replace an entry written under the old race; the `-v2` suffixes exist for that
  reason. Bump the suffix again if a key is ever poisoned the same way.
- **Jobs sharing a key must agree on `RUSTFLAGS`.** It is part of cargo's fingerprint, so
  a job joining a key without the linker flag silently invalidates the shared `target/`.
- **Linking, not codegen, dominates the test build.** `crates/server` alone has 51 test
  binaries, each linking the whole server crate. CI uses `lld` on the heavy jobs through
  a job-scoped `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS` rather than a checked-in
  `.cargo/config.toml`, so a checkout without `lld` still builds.
- **Measure before deleting installed SDKs.** Two controlled hosted runners began
  with 85 GiB free, yet Android deletion consumed 76–100 seconds. Focused PR groups
  and the largest unit-test shards now skip SDK cleanup when at least 50 GiB is
  available. Smaller images retain their previous cleanup paths, including the
  extended tooling list for the heaviest shards. The broad focused foundation
  group requests 100 GiB instead: its runner skipped cleanup at 87 GiB free,
  restored a 2,568,785,536-byte Rust cache archive, then had only 89 MB left when the
  agentd library-test linker died with SIGBUS
  ([job](https://github.com/everruns/everruns/actions/runs/48261963018/job/148158102240)).
  The earlier passing run used the identical selected Cargo command without that
  Rust cache restore. Other groups keep the 50 GiB preparation threshold; the
  existing cleanup paths, cache, profiles and complete selected tests are unchanged.
  The threshold decides whether to clean installed SDKs, not a guarantee of
  available capacity after cleanup or a passing runtime result. See
  [disk preparation](../../scripts/ci-prepare-disk.sh). This avoids trading latency
  for the earlier disk-exhaustion failure.

The workflow-test producer also uses conditional disk preparation: an unconditional
SDK cleanup plus linker package setup exhausted its five-minute startup budget in
[main run 38663303410](https://github.com/everruns/everruns/actions/runs/38663303410).
Rust jobs now reuse the image's existing linker, exposing its versioned executable
under the standard command name in runner-local temporary storage when needed.
Any installed LLVM major qualifies (the newest wins), so a runner-image LLVM bump does
not route every job through apt. Package installation remains a bounded fallback, and shared Cargo linker flags
stay identical. See [linker preparation](../../scripts/ci-prepare-linker.sh).

## CI-only optimization measurements

The first same-revision, pinned-image profile trial measured opt-level 1 versus 0:
20m18s versus 9m14s cold, and 13m24s versus 5m37s with dependencies retained.
Both compiled successfully; a later probe incorrectly tried to request worker help
and was repaired because the worker starts directly from environment configuration.
The corrected trial repeats both profiles and validates archive size plus retained
line-number/symbol sections. See [initial trial](https://github.com/everruns/everruns/actions/runs/38659951614)
and [corrected trial](https://github.com/everruns/everruns/actions/runs/38661696094).
These are paired samples, not a latency distribution or an ordinary-PR SLO.

Hosted functional CI adopts the faster optimization setting only for its shared
server/worker/CLI producer, retaining line-number backtraces and the existing
workflow, chaos, CLI, SDK and full-stack consumers. Its dependency key is isolated
from the previous profile; published release settings and the test dependency
caches are unchanged. Faster artifact compression limits transfer preparation
cost for the larger executables. See [producer](../../.github/workflows/ci.yml).

The chaos consumer keeps its HTTP and gRPC listeners below Linux's outbound
ephemeral range. Fixed listeners inside that range can fail startup after an
unrelated outbound connection claims the port; Docker-assigned database ports
remain independently reserved. The harness regression checks this CI boundary.

The same library executable passed all 3,704 tests (four ignored) in each of six
native-PostgreSQL runs, in thread order 2/4/8/8/4/2. Mean execution was 309.8s,
265.1s and 262.3s respectively. Eight threads saved only about one percent versus
four, so CI retains four and the existing serial integration targets. The pilot
compiled the library in 524.4s; a separate warm focused-server sample spent 430.5s
compiling and 251.9s executing library/contracts. Remaining ordinary-PR latency is
still dominated by Rust compilation; sub-ten-minute whole PR latency is unproven.
Private database isolation is unchanged. See [concurrency trial](https://github.com/everruns/everruns/actions/runs/38659951614).

Explicit full dispatches also run the offline CLI chat check against the candidate
server with an enabled LlmSim model. Provider credentials stay out of that job.

The control-plane history custody consumer reuses the qualification executable
from the existing llm-core invocation and the shared server binary producer. Cargo
JSON identifies the executable from that invocation; a revision/checksum manifest
and exact case inventory prevent selecting an older target directory artifact.
After [v1 retirement](../execution/data-plane-v2/v1-retirement.md), the same server
runs the persisted channel trigger through its cluster job pool. The runtime case
requires a completed durable task, a single canonical admission and one captured
provider delivery. The PostgreSQL consumer performs no Cargo build. Its additional wall time remains
to be measured in hosted CI; binary reuse alone is not a measured speedup.

## Success Bar

The agentd mixed-version workflow caches the same dedicated Cargo target directory
with the previous source isolated in a nested target. The staged old executable
is verified before and after cleaning its workspace artifacts. Its former cache selected the
repository's default `target/`, while the build redirected output elsewhere, so no
compiled dependency artifacts survived. The corrected cache generation includes the
actual target path; the old and new binaries are still rebuilt and the live upgrade
proof still runs. A cold sample spent 20m50s building and 40s proving the upgrade
([run](https://github.com/everruns/everruns/actions/runs/47921185505)); a warm-cache
improvement requires a later restore and is not established by this correction alone.

- A claim that a CI job is slow cites the build/test split from its log, not the job
  duration alone.
- Timings are compared warm against warm. A run that rotates a cache key — any change to
  a manifest, the lockfile, or `RUSTFLAGS` — starts cold and is not comparable to a warm
  one; several apparent regressions during this work were only that.
- Changes that move work between jobs state what the required check still covers.

Relevant references:
- [`knowledge/project/build-artifact-size.md`](build-artifact-size.md) - why the crates compile large in the first place.
- [`knowledge/project/dismissed-options.md`](dismissed-options.md) - `codegen-units` tuning.
- [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) - the shards, cache keys, and linker wiring.

The full PostgreSQL server leg has a ninety-minute bound after a measured
[sixty-minute cancellation](https://github.com/everruns/everruns/actions/runs/48382447159/job/148584307129).
Compilation took 42m28s; all 4,764 server and 81 contract tests passed, then
163 repository tests passed with steady progress until cancellation. The remaining
repository suite had no final verdict. Domain retains sixty minutes and durable
forty; selected tests, assertions, profiles and concurrency are unchanged. Extra
time permits completion and does not make the cancelled run green.

Independent unit suites finish after one fails, so a fixture failure cannot cancel
the producer of the real control-plane process tests. Process qualification can
consume its same-run, revision-verified artifacts after an unrelated suite fails;
missing artifacts remain a hard failure. Both exact process cases and every unit
suite still gate the aggregate result. A compiled process executable is inventoried
and exported even if an ordinary test in its producer fails; a missing or invalid
executable fails inventory, and only a successful inventory is uploaded. This
uses the original Cargo invocation and leaves the unit failure red. Explicit
cancellation stops qualification.
The [workflow policy tests](../../.github/scripts/ci/test_policy.py) preserve those
failure and cancellation boundaries.
