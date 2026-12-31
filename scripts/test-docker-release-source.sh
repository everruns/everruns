#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 - <<'PY'
import importlib.util
import json
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("source", "scripts/docker-release-source.py")
source = importlib.util.module_from_spec(spec)
spec.loader.exec_module(source)
MAIN, RELEASE, PR = "a" * 40, "b" * 40, "c" * 40

class ReleaseSourceTests(unittest.TestCase):
    def env(self, **changes):
        return dict(EVENT_NAME="workflow_dispatch", GIT_REF="refs/heads/main",
                    REF_NAME="main", INPUT_TAG="v0.46.0", COMMIT_SHA=MAIN,
                    PR_HEAD_SHA=PR, GITHUB_REPOSITORY="everruns/everruns", **changes)

    def run_api(self, latest="v0.46.0", draft=False, version="0.46.0", published="today"):
        def run(*args):
            if args[0] == "gh":
                return json.dumps(dict(tag_name=latest if args[-1].endswith("/latest") else "v0.46.0",
                                       draft=draft, published_at=published))
            if args[1] == "fetch":
                return ""
            if args[1] == "rev-parse":
                return RELEASE
            return f'[workspace.package]\nversion = "{version}"'
        return run

    def test_recovery_uses_tag_commit_not_workflow_main(self):
        result = source.resolve(self.env(), self.run_api())
        self.assertEqual((result["ref"], result["sha"], result["tag"]), (RELEASE, RELEASE, "v0.46.0"))
        self.assertEqual(result["is_latest"], "true")

    def test_older_release_does_not_overwrite_latest(self):
        self.assertEqual(source.resolve(self.env(), self.run_api(latest="v0.47.0"))["is_latest"], "false")

    def test_unpublished_and_misversioned_release_rejected(self):
        for options in (dict(draft=True), dict(published=None), dict(version="0.47.0")):
            with self.subTest(options=options), self.assertRaises(ValueError):
                source.resolve(self.env(), self.run_api(**options))

    def test_untrusted_refs_mismatched_tags_and_injection_rejected_before_fetch(self):
        for changes in (dict(GIT_REF="refs/heads/feature", REF_NAME="feature"),
                        dict(GIT_REF="refs/tags/v0.45.0", REF_NAME="v0.45.0"),
                        dict(INPUT_TAG="v0.46.0;$(echo injected)"), dict(INPUT_TAG="../main"),
                        dict(INPUT_TAG="v0.46.0\nsha=evil"), dict(INPUT_TAG="main")):
            env = self.env()
            env.update(changes)
            def no_network(*args):
                self.fail("invalid release reached network/git")
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                source.resolve(env, no_network)

    def test_matching_tag_dispatch_and_push_still_publish(self):
        for event in ("push", "workflow_dispatch"):
            env = self.env()
            env.update(EVENT_NAME=event, GIT_REF="refs/tags/v0.46.0", REF_NAME="v0.46.0", COMMIT_SHA=RELEASE)
            result = source.resolve(env)
            self.assertEqual((result["ref"], result["is_release"], result["is_latest"]), (RELEASE, "true", "true"))
            self.assertEqual(json.loads(result["arches"]), ["amd64", "arm64"])

    def test_main_snapshot_publishes_sha_tags_only(self):
        def no_network(*args):
            self.fail("snapshot reached network/git")
        env = self.env()
        env["INPUT_TAG"] = ""
        result = source.resolve(env, no_network)
        self.assertEqual((result["ref"], result["sha"], result["sha_short"], result["tag"]),
                         (MAIN, MAIN, MAIN[:7], ""))
        self.assertEqual((result["is_release"], result["is_latest"]), ("false", "false"))
        self.assertEqual(json.loads(result["arches"]), ["amd64", "arm64"])

    def test_snapshot_may_ask_for_amd64_only_and_a_release_may_not(self):
        env = self.env()
        env.update(INPUT_TAG="", INPUT_AMD64_ONLY="true")
        result = source.resolve(env)
        self.assertEqual((result["platforms"], json.loads(result["arches"])), ("linux/amd64", ["amd64"]))
        env = self.env()
        env.update(EVENT_NAME="push", GIT_REF="refs/tags/v0.46.0", REF_NAME="v0.46.0",
                   COMMIT_SHA=RELEASE, INPUT_AMD64_ONLY="true")
        self.assertEqual(json.loads(source.resolve(env)["arches"]), ["amd64", "arm64"])

    def test_stock_only_is_an_amd64_main_snapshot(self):
        env = self.env()
        env.update(INPUT_TAG="", INPUT_STOCK_ONLY="true")
        result = source.resolve(env)
        self.assertEqual(result["stock_only"], "true")
        self.assertEqual(result["platforms"], "linux/amd64")
        self.assertEqual(json.loads(result["groups"]), ["server", "guest"])
        self.assertEqual((result["is_release"], result["is_latest"]), ("false", "false"))

    def test_stock_cannot_replace_release_or_pr(self):
        for changes in (dict(INPUT_TAG="v0.46.0"), dict(INPUT_TAG="", GIT_REF="refs/heads/feature"),
                        dict(INPUT_TAG="", EVENT_NAME="pull_request")):
            env = self.env()
            env.update(INPUT_STOCK_ONLY="true", **changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                source.resolve(env)

    def test_non_stock_keeps_all_binary_groups(self):
        env = self.env()
        env.update(INPUT_TAG="")
        result = source.resolve(env)
        self.assertEqual(json.loads(result["groups"]), ["server", "guest", "shard"])
        self.assertEqual(result["stock_only"], "false")

    def test_snapshot_from_other_branch_rejected(self):
        for ref in ("refs/heads/feature", "refs/tags/v0.46.0"):
            env = self.env()
            env.update(INPUT_TAG="", GIT_REF=ref, REF_NAME=ref.rsplit("/", 1)[-1])
            with self.subTest(ref=ref), self.assertRaises(ValueError):
                source.resolve(env)

    def test_pr_retains_merge_checkout_and_head_sha_tags(self):
        env = self.env()
        env.update(EVENT_NAME="pull_request", GIT_REF="refs/pull/1/merge")
        result = source.resolve(env)
        self.assertEqual((result["ref"], result["sha"], result["tag"], result["is_latest"], result["platforms"]),
                         (MAIN, PR, "", "false", "linux/amd64"))
        self.assertEqual(json.loads(result["arches"]), ["amd64"])

if not unittest.main(exit=False).result.wasSuccessful():
    raise SystemExit(1)
PY

# The release binaries compile in the workflow's rust container; keep it on the
# same image Dependabot maintains in Dockerfile.unified.
python3 - <<'PY'
import re
from pathlib import Path

dockerfile = re.search(r"^FROM --platform=\$BUILDPLATFORM (rust:\S+) AS builder-base$",
                       Path("docker/Dockerfile.unified").read_text(), re.M).group(1)
for name in ("docker-publish.yml", "sandbox-images.yml"):
    workflow = re.search(r"^      image: (rust:\S+)$",
                         Path(f".github/workflows/{name}").read_text(), re.M).group(1)
    if dockerfile != workflow:
        raise SystemExit(f"{name} builds with {workflow}, Dockerfile.unified with {dockerfile}")
print(f"release binaries, the sandbox guest and Dockerfile.unified share {dockerfile}")
PY

# Exercise the actual reuse step against the Docker CLI boundary without
# downloading an image or using registry credentials.
python3 - <<'PYTEST'
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap

workflow = Path(".github/workflows/docker-publish.yml").read_text()
step = workflow.split("- name: Reuse exact stock image if published", 1)[1]
body = textwrap.dedent(step.split("        run: |\n", 1)[1].split("\n\n  #", 1)[0])
sha = "a" * 40
digest = "sha256:" + "b" * 64
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    docker = root / "docker"
    docker.write_text('''#!/usr/bin/env bash
set -eu
if [ "$1" = pull ]; then
  case "$CASE" in
    absent) echo "manifest unknown" >&2; exit 1 ;;
    absent_resolve) printf 'Error response from daemon: failed to resolve reference "%s": %s: not found\n' "$4" "$4" >&2; exit 1 ;;
    other_absent) printf 'Error response from daemon: failed to resolve reference "%s-other": %s-other: not found\n' "$4" "$4" >&2; exit 1 ;;
    denied) echo "denied: requested access to the resource is denied" >&2; exit 1 ;;
    unauthorized) echo "unauthorized: authentication required" >&2; exit 1 ;;
    rate_limited) echo "toomanyrequests: retry later" >&2; exit 1 ;;
    tls_failure) echo "tls: certificate verification failed" >&2; exit 1 ;;
    outage) echo "network unavailable" >&2; exit 1 ;;
    *) exit 0 ;;
  esac
fi
case "$*" in
  *Config.Labels*) if [ "$CASE" = mismatch ]; then echo bogus; else echo "$SHA"; fi ;;
  *RepoDigests*) if [ "$CASE" = malformed ]; then echo bogus; else echo "ghcr.io/everruns/everruns@$DIGEST"; fi ;;
  *) exit 2 ;;
esac
''')
    docker.chmod(0o755)
    for case, success, reuse in (("exists", True, True), ("absent", True, False),
                                 ("absent_resolve", True, False), ("other_absent", False, False),
                                 ("denied", False, False), ("unauthorized", False, False),
                                 ("rate_limited", False, False), ("tls_failure", False, False),
                                 ("outage", False, False), ("mismatch", False, False),
                                 ("malformed", False, False)):
        output = root / "output"
        summary = root / "summary"
        output.write_text("")
        summary.write_text("")
        env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", SHA=sha,
                   DIGEST=digest, CASE=case, IMAGE_BASE="ghcr.io/everruns",
                   RUNNER_TEMP=tmp, GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))
        result = subprocess.run(["bash", "-c", body], env=env, capture_output=True, text=True)
        assert (result.returncode == 0) == success, (case, result.stderr, result.stdout)
        assert output.read_text() == (f"digest={digest}\n" if reuse else ""), case
