#!/usr/bin/env python3
"""Validate the repository's Open Knowledge Format (OKF) v0.2 bundle."""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import sys

RESERVED = ("index.md", "log.md")
DATE_HEADING = re.compile(r"^## \d{4}-\d{2}-\d{2}\s*$")
LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
EXTERNAL = re.compile(r"\A(?:[a-z][a-z0-9+.-]*:|//|#)")
CODE = re.compile(r"^```.*?^```|``.*?``|`[^`\n]*`", re.DOTALL | re.MULTILINE)
FENCED_CODE = re.compile(r"^```.*?^```", re.DOTALL | re.MULTILINE)
BACKTICK_REPO_PATH = re.compile(r"`((?:crates|apps)/[A-Za-z0-9_./-]+)`")
# Retired or external-repo paths intentionally cited in historical design notes.
HISTORICAL_REPO_PATHS = frozenset(
    {
        "apps/ui/design-reference.json",
        "crates/durable-engine/src/turn_driver.rs",
        "crates/funout/src/hosting.rs",
        # Removed with data plane v1 (2026-12-10); concepts keep them as the
        # record of where the v1 worker's behavior and tests lived.
        "crates/server/benches/turn_latency.rs",
        "crates/server/src/api/internal_blobs.rs",
        "crates/server/src/worker_link/grpc_service/tests/history_cache.rs",
        "crates/server/src/worker_link/grpc_service/tests/mod.rs",
        "crates/worker/src/actor_runtime/",
        "crates/worker/src/actor_runtime/tests/completion_check.rs",
        "crates/worker/src/actor_runtime/tests/credit_shortfall.rs",
        "crates/worker/src/engine_host/",
        "crates/worker/src/grpc_adapters/history_cache.rs",
        "crates/worker/src/session_task_reaper.rs",
        "crates/worker/src/task_wakeup.rs",
        "crates/worker/tests/network_reliability_test.rs",
        # Removed with the dead v1 worker_runtime batching layer (#6300);
        # the durable-execution concept keeps them as the historical record.
        "crates/server/src/worker_runtime/phase_reads/mod.rs",
        "crates/server/src/worker_runtime/turn_reads.rs",
    }
)
TEST_CASE_FILENAME = re.compile(r"^(TC\d{3})_.+\.md$")
TEST_CASE_HEADING = re.compile(r"^(TC\d{3}): ")


def strip_code(text: str) -> str:
    return CODE.sub(lambda match: "\n" * match.group(0).count("\n"), text)


def split_frontmatter(text: str) -> tuple[str | None, str]:
    if not text.startswith("---\n"):
        return None, text
    end = text.find("\n---\n", 3)
    if end == -1:
        raise ValueError("unterminated frontmatter block")
    return text[4:end], text[end + 5 :]


def parse_frontmatter(frontmatter: str) -> dict[str, object]:
    """Parse the scalar, scalar-list, and one-level-map subset used here."""
    data: dict[str, object] = {}
    key: str | None = None
    for lineno, raw in enumerate(frontmatter.splitlines(), start=2):
        line = raw.rstrip()
        if not line or line.lstrip().startswith("#"):
            continue
        if line.startswith("  "):
            if key is None:
                raise ValueError(f"line {lineno}: indented entry without a key")
            item = line.strip()
            if item.startswith("- "):
                existing = data.get(key)
                items = existing if isinstance(existing, list) else []
                data[key] = items + [item[2:].strip()]
            elif ":" in item:
                nested = data.get(key)
                if not isinstance(nested, dict):
                    nested = {}
                    data[key] = nested
                subkey, _, value = item.partition(":")
                nested[subkey.strip()] = value.strip()
            else:
                raise ValueError(f"line {lineno}: unparseable entry {item!r}")
            continue
        if ":" not in line:
            raise ValueError(f"line {lineno}: unparseable key line {line!r}")
        key, _, value = line.partition(":")
        key = key.strip()
        data[key] = value.strip()
    return data


def scalar_value(value: object) -> str | None:
    if not isinstance(value, str) or not value:
        return None
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        if value[0] == "'":
            return value[1:-1].replace("''", "'")
        return json.loads(value)
    return value


