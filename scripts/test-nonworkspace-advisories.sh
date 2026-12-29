#!/usr/bin/env bash
# Guard the non-workspace advisory scan: discovery must be complete, and the
# License Check workflow must actually run it on the paths it protects.
#
# The scan itself needs cargo-deny and the RustSec database, so it belongs in CI.
# What this test pins down is everything that can silently rot without it: the
# discovery query, and the workflow wiring that decides when the guard runs.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
cd "$PROJECT_ROOT"

GUARD="scripts/lib/check-nonworkspace-advisories.sh"
WORKFLOW=".github/workflows/licenses.yml"

failures=0
fail() {
  echo "FAIL: $1" >&2
  failures=$((failures + 1))
}

[ -x "$GUARD" ] || fail "$GUARD must be executable"

mapfile -t discovered < <(bash "$GUARD" --list)

# Discovery must not silently collapse to nothing — an empty list would make the
# guard pass while scanning zero lockfiles, which is the bug it exists to prevent.
if [ "${#discovered[@]}" -eq 0 ]; then
  fail "discovery returned no crates; the guard would scan nothing"
fi

# Cross-check discovery against git directly. Any committed Cargo.lock other than
# the workspace lock must be discovered, so adding one cannot bypass the guard.
mapfile -t expected < <(git ls-files -- '*Cargo.lock' | grep -v '^Cargo.lock$' | xargs -r -n1 dirname)

expected_sorted="$(printf '%s\n' "${expected[@]}" | LC_ALL=C sort)"
discovered_sorted="$(printf '%s\n' "${discovered[@]}" | LC_ALL=C sort)"
if [ "$expected_sorted" != "$discovered_sorted" ]; then
  fail "discovery does not match committed lockfiles
  expected:
$expected_sorted
  discovered:
$discovered_sorted"
fi

# The workspace lock is covered by the root `cargo deny check advisories`; scanning
# it again here would double-report every workspace advisory.
for dir in "${discovered[@]}"; do
  [ "$dir" = "." ] && fail "discovery must exclude the root workspace lockfile"
  [ -f "$dir/Cargo.toml" ] || fail "$dir has a Cargo.lock but no Cargo.toml"
done

# Wiring: the workflow must actually *run* the guard. Match the run step, not any
# mention — the guard's own path also appears in the `paths:` filters, so a plain
# substring search stays green even after the step is deleted.
grep -qE "^[[:space:]]*run:[[:space:]]*$GUARD[[:space:]]*$" "$WORKFLOW" ||
  fail "$WORKFLOW must have a 'run: $GUARD' step"

# The scope check must run in the advisory workflow too: the general shell-test
# job can be skipped for a lockfile-only or toolchain-only change.
grep -qE '^[[:space:]]*run:[[:space:]]*bash scripts/test-nonworkspace-advisories\.sh[[:space:]]*$' "$WORKFLOW" ||
  fail "$WORKFLOW must run the advisory exception scope check"

# Path filters must cover every discovered lockfile, or a lockfile-only change
# lands without the guard ever running.
paths_block="$(awk '/^on:/{on=1} on && /^jobs:/{exit} on{print}' "$WORKFLOW")"
for dir in "${discovered[@]}"; do
  lock="$dir/Cargo.lock"
  covered=0
  while IFS= read -r pattern; do
    # shellcheck disable=SC2053 # glob match against the workflow pattern is intended
    if [[ "$lock" == $pattern ]]; then
      covered=1
      break
    fi
  done < <(printf '%s\n' "$paths_block" | sed -n "s/^[[:space:]]*-[[:space:]]*'\(.*\)'[[:space:]]*$/\1/p")

  [ "$covered" -eq 1 ] || fail "$WORKFLOW paths filters do not cover $lock"
done

for input in rust-toolchain.toml clippy.toml scripts/test-nonworkspace-advisories.sh; do
  grep -qF -- "- '$input'" <<< "$paths_block" ||
    fail "$WORKFLOW paths filters do not cover $input"
done