print("stock reuse: exact digest; both absent formats; other image/auth/rate/TLS/network errors refuse; revision/digest checks")
PYTEST

# Scheduled v2 deduplication must require a real successful suite, not a skipped
# run. Manual requests always reach image resolution.
python3 - <<'PYTEST'
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap

workflow = Path(".github/workflows/v2-workflows.yml").read_text()
part = workflow.split("- name: Resolve or build the images under test", 1)[1]
body = textwrap.dedent(part.split("        run: |\n", 1)[1].split("\n\n  workflows:", 1)[0])
sha = "a" * 40
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    for name, content in (
        ("date", "#!/bin/sh\necho 2026-12-23T00:00:00Z\n"),
        ("gh", """#!/bin/bash
case "$*" in
  *workflows/v2-workflows.yml/runs*) echo 123 ;;
  *runs/123/jobs*) echo "$PREVIOUS" ;;
  *) exit 2 ;;
esac
"""),
        ("docker", "#!/bin/sh\n[ \"$1 $2\" = 'manifest inspect' ]\n"),
    ):
        script = root / name
        script.write_text(content)
        script.chmod(0o755)
    for event, previous, reuse in (
        ("schedule", "success", True),
        ("schedule", "skipped", False),
        ("schedule", "failure", False),
        ("workflow_dispatch", "success", False),
    ):
        output, summary = root / "output", root / "summary"
        output.write_text("")
        summary.write_text("")
        env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", REPO="everruns/everruns",
                   MAIN_SHA=sha, INPUT_TAG="", EVENT_NAME=event, RUN_ID="456",
                   PREVIOUS=previous, GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))
        result = subprocess.run(["bash", "-c", body], env=env, capture_output=True, text=True)
        assert result.returncode == 0, (event, previous, result.stderr, result.stdout)
        assert output.read_text() == ("reuse=true\n" if reuse else f"reuse=false\ntag={sha}\n")
print("scheduled v2 dedup: actual completion only; skipped/failed and manual checks run")
PYTEST
