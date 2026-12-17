#!/usr/bin/env python3
"""Keep database drivers and connection constructors at their owning boundary."""

import json
from pathlib import Path
import re
import subprocess
import sys

# The `everruns` facade owns embedded SQLite construction (`everruns::sqlite`)
# for its `local` feature and the serve hosts.
# `everruns-server-core` holds the server's storage below the HTTP API.
OWNERS = {"everruns-server", "everruns-server-core", "everruns-durable", "everruns"}
TRACE_STORE_ROOT = Path(__file__).resolve().parents[2] / "crates/trace-store"
CUSTOM_DATA_EXAMPLE_ROOT = Path(__file__).resolve().parents[2] / "examples/custom-data-agent"


def custom_data_example(package):
    # This application owns a private tool database, never CP persistence.
    # Require both identity and location so a library cannot borrow the exception.
    return (
        package["name"] == "everruns-custom-data-agent"
        and Path(package.get("manifest_path", "")).resolve()
        == (CUSTOM_DATA_EXAMPLE_ROOT / "Cargo.toml").resolve()
    )


def trace_companion(package):
    # Unpublished operator companion owns its metastore and canonical log reads;
    # this grants no persistence edge to runtime/library or worker crates.
    return (
        package["name"] == "everruns-trace-store"
        and Path(package.get("manifest_path", "")).resolve()
        == (TRACE_STORE_ROOT / "Cargo.toml").resolve()
    )


DRIVERS = {
    "sqlx", "rusqlite", "diesel", "postgres", "tokio-postgres", "mysql",
    "mysql_async", "mongodb", "libsql", "duckdb", "sea-orm", "surrealdb",
}
CONNECTION_TYPES = {
    "PgPool", "PgPoolOptions", "PostgresPool", "PgConnection",
    "SqlitePool", "SqlitePoolOptions", "SqliteConnection",
    "MySqlPool", "MySqlPoolOptions", "Connection", "QueryConnection",
}


def connection_constructor_pattern(text):
    # Reexported query handles retain their driver type identity. Follow local
    # import/type aliases so a callback type cannot hide an owning constructor.
    names = set(CONNECTION_TYPES)
    imports = re.findall(r"\b([A-Za-z_]\w*)\s+as\s+([A-Za-z_]\w*)", text)
    aliases = re.findall(r"\btype\s+([A-Za-z_]\w*)(?:\s*<[^=;]*>)?\s*=\s*([^;]+);", text)
    while True:
        before = len(names)
        for original, alias in imports:
            if original in names:
                names.add(alias)
        for alias, target in aliases:
            base = target.split("<", 1)[0].strip().split("::")[-1].strip()
            if base in names:
                names.add(alias)
        if len(names) == before:
            break
    return re.compile(
        r"\b(?:" + "|".join(re.escape(name) for name in sorted(names)) + r")"
        r"(?:\s*::\s*<[^;()]*>)?\s*::\s*"
        r"(?:connect(?:_[A-Za-z0-9_]+)?|open(?:_[A-Za-z0-9_]+)?|new)\s*\("
    )


RAW_SQLX_CONNECTION = re.compile(
    r"\b(?:PgPool(?:Options)?|PgConnection|PgConnectOptions|"
    r"SqlitePool(?:Options)?|SqliteConnection|SqliteConnectOptions|"
    r"MySqlPool(?:Options)?|MySqlConnection|MySqlConnectOptions)\b|"
    r"\bsqlx\s*::\s*(?:Pool|pool\s*::\s*PoolOptions|Connection|ConnectOptions)\b|"
    r"\bsqlx\s*::\s*\{[^}]*\b(?:Pool|PoolOptions|Connection|ConnectOptions)\b",
    re.DOTALL,
)


def dependency_violations(packages):
    violations = []
    for package in packages:
        if package["name"] in OWNERS:
            continue
        for dependency in package["dependencies"]:
            if dependency["name"] not in DRIVERS or dependency["kind"] == "dev":
                continue
            if (
                custom_data_example(package)
                and dependency["name"] == "rusqlite"
                and dependency["kind"] is None
                and not dependency["optional"]
                and dependency.get("rename") in (None, "rusqlite")
            ):
                continue
            if (
                trace_companion(package)
                and dependency["name"] == "sqlx"
                and dependency["kind"] is None
                and not dependency["optional"]
                and dependency.get("rename") in (None, "sqlx")
            ):
                continue
            # TypedId owns its optional PostgreSQL codecs (the orphan rule).
            # This exception grants no connection ownership; source is checked below.
            if (
                package["name"] == "everruns-contracts"
                and dependency["name"] == "sqlx"
                and dependency["kind"] is None
                and dependency["optional"]
                and dependency.get("rename") in (None, "sqlx")
            ):
                continue
            violations.append(
                f'{package["name"]}: {dependency["kind"] or "normal"} database driver '
                f'{dependency["name"]} (alias={dependency.get("rename") or dependency["name"]})'
            )
    return violations


def constructor_violations(packages):
    violations = []
    for package in packages:
        if package["name"] in OWNERS or custom_data_example(package) or trace_companion(package):
            continue
        root = Path(package["manifest_path"]).parent / "src"
        for source in root.rglob("*.rs"):
            text = "\n".join(
                "" if line.lstrip().startswith("//") else line
                for line in source.read_text().splitlines()
            )
            for match in connection_constructor_pattern(text).finditer(text):
                line_number = text.count("\n", 0, match.start()) + 1
                violations.append(f"{source}:{line_number}: raw database connection constructor")
            # The optional codec edge must not let contracts import a pool
            # under an alias and then hide its constructor behind that name.
            if package["name"] == "everruns-contracts":
                for match in RAW_SQLX_CONNECTION.finditer(text):
                    line_number = text.count("\n", 0, match.start()) + 1
                    violations.append(f"{source}:{line_number}: database connection type outside owner")
    return violations


def main():
    result = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        text=True, capture_output=True,
    )
    if result.returncode:
        print("Database guard could not run: cargo metadata failed.", file=sys.stderr)
        print(result.stderr, file=sys.stderr)
        return 2
    metadata = json.loads(result.stdout)
    members = set(metadata["workspace_members"])
    packages = [package for package in metadata["packages"] if package["id"] in members]
    violations = dependency_violations(packages) + constructor_violations(packages)
    if violations:
        print("\n".join(violations), file=sys.stderr)
        print("Database drivers and connections belong to platform owners; the trace companion owns its SQLx metastore/log reader and the private data-agent example owns only its tool database.", file=sys.stderr)
        return 1
    print("Database driver isolation guard passed: platform owners and the private tool example are scoped; contracts codecs remain optional.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
