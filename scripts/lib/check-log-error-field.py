#!/usr/bin/env python3
"""Require error log lines to print the whole error, in a field of its own.

    error!("Failed to claim schedules: {}", e);                       # no
    error!(error = %e, "Failed to claim schedules");                  # no
    error!(error = %e.with_causes(), "Failed to claim schedules");    # yes

Two faults, one form that avoids both:

- An error rendered *into* the message makes a new log group for every distinct
  text, so one bug fans out into many issues (EVERRUNS-15 and EVERRUNS-1Q are
  one line of code, split by which error it caught that day).
- `%e` prints only the outermost message. An anyhow error with context then logs
  "create session" and drops "connection refused" underneath.

`with_causes()` comes from `everruns_contracts::error_causes` (`everruns-durable`
has its own copy) and strips credentials. Database sites should prefer
`everruns_core::log_database_failure`, so a shared incident is one group
(EVE-1071).

The check reads logging macros in `crates/`, tests left out, and knows an error
by its variable name. There is no allowlist: every site was converted when the
rule was introduced.

Usage: check-log-error-field.py [ROOT]
Used by scripts/lib/pre-push.sh and the `log-error-field` CI job.
"""

import re
import subprocess
import sys
from pathlib import Path

NOT_CHECKED = re.compile(r"/tests?/|tests?\.rs$|/benches/|/examples/|testkit|test-support|llmsim")
MACRO = re.compile(r"\b(?:trace|debug|info|warn|error|report_repeated_failure)!\s*[({]")
ERROR = r"(?:\w+\.)*(?:e|err|error|inner|cause|\w+_err|\w+_error)"
# `?x.error` and `%x.on_error` name data, not an error that was caught.
FIELD = re.compile(r"(?:%\s*&?|\?\s*&?(?!\w+\.))(?!(?:\w+\.)*on_error\b)(" + ERROR + r")(?:\.to_string\(\))?(?=\s*[,)}\n])")
CAPTURE = re.compile(r"(?<!\{)\{(" + ERROR + r")(?::[^}]*)?\}")
POSITIONAL = re.compile(r'\{\}[^"]*",[^"]*\b(' + ERROR + r')\s*,?\s*$')


def macro_body(source, start):
    """The text between the delimiters that open at `start`."""
    depth, quoted, i = 0, False, start
    while i < len(source):
        char = source[i]
        if quoted:
            if char == "\\":
                i += 1
            elif char == '"':
                quoted = False
        elif char == '"':
            quoted = True
        elif char in "([{":
            depth += 1
        elif char in ")]}":
            depth -= 1
            if depth == 0:
                break
        i += 1
    return source[start + 1 : i]


def strings(body):
    return re.findall(r'"((?:[^"\\]|\\.)*)"', body)


def problems(source):
    for macro in MACRO.finditer(source):
        line_start = source.rfind("\n", 0, macro.start()) + 1
        if "//" in source[line_start : macro.start()]:
            continue
        body = macro_body(source, macro.end() - 1)
        line = source.count("\n", 0, macro.start()) + 1
        # Fields are looked for outside string literals.
        fields = re.sub(r'"(?:[^"\\]|\\.)*"', '""', body)
        if found := FIELD.search(fields):
            yield line, f"`{found[1]}` is logged without its causes"
        elif found := next(filter(None, map(CAPTURE.search, strings(body))), None):
            yield line, f"`{found[1]}` is written into the message"
        elif found := POSITIONAL.search(body):
            yield line, f"`{found[1]}` is written into the message"


def main():
    root = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parents[2])
    listed = subprocess.run(
        ["git", "ls-files", "-z", "crates/*.rs"], cwd=root, check=True, capture_output=True, text=True
    ).stdout.split("\0")
    files = [name for name in listed if name and not NOT_CHECKED.search(name)]
    found = 0
    for name in files:
        path = root / name
        # A file deleted in the working tree stays listed until that is staged.
        if not path.is_file():
            continue
        for line, problem in problems(path.read_text(encoding="utf-8")):
            print(f"  - {name}:{line}: {problem}")
            found += 1
    if found:
        print('Write it as a field instead: error = %e.with_causes(), "Static message"')
        print("(use everruns_contracts::error_causes::WithCauses as _;)")
        print("Log error-field guard failed.")
        return 1
    print(f"Log error-field guard passed: {len(files)} files.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
