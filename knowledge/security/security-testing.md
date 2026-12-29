---
type: Specification
title: "Security Testing"
description: "Security testing process (threat-model tests, fail-rs, supply chain)."
tags:
  - everruns
  - security
---
# Security Testing

How Everruns verifies the mitigations claimed in `knowledge/security/threat-model.md`. Every
`MITIGATED` threat should be backed by at least one of the layers below, and new
features that touch a trust boundary must add coverage before they ship.

## Layers

### 1. Threat-model tests

Threats carry stable `TM-<CATEGORY>-<NNN>` IDs (see `knowledge/security/threat-model.md`).
Mitigations are exercised by integration and unit tests that assert the
boundary holds, cross-org isolation, auth rejection, permission enforcement,
input validation, error sanitization, channel signature verification, and so
on. Reference the threat ID in a code comment at the mitigation point using the
format in `knowledge/security/threat-model.md`:

```rust
// THREAT[TM-XXX-NNN]: Brief description of the threat being mitigated
// Mitigation: What this code does to prevent the attack
```

Tests for these live alongside the code they protect (for example
`crates/server/tests/domain/auth_integration_test.rs`,
`crates/server/tests/domain/mcp_endpoint_test.rs`, and the channel integration tests).

### 2. Failure injection (fail-rs)

The durable execution engine uses [fail-rs](https://github.com/tikv/fail-rs)
for fault injection against persistence and resilience paths. From a security
standpoint this verifies the engine degrades safely, no task hijack,
double-completion, or stuck state, when the database fails mid-operation
(TM-DURABLE, TM-DOS). Fail points are compiled out unless the `failpoints`
feature is enabled, so there is zero runtime overhead in normal builds.

The fail-point catalog, naming convention, test patterns, and the run command
live in [`knowledge/evaluation/fail-rs-testing.md`](../evaluation/fail-rs-testing.md), this spec does not
restate them. When adding a security-relevant failure path, add the fail point
and test there and reference the threat ID it guards.

### 3. Supply chain and platform scanning

- **CodeQL**: default setup currently scans Actions, C/C++ and Python. Rust/UI
  coverage must not be inferred from a green overall check. See
  [CodeQL coverage and cadence](codeql.md) for the inactive advanced-setup
  candidate, settings prerequisite, and native/WASM limits.

- **Licenses & advisories**: `cargo deny check licenses` and
  `cargo deny check advisories` (config in `deny.toml`), enforced by
  `.github/workflows/licenses.yml` on PRs that touch Cargo or crate files. The
  advisories step gates against RustSec vulnerabilities and yanked crates
  (vulnerabilities fail except for the qualified exceptions below; unmaintained
  advisories are not yet gated).
- **Dependency updates**: handled by Dependabot (`.github/dependabot.yml`),
  which covers the `cargo`, `docker`, and `npm` ecosystems, with security alerts
  reviewed in the GitHub Security tab.
- **Curve25519 security exception**: on 2026-11-29 the maintainer approved using
  the fixed 5.1.0 release before the normal seven-day age floor for
  RUSTSEC-2026-0620. The unpatched legacy dependency is exempt only on the pinned
  stable production toolchain, where its affected AVX-512 backend is unavailable.
  [`deny.toml`](../../deny.toml) owns the exception;
  [`test-nonworkspace-advisories.sh`](../../scripts/test-nonworkspace-advisories.sh)
  checks every committed lockfile so the advisory-ID exception cannot hide an
  unfixed version elsewhere. The license/advisory workflow runs the scope check
  even for lockfile-only changes, and toolchain changes trigger that workflow.
  Remove the exception when the legacy upstream has
  a supported fix. Normal dependency updates retain the seven-day floor.
- **Event stream parser exception**: `eventsource-stream` has no release that
  fixes RUSTSEC-2026-0733, a panic on bytes a server controls. The exemption rests
  on one constructor,
  [`event_stream`](../../crates/contracts/src/event_stream_bytes.rs), that keeps
  those bytes from the affected code. Clippy rejects any other constructor call in
  the workspace, and the same scope check rejects a new dependent, another version
  or a copied source in any committed lockfile. The published `everruns-sdk` calls
  the parser directly, so it stays a dev-dependency, used by a load test against
  our own server. Remove all of it once a fixed release exists.
- **Alert visibility**: `.github/workflows/security-alerts.yml` publishes only
  aggregate code-scanning and Dependabot alert counts into a job log daily; alert
  details remain protected by the security-alert API's access control. The alert APIs are
  unreadable from a scheduled agent session, so this is how such a session sees
  them; a workflow token reaches code scanning but not Dependabot alerts, which
  still need `security_events` on the GitHub App installation (EVE-926).
  Substituting a token does not help: the agent egress proxy rewrites
  `Authorization` for `api.github.com`, so a scheduled session authenticates as
  its own App installation no matter what it sends.
- **Secret scanning**: GitHub push-protection and open-alert review.
- **CI secret scoping**: fork-PR jobs never receive repository secrets
  (TM-CI-001..005); see `knowledge/security/threat-model.md`.

## When to add coverage

| Change | Required coverage |
|--------|-------------------|
| New trust boundary or auth/permission path | Threat-model entry + test |
| New persistence or task-lifecycle path | Fail point + failure injection test |
| New external channel/integration | Signature/replay/isolation tests |
| New dependency | Passes `cargo deny`; respects release-age floor |

## Related Files

- `knowledge/security/threat-model.md`, Threat catalog and mitigation status
- `knowledge/project/maintenance.md`, Security review cadence and release readiness
- `SECURITY.md`, Vulnerability disclosure policy
- `crates/durable/tests/failure_injection_test.rs`, Fail-point tests
- `deny.toml`, License and advisory policy
- `.github/workflows/licenses.yml`, Dependency license CI
