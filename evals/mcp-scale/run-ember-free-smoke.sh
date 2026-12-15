#!/usr/bin/env bash
# Manual, one synthetic case through the actual Everruns Framework driver.
set -euo pipefail

if [[ $# -ne 0 ]]; then
  echo "Usage: $0 (set OPENROUTER_API_KEY to a development key)" >&2
  exit 2
fi
: "${OPENROUTER_API_KEY:?Set OPENROUTER_API_KEY to a development key}"
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

model=meta/muse-ember-1.1:free
if ! curl --disable --fail --silent --show-error --max-time 15 \
    "https://openrouter.ai/api/v1/models/$model/endpoints" |
  jq --exit-status --arg model "$model" '
    def zero: (try tonumber catch null) == 0;
    .data | .id == $model and
      (.endpoints | type == "array" and length > 0 and all(.[];
        (.pricing | (.prompt | zero) and (.completion | zero) and
          all(.[]; zero))))
  ' >/dev/null; then
  echo "No verified zero-price OpenRouter route for $model; no inference was attempted." >&2
  exit 2
fi

report=$(mktemp "${TMPDIR:-/tmp}/everruns-ember-smoke.XXXXXXXX")
trap 'rm -f -- "$report"' EXIT
sample=readonly-ticket
axes='catalog_size=50,servers=1,surface=native'
EVERRUNS_EVAL_TARGETS="openrouter/$model" \
EVERRUNS_EVAL_TRIALS=1 \
EVERRUNS_EVAL_CONCURRENCY=1 \
  cargo run --locked -- --run --sample "$sample" --filter "$axes]" --runs-report "$report" >&2

if ! jq --exit-status --slurp --arg case "mcp_scale/$sample@openrouter/${model}[$axes]" '
    length == 1 and (.[0] | .case == $case and .passed == true and .error == null)
  ' "$report" >/dev/null; then
  echo "Expected one passing Ember case on the pinned route." >&2
  exit 1
fi
if jq --exit-status '(.metrics["llm.provider_reported_cost_usd"] // 0) != 0 or
    (.usage.cost_usd // 0) != 0' "$report" >/dev/null; then
  echo "The Ember receipt includes an unexpected nonzero cost." >&2
  exit 1
fi
jq -c '
  (.metrics // {}) as $metrics |
  {case, passed,
    provider_cost_usd: (
      if $metrics["llm.calls"] > 0 and
        $metrics["llm.provider_cost_calls"] == $metrics["llm.calls"]
      then $metrics["llm.provider_reported_cost_usd"] else null end),
    model_calls: $metrics["llm.calls"],
    cost_receipts: $metrics["llm.provider_cost_calls"]}
' "$report"
