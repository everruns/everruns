---
title: File System
description: Read, write, search, and manage files in an isolated per-session workspace, with glob, grep, and directory operations.
appliesTo: [framework, platform]
---

| | |
|---|---|
| **ID** | `session_file_system` |
| **Category** | File Operations |
| **Features** | `file_system` (enables the Files tab) |
| **Dependencies** | None |

Provides tools to access and manipulate files in the session workspace. Each session has an isolated filesystem rooted at `/workspace`. Files persist for the session duration. `read_file` and `write_file` return a `content_hash` (`sha256:...`) so agents can make freshness-checked `edit_file` calls.

## Tools

### `read_file`

Read the contents of a file. Successful responses include `content_hash`.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Absolute path (e.g., `/workspace/src/main.py`) |

### `read_many_files`

Read 2-10 independent files in one ordered call. Only batch paths known before the call; if one file reveals another path, read it in a later call. Results keep per-file success or error details. Images return metadata only; read them individually with `read_file`.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `paths` | array | yes | Ordered list of 2-10 absolute paths |
| `offset` | integer | no | Starting line applied to every file (0-indexed, default 0) |
| `limit` | integer | no | Max lines per file |

### `write_file`

Create a file, or replace one the agent has read. Parent directories are created automatically. Successful responses include `content_hash`, and `created` says whether the file is new.

Replacing a file that has content requires `expected_hash`. Without it, or when the file changed since that hash was taken, the call fails and writes nothing. New files, empty files and an identical repeat of a write need no hash.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Absolute path |
| `content` | string | yes | File content |
| `encoding` | string | no | `text` (default) or `base64` |
| `expected_hash` | string | to replace a file | The file's current `content_hash` from `read_file` or the last `write_file` |

### `edit_file`

Apply one or more exact text replacements to an existing text file. This tool is text-only, requires the current `content_hash` from `read_file` or `write_file`, and uses compare-and-set semantics so concurrent writes fail cleanly instead of clobbering newer content.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Absolute path to an existing text file |
| `expected_hash` | string | yes | Current `content_hash` (`sha256:...`) |
| `edits` | array | yes | One or more `{ old_text, new_text }` replacements matched against the original file. Use a single-element array for one replacement. |

If `old_text` has no exact match, the error identifies the failed edit and may show
up to three similar lines with line numbers. These are recovery hints only: read
the file again and copy the exact text before retrying. The hint search is bounded
and may omit distant or long lines. A substantial, unique whole-line `new_text`
match may suggest that this edit was already applied, but does not establish its
intended location or completion of other edits. Failed batches write nothing.

Legacy top-level `old_text`/`new_text` are still accepted for backward compatibility, they are folded into `edits[]`, but new callers should always use `edits[]`.

### `list_directory`

List files and directories at a given path.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Directory path |

### `grep_files`

Search file contents with regex patterns.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `pattern` | string | yes | Regex pattern |
| `path` | string | no | Directory to search (default: `/workspace`) |

### `glob`

List files recursively under `/workspace` whose relative paths match a glob.
Results are sorted and bounded.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `pattern` | string | yes | Glob relative to `/workspace` |
| `limit` | integer | no | Maximum matches, from 1 to 1000 (default: 200) |

### `grep`

Search UTF-8 files recursively under `/workspace` with a Rust regular
expression. This is the provider-neutral search name used by managed
Environments; `grep_files` remains available for existing file-system agents.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `pattern` | string | yes | Rust regular expression |
| `glob` | string | no | Restrict searched files with a glob |
| `offset` | integer | no | Skip this many matches (default: 0) |
| `limit` | integer | no | Maximum matches, from 1 to 1000 (default: 200) |

### `delete_file`

Delete a file or directory.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Path to delete |

### `stat_file`

Get file metadata (size, type, timestamps).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `path` | string | yes | Path to stat |

## `edit_file` request example

```json
{
  "path": "/workspace/app.py",
  "expected_hash": "sha256:1c4d...",
  "edits": [
    {
      "old_text": "return 'Hello, World!'",
      "new_text": "return 'Hello from Everruns!'"
    }
  ]
}
```

## Notes

- All paths must be under `/workspace`
- Files are session-scoped, no cross-session access
- Parent directories are auto-created on write
- `edit_file` only works on text files and rejects binary/base64 content
- `edit_file` applies all replacements against the original file content and rejects ambiguous or overlapping matches
- `edit_file` preserves the file's existing BOM and newline style (`LF`, `CRLF`, or `CR`)
- `edit_file` returns a unified diff capped to a bounded size; oversized diffs are truncated and marked as such
- Shared filesystem with [Bashkit Shell](/capabilities/bashkit-shell/) (same `/workspace`)

## See Also

- [Bashkit Shell](/capabilities/bashkit-shell/), execute commands against these files
- [Storage](/capabilities/session-storage/), key/value and secret storage
- [Capabilities Overview](/capabilities/)
