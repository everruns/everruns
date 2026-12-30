---
title: GitHub
description: Read and review GitHub pull requests with inline comments, keep one comment per pull request up to date, and file deduplicated issues.
appliesTo: [framework, platform]
---

| | |
|---|---|
| **ID** | `github` |
| **Category** | Integrations |
| **Features** | `github` Cargo feature in Framework |
| **Dependencies** | None |

The GitHub capability gives an agent what it needs to work on one pull request:
read it, read its diff, review it with inline comments, and leave a comment it
can keep editing. It can also file findings as issues without duplicating them.
Pair it with a GitHub trigger to build a pull request reviewer, or with a
schedule trigger and a sandbox to build a security scanner. The
[PR Reviewer and Security Scanner templates](/how-to/set-up-review-and-security-agents/)
do both for you.

## Framework

Enable the `github` Cargo feature and add `everruns::github::GitHub` to an agent.
The Framework adapter accepts application-owned credentials and is read-only by
default; explicit options add write tools. It also exposes repository search and
file reads directly. See [Framework GitHub tools](/framework/github/) for its tool
selection, token providers, and runnable PR reviewer.

The following sections describe the hosted Platform capability, including its
connection identities, triggers, and managed sandbox checkout.

## Tools

| Tool | What it does |
|---|---|
| `get_github_pull_request` | Title, description, author, state, branches, size, and up to 100 changed files. |
| `get_github_pull_request_diff` | The unified diff, cut to `max_bytes` (default 60,000, at most 200,000). `truncated` says whether it was cut. |
| `github_checkout_pull_request` | Checks the pull request out into the session's [managed sandbox](/features/sandbox-templates/), or copies its files into the session files on Bashkit, private repositories included. See [Check out a pull request](#check-out-a-pull-request). |
| `upsert_github_comment` | Posts a Markdown comment, or edits the one it posted earlier with the same `marker` (default `summary`). |
| `submit_github_pull_request_review` | Submits one review (`COMMENT` or `REQUEST_CHANGES`; it cannot approve) with a summary and inline comments on changed lines. |
| `upsert_github_issue` | Files a finding as an issue keyed by a `fingerprint`; updates the open issue for the same fingerprint, leaves a closed one closed. |
| `create_github_pull_request` | Opens a pull request (draft by default) from a branch already pushed to the same repository. Asks a person first unless `allow_pull_requests` is on. |
| `mark_github_pull_request_ready` | Takes a draft pull request out of draft. Asks a person first unless `allow_merge` is on. |
| `merge_github_pull_request` | Merges a pull request that GitHub reports ready to merge. Asks a person first unless `allow_merge` is on. See [Merge a pull request](#merge-a-pull-request). |
| `merge_github_branch` | Lands a pushed branch on the default branch of a repository that has pull requests turned off. Asks a person first unless `allow_merge` is on. See [Repositories without pull requests](#repositories-without-pull-requests). |

The pull request tools take `repo` (`owner/repo`) and `number`.

### Merge a pull request

`merge_github_pull_request` takes `head_sha`, the full head commit the agent
read with `get_github_pull_request`, and merges only that commit: if someone
pushed since, the merge is refused. `method` is `squash` (default), `merge` or
`rebase`, and `commit_title` and `commit_message` set the resulting commit.

GitHub decides whether the pull request may merge. The tool merges only when
`mergeable_state` (also returned by `get_github_pull_request`) is `clean`: not
a draft, no conflicts, required reviews in, and no failing or pending check on
the head commit. Anything else is refused with the reason, and there is no
argument to override it. Set what "ready" requires with branch protection on
GitHub; the tool cannot bypass it. The agent cannot approve its own pull
request, so a required review still needs a person.

### Repositories without pull requests

GitHub lets you turn pull requests off for a repository, under
**Settings > General > Features**. An agent with `allow_merge` follows that
setting: where pull requests are on it opens and merges one, and where they are
off it lands its branch with `merge_github_branch`. There is no list of
repositories to keep in the agent's configuration.

`merge_github_branch` takes the pushed `branch` and its full `head_sha`, and
moves the default branch forward to that commit. It never forces, so it is
refused when the default branch holds a commit the branch does not. It is also
refused when the repository uses pull requests, when a check on the commit fails
or is still running, and when a branch rule on GitHub blocks it. A commit that
changes `.github/workflows/` is refused too.

Nobody reviews the change before it lands, and many repositories run CI only
after a push to the default branch. Tell the agent which checks to run first.

### Check out a pull request

`github_checkout_pull_request` fetches the pull request's head and its base
branch into `/workspace/<repo name>` (or `path`, which must stay inside
`/workspace`) and leaves the head checked out at a detached HEAD, so `bash` can
build, test and diff it:

```json
{
  "repo": "acme/app",
  "number": 42
}
```

It returns `path`, `head_sha`, `base_ref` and `base_sha`; `depth` (default 100)
sets how much history is fetched. This git checkout needs the Managed Sandbox
(`session_sandbox`) capability, for example on a Coding agent.

Without a managed sandbox, as on a Worker with no sandbox policy, the tool copies
the head's text files into the session files at the same path instead, where
`bash` (`grep`, `rg`, `find`, `cat`) and the file tools read them. That copy is
a snapshot, not a repository: there is no git history, so get the change itself
from `get_github_pull_request_diff`. Binary files and files over `max_file_kib`
(default 1024) are skipped and counted in `skipped`; `paths` limits the copy to
some files or directories, for example `["AGENTS.md", "crates/core"]`, and
leaves the rest of an earlier copy in place. The
token stays on the host, so a personal token or `GITHUB_TOKEN` session secret
works here too. The result has `"mode": "files"`.

The git checkout requires a GitHub App installation. The trusted resolver must supply
installation-mint evidence that the token covers exactly this repository,
grants only **Contents: read**, **Pull requests: read** and GitHub's implicit
**Metadata: read**, and expires within one hour. Missing evidence, personal
OAuth tokens and `GITHUB_TOKEN` session-secret fallbacks are refused before any
credential reaches the sandbox. This also fails closed with older control planes.
For personal-token workflows, use `github_get_pull_request` and
`github_get_pull_request_diff` to review on the trusted host, or connect an App
installation for checkout.

The tool hands the admitted token with
**Contents: read** and **Pull requests: read** for that one repository to a
single `git fetch` through a temporary file it removes before returning, so the
token is not in `.git/config`, in later `bash` commands, or in sandbox
checkpoints. Plain `git fetch` in `bash` therefore works only for public
repositories; call the tool again to refresh a checkout.
Concurrent code in the sandbox can read the temporary file; the enforced
repository, permission and expiry limits bound this accepted exposure.

### Reviews without repeats

Each inline comment from `submit_github_pull_request_review` starts with a
hidden `<!-- everruns:finding:<key> -->` line. Pass a short, stable `key` per
finding (such as `null-deref-parse-config`); a key the agent already posted on
the pull request is skipped, so a review after a new push only adds what is
new. A second review of the same head commit is skipped entirely, which makes
webhook redeliveries harmless. Comments on lines that are not part of the diff
would make GitHub reject the whole review, so the tool moves them into the
review summary instead.

Only comments, reviews and issues written by a bot count as the agent's own,
so a person cannot hide a finding by pasting a marker into their own comment.

## Settings

| Setting | Default | Effect |
|---|---|---|
| `acts_as` | `agent` | Whose GitHub identity the tools use: `agent`, `person`, or `person_or_agent`. See [Authentication](#authentication). |
| `allow_pull_requests` | Ask | `true` lets the agent use `create_github_pull_request` without asking, `false` takes it away, and left out it asks a person in the chat. Pushing the branch also needs the GitHub App's **Contents: write** permission. |
| `allow_merge` | Ask | The same for `mark_github_pull_request_ready`, `merge_github_pull_request` and `merge_github_branch`. Merging also needs the GitHub App's **Contents: write** permission. The agent's own App also asks for **Actions: write**, so the agent can re-run failed CI jobs on that work. Independent of `allow_pull_requests`. |
| `private_issues_only` | `false` | `upsert_github_issue` refuses public repositories, so a finding is never disclosed in a public issue. |

When the agent asks, the card names the repository, the pull request and the
account it acts with. The person can allow it once, for the chat, or, if they
can edit the agent, always for that repository. Set a limit or let a reviewer
decide with [Permissions](/capabilities/permissions/).

`upsert_github_comment` starts the comment with a hidden
`<!-- everruns:<marker> -->` line and looks for it on the next run, so an agent
that runs on every push updates one comment instead of adding a new one each
time. Use a different marker for each kind of comment.

## Authentication

The tools act on GitHub as the identity `acts_as` names; only
`person_or_agent` ever uses a second one:

- `agent` (default) uses the agent's own GitHub connection: its GitHub App when
  you connected one, so comments are posted as the agent's bot and the tools
  reach only the repositories the App is installed on. An agent that chose
  **Use the Everruns app** acts as the shared Everruns App's bot on the account
  an org admin linked. Use it for bots, and for
  anything triggered without a person.
- `person` uses the GitHub connection of the person talking to the agent. Use it
  for a personal agent. A triggered run has no person, so it gets nothing.
- `person_or_agent` uses the person's connection when they have one, otherwise
  the agent's.

When another agent starts this one, as a subagent or thread, `agent` uses the
starting agent's own GitHub App by default, so the work shows under that
agent's bot and a helper needs no App of its own. To keep the agent's own
connection whoever starts it, choose **Use this agent's own GitHub** under
**When another agent starts it** on its GitHub card, or run
`everruns agents helper-connections set --agent-id <agent> --kind github --mode own`.

Each call gets a short-lived token limited to the one repository it names and
the permissions that tool needs: the read tools ask for **Pull requests: read**,
the checkout tool for **Contents: read** and **Pull requests: read**,
the comment tool for **Issues** and **Pull requests: write**, the review tool for
**Pull requests: write**, the issue tool for **Issues: write**,
`create_github_pull_request` for **Pull requests: write** and **Contents: read**,
`mark_github_pull_request_ready` for **Pull requests: write**, and
`merge_github_pull_request` for **Pull requests: write** and **Contents: write**,
and `merge_github_branch` for **Contents: write** and **Checks: read**.
Without a connection for that identity the tools return `connection_required`.

The session's network access policy must allow `https://api.github.com/` when
one is set.
