#!/usr/bin/env bash
# Guard ci.yml against inheriting the 360-minute GitHub Actions default timeout.
#
# A job with no `timeout-minutes` does not fail when a package mirror stalls — it
# squats for six hours, and because ci.yml jobs are required checks, every open PR
# sits at mergeable_state=blocked for that whole window with no signal telling
# "installing" apart from "wedged" (EVE-921). An explicit ceiling turns a wedge
# into a legible red in minutes.
#
# Two rules:
#   1. every job binds a timeout-minutes, at or below CEILING_MINUTES;
#   2. every step that shells out to apt binds its own, so the failure names the
#      install rather than the whole job.

set -euo pipefail

python3 - <<'PY'
from pathlib import Path

import yaml

# Generous relative to observed runtimes. Most ci.yml jobs finish in under 7 minutes,
# but the ones that compile Rust or download browsers have a cache-miss cliff — ui-e2e
# has been measured at 16m on a cold Playwright cache — so their ceilings are sized
# off the cold path. A job that trips this ceiling is wedged, not slow.
CI_CEILING_MINUTES = 45
# Non-ci workflows include multi-arch image builds and soak/workflow runs (up to 200m),
# still well below GitHub Actions' 360m default.
OTHER_CEILING_MINUTES = 240

# Commands that reach a package mirror and can hang rather than fail.
APT_MARKERS = ("apt-get", "apt install", "--with-deps")

errors = []
ci_job_count = 0
other_job_count = 0

for path in sorted(Path(".github/workflows").glob("*.yml")):
    doc = yaml.safe_load(path.read_text())
    if not isinstance(doc, dict):
        continue
    jobs = doc.get("jobs") or {}
    is_ci = path.name == "ci.yml"
    ceiling = CI_CEILING_MINUTES if is_ci else OTHER_CEILING_MINUTES

    # Reusable workflow caller jobs (`uses:`) are not permitted by GitHub Actions
    # to set `timeout-minutes`; their callees bind timeouts on their own jobs.
    runnable_jobs = {
        name: job for name, job in jobs.items() if isinstance(job, dict) and "uses" not in job
    }
    if is_ci:
        ci_job_count = len(runnable_jobs)
    else:
        other_job_count += len(runnable_jobs)

    missing = [name for name, job in runnable_jobs.items() if "timeout-minutes" not in job]
    if missing:
        errors.append(
            f"{path}: jobs without timeout-minutes inherit the 360m default: "
            + ", ".join(sorted(missing))
        )

    excessive = [
        f"{name} ({job['timeout-minutes']}m)"
        for name, job in runnable_jobs.items()
        if isinstance(job.get("timeout-minutes"), int)
        and job["timeout-minutes"] > ceiling
    ]
    if excessive:
        errors.append(
            f"{path}: timeout-minutes above the {ceiling}m ceiling: "
            + ", ".join(sorted(excessive))
        )

    if is_ci:
        unbounded_installs = []
        for name, job in runnable_jobs.items():
            for step in job.get("steps") or []:
                run = step.get("run") or ""
                if any(marker in run for marker in APT_MARKERS):
                    if "timeout-minutes" not in step:
                        label = step.get("name") or run.strip().splitlines()[0]
                        unbounded_installs.append(f"{name}: {label}")
        if unbounded_installs:
            errors.append(
                f"{path}: package-install steps without a step-level timeout-minutes: "
                + ", ".join(sorted(unbounded_installs))
            )

    # A step ceiling at or above its job's ceiling can never fire — the job dies first,
    # which is the six-hour-shaped failure this guard exists to prevent, just smaller.
    inverted = []
    for name, job in runnable_jobs.items():
        job_timeout = job.get("timeout-minutes")
        if not isinstance(job_timeout, int):
            continue
        for step in job.get("steps") or []:
            step_timeout = step.get("timeout-minutes")
            if isinstance(step_timeout, int) and step_timeout >= job_timeout:
                label = step.get("name") or "<unnamed step>"
                inverted.append(f"{name}: '{label}' {step_timeout}m >= job {job_timeout}m")
    if inverted:
        errors.append(
            f"{path}: step timeout-minutes at or above the job's own ceiling: "
            + ", ".join(sorted(inverted))
        )

if errors:
    raise SystemExit("\n".join(errors))

print(
    f"all {ci_job_count} ci.yml jobs (<= {CI_CEILING_MINUTES}m) and "
    f"{other_job_count} jobs across other workflows (<= {OTHER_CEILING_MINUTES}m) "
    "bind explicit timeout-minutes, and every ci.yml package-install step bounds its own"
)
PY
