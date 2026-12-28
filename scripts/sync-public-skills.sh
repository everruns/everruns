#!/usr/bin/env bash
# Propagate skills/ (the single source of truth, knowledge/project/public-skills.md)
# to a consumer repository. plugins takes commits straight on main (its own
# convention, no branch rules); landing's main ruleset requires a pull request,
# so there this script opens one, waits for its checks and merges it.
#
#   GH_TOKEN=... scripts/sync-public-skills.sh <plugins|landing>
#
# Each consumer owns its own copy step (plugins: scripts/sync-shared-skills.mjs,
# landing: scripts/sync-agent-skills.mjs); this script only runs it, commits and
# opens the PR, so the list of shared skills lives in one place per consumer.
set -euo pipefail

target="${1:?usage: sync-public-skills.sh <plugins|landing>}"
: "${GH_TOKEN:?GH_TOKEN must be a token that can push to everruns/$target}"
source_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source_sha="$(git -C "$source_dir" rev-parse --short HEAD)"

case "$target" in
  plugins) sync=(node scripts/sync-shared-skills.mjs "$source_dir" --bump) ;;
  landing) sync=(node scripts/sync-agent-skills.mjs "$source_dir") ;;
  *) echo "unknown target: $target" >&2; exit 2 ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# Hand git the token through askpass so it never lands in a URL, the remote
# config or an error message.
cat > "$work/askpass" <<'ASKPASS'
#!/usr/bin/env sh
case "$1" in
  *Username*) echo "x-access-token" ;;
  *) echo "$GH_TOKEN" ;;
esac
ASKPASS
chmod 700 "$work/askpass"
export GH_TOKEN GIT_ASKPASS="$work/askpass" GIT_TERMINAL_PROMPT=0
git clone --quiet --depth 1 "https://github.com/everruns/${target}.git" "$work/repo"
cd "$work/repo"

"${sync[@]}"
if [ "$target" = plugins ]; then node scripts/build.mjs; fi

if git diff --quiet && [ -z "$(git status --porcelain)" ]; then
  echo "everruns/$target already matches skills/ at $source_sha"
  exit 0
fi

# Commit as the token's owner, so the change is attributed to the person who
# owns the automation rather than to a bot identity.
login="$(gh api user --jq .login)"
id="$(gh api user --jq .id)"
git config user.name "$(gh api user --jq '.name // .login')"
git config user.email "${id}+${login}@users.noreply.github.com"

git add -A
git commit --quiet -m "chore(skills): sync shared skills from everruns ${source_sha}" \
  -m "Copied from everruns/everruns skills/ by scripts/sync-public-skills.sh."
if [ "$target" = plugins ]; then
  # A concurrent push to main is the only expected rejection: rebase once.
  git push --quiet origin HEAD:main \
    || { git pull --quiet --rebase origin main && git push --quiet origin HEAD:main; }
  echo "pushed to everruns/plugins main: $(git rev-parse --short HEAD)"
  exit 0
fi

branch="skills-sync/${source_sha}"
git push --quiet --force origin "HEAD:refs/heads/$branch"
url="$(gh pr create --repo "everruns/$target" --head "$branch" --base main \
  --title "chore(skills): sync shared skills from everruns ${source_sha}" \
  --body "Automated copy of \`skills/\` from everruns/everruns@${source_sha}. Source of truth: everruns \`knowledge/project/public-skills.md\`. Do not edit the copies here.

Changelog: not user-facing (copy of already-reviewed skills)" 2>/dev/null \
  || gh pr view --repo "everruns/$target" "$branch" --json url --jq .url)"
echo "$url"

# Only the newest copy matters: an older sync PR that never merged would put
# stale skills back.
gh pr list --repo "everruns/$target" --state open --limit 100 --json number,headRefName \
  --jq '.[] | select(.headRefName | startswith("skills-sync/")) | "\(.number) \(.headRefName)"' \
  | while read -r number head; do
    [ "$head" = "$branch" ] && continue
    gh pr close "$number" --repo "everruns/$target" --delete-branch \
      --comment "Superseded by $url, a newer copy of the same files."
  done

# Merge here rather than with `--auto`: GitHub refuses auto-merge on a PR that no
# required check holds back, and landing has none. The token cannot read checks,
# but the merge state shows them: CLEAN before they register, UNSTABLE while any
# is pending or failed, CLEAN again once all pass.
merge_state() { gh pr view "$url" --json mergeStateStatus --jq .mergeStateStatus; }
wait_for_state() { # <tries, 10 s apart> <state pattern>
  local tries="$1" pattern="$2"
  while [ "$tries" -gt 0 ]; do
    [[ "$(merge_state)" =~ ^($pattern)$ ]] && return 0
    tries=$((tries - 1))
    sleep 10
  done
  return 1
}
wait_for_state 12 "UNSTABLE" \
  || { echo "::error::no checks started on $url"; exit 1; }
wait_for_state 54 "CLEAN" \
  || { echo "::error::checks did not pass on $url; it stays open"; exit 1; }
gh pr merge "$url" --squash
