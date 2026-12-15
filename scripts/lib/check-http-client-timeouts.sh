#!/usr/bin/env bash
# HTTP client timeout guard: production code never builds a reqwest client
# without timeouts (`reqwest::Client::new()` has none).
#
# Why (2026-12-04 hardening): an upstream that accepts the connection and
# never answers holds the calling task forever, and with it any database
# connection, lock or transaction it holds. Under load that is pool or
# thread exhaustion: an outage without a crash. Build clients with at least
# `connect_timeout` and `read_timeout` (or `timeout` for a call with a known
# length).
#
# Test code is not checked: files named `tests*.rs` or `*_tests.rs`,
# `tests/`, `examples/`, `benches/` folders, and everything after a file's
# first `#[cfg(test)]`. A fallback after a failed builder may keep
# `Client::new()` when its line says `fallback: builder failed`.
#
# Used by: the repository guards CI job.
# Exits 0 on success, 1 on violation.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$PROJECT_ROOT"

violations=0
while IFS= read -r file; do
  case "$file" in
    */tests/*|*/examples/*|*/benches/*|*tests.rs|*_tests.rs|*test_support*|*testkit*) continue ;;
  esac
  hits="$(awk '
    /^[[:space:]]*#\[cfg\(test\)\]/ { exit }
    /reqwest::Client::new\(\)/ && !/fallback: builder failed/ { printf "%s:%d: %s\n", FILENAME, FNR, $0 }
  ' "$file")"
  if [ -n "$hits" ]; then
    echo "$hits"
    violations=$((violations + 1))
  fi
done < <(git ls-files 'crates/*.rs' 'crates/**/*.rs' | sort -u)

if [ "$violations" -gt 0 ]; then
  echo "HTTP client timeout guard: $violations file(s) build reqwest::Client::new() without timeouts." >&2
  echo "Use reqwest::Client::builder().connect_timeout(..).read_timeout(..) instead." >&2
  exit 1
fi
echo "HTTP client timeout guard passed: no production reqwest::Client::new()."