# cargo-deny ignores advisory IDs across versions. Keep the legacy stable-only
# exception from masking an unfixed 5.x dependency in any committed lockfile.
python3 - <<'PY' || fail "Curve25519 advisory exception escaped its supported scope"
import pathlib
import re
import subprocess
import tomllib

root = pathlib.Path.cwd()
policy = tomllib.loads((root / "deny.toml").read_text())
ignored = {
    item if isinstance(item, str) else item["id"]
    for item in policy["advisories"]["ignore"]
}
if "RUSTSEC-2026-0620" in ignored:
    channel = tomllib.loads((root / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        raise SystemExit("The legacy Curve25519 exception requires a pinned stable production toolchain")
    unsafe = []
    locks = subprocess.check_output(["git", "ls-files", "--", "*Cargo.lock"], text=True).splitlines()
    for lock in locks:
        packages = tomllib.loads((root / lock).read_text())["package"]
        for package in packages:
            if package["name"] != "curve25519-dalek":
                continue
            version = package["version"]
            if version == "4.1.3":
                continue  # Nightly-only AVX-512 backend; no upstream 4.x fix.
            release = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:\+.*)?", version)
            if not release or tuple(map(int, release.groups())) < (5, 1, 0):
                unsafe.append(f"{lock}: curve25519-dalek {version}")
    if unsafe:
        raise SystemExit("Unfixed Curve25519 versions masked by the legacy exception:\n" + "\n".join(unsafe))
PY

# eventsource-stream panics on bytes a server controls. The exception holds only
# while event_stream_bytes.rs builds every parser, so a new user of the crate, or
# a copy of it that advisories cannot match, needs a review first.
python3 - <<'PY' || fail "eventsource-stream advisory exception escaped its supported scope"
import pathlib
import subprocess
import tomllib

def load(path):
    return tomllib.loads(pathlib.Path(path).read_text())

def files(pattern):
    return subprocess.check_output(["git", "ls-files", "--", pattern], text=True).splitlines()

ignored = {
    item if isinstance(item, str) else item["id"]
    for item in load("deny.toml")["advisories"]["ignore"]
}
if "RUSTSEC-2026-0733" in ignored:
    errors = []
    banned = {
        item if isinstance(item, str) else item["path"]
        for item in load("clippy.toml")["disallowed-methods"]
    }
    for path in ("eventsource_stream::Eventsource::eventsource", "eventsource_stream::EventStream::new"):
        if path not in banned:
            errors.append(f"clippy.toml must disallow {path}")

    # everruns-sdk builds its own parser; the manifest check below bounds it.
    users = {"everruns-contracts", "everruns-cli", "everruns-drivers", "everruns-sdk"}
    registry = "registry+https://github.com/rust-lang/crates.io-index"
    for lock in files("*Cargo.lock"):
        for package in load(lock)["package"]:
            name, version = package["name"], package["version"]
            if name == "eventsource-stream" and (version != "0.2.3" or package.get("source") != registry):
                errors.append(f"{lock}: unreviewed eventsource-stream {version} from {package.get('source', 'a path')}")
            depends = {entry.split()[0] for entry in package.get("dependencies", [])}
            if "eventsource-stream" in depends and name not in users:
                errors.append(f"{lock}: {name} is a new user of eventsource-stream")
            if "everruns-sdk" in depends and name != "everruns-server":
                errors.append(f"{lock}: {name} is a new user of everruns-sdk")

    for manifest in files("*Cargo.toml"):
        data = load(manifest)
        for scope in [data, *data.get("target", {}).values()]:
            for kind in ("dependencies", "build-dependencies"):
                for name, spec in scope.get(kind, {}).items():
                    package = spec.get("package", name) if isinstance(spec, dict) else name
                    if package == "everruns-sdk":
                        errors.append(f"{manifest}: everruns-sdk may only be a dev-dependency")
    if errors:
        raise SystemExit("\n".join(errors))
PY

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed" >&2
  exit 1
fi

echo "OK: ${#discovered[@]} non-workspace lockfile(s) discovered and covered by $WORKFLOW"