def index_targets(path: pathlib.Path) -> set[str]:
    if not path.exists():
        return set()
    _, body = split_frontmatter(path.read_text())
    return {
        target.split("#", 1)[0].rstrip("/")
        for target in LINK.findall(strip_code(body))
    }


def check_links(path: pathlib.Path, rel: str, errors: list[str]) -> None:
    _, body = split_frontmatter(path.read_text())
    for target in LINK.findall(strip_code(body)):
        if EXTERNAL.match(target):
            continue
        resolved = target.split("#", 1)[0]
        if resolved and not (path.parent / resolved).exists():
            errors.append(f"{rel}: link target does not exist: {target}")


def check_concept(path: pathlib.Path, rel: str, errors: list[str]) -> None:
    frontmatter, _ = split_frontmatter(path.read_text())
    if frontmatter is None:
        errors.append(f"{rel}: missing YAML frontmatter block")
        return
    metadata = parse_frontmatter(frontmatter)
    for field in ("type", "title", "description"):
        if not metadata.get(field):
            errors.append(f"{rel}: frontmatter must contain a non-empty '{field}'")
    if "summary" in metadata:
        errors.append(f"{rel}: 'summary' is not an OKF field; use 'description'")


def check_index(path: pathlib.Path, rel: str, is_root: bool, errors: list[str]) -> None:
    frontmatter, body = split_frontmatter(path.read_text())
    metadata = parse_frontmatter(frontmatter) if frontmatter is not None else {}
    allowed = {"okf_version"} if is_root else set()
    extra = sorted(set(metadata) - allowed)
    if extra:
        errors.append(f"{rel}: index.md has forbidden frontmatter keys: {extra}")
    if is_root and metadata.get("okf_version") not in ('"0.2"', "'0.2'", "0.2"):
        errors.append(f"{rel}: root index must declare okf_version: \"0.2\"")
    if not body.strip():
        errors.append(f"{rel}: index.md body is empty")


def check_log(path: pathlib.Path, rel: str, errors: list[str]) -> None:
    frontmatter, body = split_frontmatter(path.read_text())
    if frontmatter is not None:
        errors.append(f"{rel}: log.md may not carry frontmatter")
    headings = [line for line in body.splitlines() if line.startswith("## ")]
    if not headings:
        errors.append(f"{rel}: log.md needs a '## YYYY-MM-DD' heading")
    for heading in headings:
        if not DATE_HEADING.match(heading):
            errors.append(f"{rel}: invalid log heading: {heading!r}")


def check_test_cases(root: pathlib.Path, errors: list[str]) -> None:
    test_cases = root / "test-cases"
    if not test_cases.is_dir():
        return

    identifiers: dict[tuple[pathlib.Path, str], list[pathlib.Path]] = {}
    for path in sorted(test_cases.rglob("*.md")):
        if path.name in RESERVED:
            continue

        try:
            frontmatter, body = split_frontmatter(path.read_text())
            if frontmatter is None:
                continue
            metadata = parse_frontmatter(frontmatter)
        except ValueError:
            continue
        if scalar_value(metadata.get("type")) != "Test Case":
            continue

        rel = path.relative_to(root).as_posix()
        filename_match = TEST_CASE_FILENAME.fullmatch(path.name)
        filename_identifier: str | None = None
        if filename_match is None:
            errors.append(
                f"{rel}: test case filename must match "
                "'TC###_short_description.md'"
            )
        else:
            filename_identifier = filename_match.group(1)
            identifiers.setdefault((path.parent, filename_identifier), []).append(path)

        title = scalar_value(metadata.get("title"))
        title_match = TEST_CASE_HEADING.match(title) if title is not None else None
        if title is not None and title_match is None:
            errors.append(f"{rel}: test case title must start with 'TC###: '")
        h1 = next(
            (line[2:].strip() for line in body.splitlines() if line.startswith("# ")),
            None,
        )
        h1_match = TEST_CASE_HEADING.match(h1) if h1 is not None else None
        if h1 is None:
            errors.append(f"{rel}: test case must contain an H1 heading")
        elif h1_match is None:
            errors.append(f"{rel}: test case H1 must start with 'TC###: '")

        if title is not None and h1 is not None and title != h1:
            errors.append(f"{rel}: test case title must match its first H1")

        if filename_identifier is not None:
            if title_match is not None and title_match.group(1) != filename_identifier:
                errors.append(
                    f"{rel}: test case title identifier {title_match.group(1)} "
                    f"must match filename identifier {filename_identifier}"
                )
            if h1_match is not None and h1_match.group(1) != filename_identifier:
                errors.append(
                    f"{rel}: test case H1 identifier {h1_match.group(1)} "
                    f"must match filename identifier {filename_identifier}"
                )

    for (directory, identifier), paths in sorted(identifiers.items()):
        if len(paths) < 2:
            continue
        rel = directory.relative_to(root).as_posix()
        names = ", ".join(path.name for path in paths)
        errors.append(f"{rel}/: duplicate test case identifier {identifier}: {names}")


