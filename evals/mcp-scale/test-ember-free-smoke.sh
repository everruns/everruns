#!/usr/bin/env bash
set -euo pipefail

tmp=$(mktemp -d "${TMPDIR:-/tmp}/everruns-ember-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
export stub="$tmp" PATH="$tmp:$PATH" OPENROUTER_API_KEY=synthetic-test-key
export EVERRUNS_EVAL_TARGETS=openai/paid EVERRUNS_EVAL_TRIALS=9 EVERRUNS_EVAL_CONCURRENCY=9
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

cat > "$tmp/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ ${!#} == 'https://openrouter.ai/api/v1/models/meta/muse-ember-1.1:free/endpoints' ]]
cat "$stub/inventory.json"
MOCK

cat > "$tmp/cargo" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ $EVERRUNS_EVAL_TARGETS == 'openrouter/meta/muse-ember-1.1:free' ]]
[[ $EVERRUNS_EVAL_TRIALS == 1 && $EVERRUNS_EVAL_CONCURRENCY == 1 ]]
[[ $# == 10 && "${*:1:9}" == 'run --locked -- --run --sample readonly-ticket --filter catalog_size=50,servers=1,surface=native] --runs-report' ]]
touch "$stub/called"
cp "$stub/receipt.jsonl" "${!#}"
MOCK
chmod +x "$tmp/curl" "$tmp/cargo"

cat > "$tmp/inventory.json" <<'JSON'
{"data":{"id":"meta/muse-ember-1.1:free","endpoints":[{"pricing":{"prompt":"0","completion":"0","discount":0}}]}}
JSON
cat > "$tmp/receipt.jsonl" <<'JSON'
{"case":"mcp_scale/readonly-ticket@openrouter/meta/muse-ember-1.1:free[catalog_size=50,servers=1,surface=native]","passed":true,"error":null,"metrics":{"llm.calls":2,"llm.provider_cost_calls":2,"llm.provider_reported_cost_usd":0}}
JSON

./run-ember-free-smoke.sh | jq -e '.provider_cost_usd == 0 and .passed' >/dev/null
[[ -f $tmp/called ]]

cp "$tmp/receipt.jsonl" "$tmp/complete.jsonl"
jq -c 'del(.metrics."llm.provider_cost_calls")' "$tmp/complete.jsonl" > "$tmp/receipt.jsonl"
./run-ember-free-smoke.sh | jq -e '.passed and .provider_cost_usd == null' >/dev/null

jq -c '.metrics."llm.provider_reported_cost_usd" = 0.01' "$tmp/complete.jsonl" > "$tmp/receipt.jsonl"
if ./run-ember-free-smoke.sh >"$tmp/result" 2>&1; then
  echo "accepted a nonzero cost" >&2
  exit 1
fi
grep -Fq 'unexpected nonzero cost' "$tmp/result"

for inventory in \
  '{"data":{"id":"meta/muse-ember-1.1:free","endpoints":[]}}' \
  '{"data":{"id":"meta/muse-ember-1.1","endpoints":[{"pricing":{"prompt":"0","completion":"0"}}]}}' \
  '{"data":{"id":"meta/muse-ember-1.1:free","endpoints":[{"pricing":{"prompt":"0","completion":"0","request":"1"}}]}}' \
  '{"data":{"id":"meta/muse-ember-1.1:free","endpoints":[{"pricing":{"prompt":"0"}}]}}'
do
  rm -f -- "$tmp/called"
  printf '%s\n' "$inventory" > "$tmp/inventory.json"
  if ./run-ember-free-smoke.sh >"$tmp/result" 2>&1; then
    echo "accepted unavailable or non-free pricing inventory" >&2
    exit 1
  fi
  grep -Fq 'no inference was attempted' "$tmp/result"
  [[ ! -e $tmp/called ]]
done
