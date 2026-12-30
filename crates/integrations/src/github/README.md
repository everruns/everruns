# everruns-integrations

This integration is shipped as the `github` module of `everruns-integrations` Enable it with `features = ["github"]` in Cargo.

> GitHub pull request tools and agent blueprints for Everruns.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/everruns/everruns/blob/main/LICENSE)

`everruns-integrations` registers three capabilities through the Everruns
integration plugin system:

- `github`: host-facing tools for one pull request at a time (read it, read its
  size-capped diff, review it with inline comments, keep one managed comment on
  it up to date) and for filing deduplicated findings as issues. This is what a
  pull request reviewer or a scheduled security scanner uses.
- `github_scout`: blueprint-only. It contributes the `github_scout` blueprint, a
  read-only repository-exploration scout whose private tools run only inside
  blueprint-backed child sessions.
- `repositories`: the set of repositories a session works on, checked out side
  by side in the session's sandbox, with one work branch per session and no
  GitHub credential kept in the sandbox.

Part of the [Everruns](https://everruns.com) ecosystem, the durable agentic
harness engine for building unstoppable agents. It registers with
[`everruns-contracts`](https://crates.io/crates/everruns-contracts) through the Everruns
integration plugin system.

## Quick Example

```rust
use everruns_contracts::runtime::capabilities::Capability;
use everruns_integrations::github::{GitHubCapability, GitHubScoutCapability};

assert_eq!(GitHubCapability.id(), "github");
assert_eq!(GitHubCapability.tools().len(), 5);
assert_eq!(GitHubScoutCapability.id(), "github_scout");
```

## What It Provides

### The `github` Capability

- `get_github_pull_request`: title, description, author, state, branches,
  size, and up to 100 changed files.
- `get_github_pull_request_diff`: the unified diff, cut to a byte budget
  (default 60,000, at most 200,000) with a `truncated` flag.
- `upsert_github_comment`: posts a comment, or edits the one this tool posted
  earlier under the same hidden marker, so an agent run on every push keeps a
  single summary comment current.

- `submit_github_pull_request_review`: one review (`COMMENT` or
  `REQUEST_CHANGES`, never approve) with inline comments. Comments the agent
  already posted on the pull request (same finding key) are skipped, comments
  on lines outside the diff move into the review body, and a second review of
  the same head commit is a no-op.
- `upsert_github_issue`: files a finding as an issue keyed by a fingerprint.
  An open issue for the same fingerprint is updated, a closed one is left
  closed.
- `create_github_pull_request` (unless `allow_pull_requests` is `false`): opens a
  draft pull request from a branch already pushed to the same repository.

Capability config (`GitHubConfig`). On runs without asking, off removes the
tools, and left out a person is asked first:

- `allow_pull_requests`: `create_github_pull_request`.
- `allow_merge`: `mark_github_pull_request_ready`,
  `merge_github_pull_request` and `merge_github_branch`. The last lands a pushed
  branch where the repository has pull requests turned off on GitHub.
- `private_issues_only`: `upsert_github_issue` refuses public repositories.

All of them authenticate as the session's `github` connection. For an agent with
its own GitHub App, that is the App's installation, so comments appear as the
agent's bot.

### The `github_scout` Blueprint

A read-only scout agent for repository exploration:

- Searches code across GitHub repositories.
- Reads UTF-8 files by repository, path, and optional ref.
- Searches issues and pull requests with GitHub search qualifiers.
- Resolves credentials from the existing `github` user connection.
- Returns `connection_required` when no GitHub connection is available.
- Depends on the built-in `subagents` capability, so hosts that enable
  `github_scout` also get `spawn_agent` with `target.type: "subagent"`.
  Monitoring and steering use the generic `session_tasks` tools
  (`list_tasks`, `get_task`, `message_task`, `cancel_task`).

### The `repositories` Capability

Several GitHub repositories in one sandbox:

- `repo_status` checks out the listed repositories at `/workspace/<name>` and
  reports each one's branch, uncommitted files and unpushed commits.
- `repo_add` brings in another repository, within the `add_repositories`
  setting.
- `repo_sync` fetches a branch; `repo_push` pushes the session's work branch of
  a writable repository.
- Every clone, fetch and push gets its own short-lived installation token for
  that one git command. Access is the capability's config, never the state of
  the checkout.

## Tool Privacy

The host agent sees only the blueprint, through Everruns' subagent spawning flow.
The GitHub REST tools are instantiated inside the child session and are never
added to the host tool list.

## Documentation

- [API reference (docs.rs)](https://docs.rs/everruns-integrations)
- [GitHub Scout capability](https://everruns.com/docs/capabilities/github-scout/)
- [Repositories capability](https://everruns.com/docs/capabilities/repositories/)
- [Everruns documentation](https://everruns.com/docs)

## License

Licensed under the [MIT License](https://github.com/everruns/everruns/blob/main/LICENSE).