def check_no_crate_specs(root: pathlib.Path, errors: list[str]) -> None:
    # Design intent lives in the bundle only. A `specs/` folder inside a crate
    # is a second home that drifts from it (crates/server/specs held four
    # concepts until 2026-10-09).
    crates = root.resolve().parent / "crates"
    if not crates.is_dir():
        return
    for spec in sorted(crates.glob("**/specs/*.md")):
        if "node_modules" in spec.parts or "target" in spec.parts:
            continue
        rel = spec.relative_to(crates.parent)
        errors.append(f"{rel}: specs belong in knowledge/, not in a crate")


def check_repo_paths(
    path: pathlib.Path, rel: str, repo_root: pathlib.Path, errors: list[str]
) -> None:
    _, body = split_frontmatter(path.read_text())
    prose = FENCED_CODE.sub(lambda match: "\n" * match.group(0).count("\n"), body)
    for match in BACKTICK_REPO_PATH.finditer(prose):
        candidate = match.group(1).rstrip(".,:)")
        if (
            "..." in candidate
            or candidate in HISTORICAL_REPO_PATHS
            or (repo_root / candidate).exists()
        ):
            continue
        errors.append(f"{rel}: referenced repo path does not exist: {candidate}")


def check_bundle(root: pathlib.Path) -> tuple[list[str], dict[str, int]]:
    errors: list[str] = []
    counts = {"concepts": 0, "indexes": 0, "logs": 0}
    repo_root = root.resolve().parent
    validate_repo_paths = (repo_root / "crates").is_dir()
    check_no_crate_specs(root, errors)
    if not (root / "index.md").exists():
        errors.append("index.md: bundle root index is missing")
    check_test_cases(root, errors)

    directories = sorted(path for path in root.rglob("*") if path.is_dir()) + [root]
    for directory in directories:
        listed = index_targets(directory / "index.md")
        for child in sorted(directory.iterdir()):
            rel = child.relative_to(root).as_posix()
            if child.is_dir():
                if not (child / "index.md").exists():
                    errors.append(f"{rel}/: subdirectory has no index.md")
                if child.name not in listed:
                    errors.append(f"{rel}/: not listed in {directory.name}/index.md")
            elif child.suffix == ".md" and child.name not in RESERVED:
                if child.name not in listed:
                    index_rel = (directory / "index.md").relative_to(root).as_posix()
                    errors.append(f"{rel}: not listed in {index_rel}")

    for path in sorted(root.rglob("*.md")):
        rel = path.relative_to(root).as_posix()
        try:
            if path.name == "index.md":
                counts["indexes"] += 1
                check_index(path, rel, path.parent == root, errors)
            elif path.name == "log.md":
                counts["logs"] += 1
                check_log(path, rel, errors)
            else:
                counts["concepts"] += 1
                check_concept(path, rel, errors)
                if validate_repo_paths:
                    check_repo_paths(path, rel, repo_root, errors)
            check_links(path, rel, errors)
        except ValueError as error:
            errors.append(f"{rel}: {error}")
    return errors, counts


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", nargs="?", default="knowledge", type=pathlib.Path)
    args = parser.parse_args(argv)
    if not args.bundle.is_dir():
        print(f"error: {args.bundle} is not a directory", file=sys.stderr)
        return 2
    errors, counts = check_bundle(args.bundle)
    if errors:
        print(f"{args.bundle}: {len(errors)} OKF conformance error(s)", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        return 1
    print(
        f"{args.bundle}: OKF v0.2 conformant ({counts['concepts']} concepts, "
        f"{counts['indexes']} index files, {counts['logs']} log files)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
