#!/usr/bin/env bash
# Smoke for `agentd k8s` (crates/agentd/src/k8s.rs) on the current kubectl
# context, with this checkout's chart (charts/agentd): install with a made
# API key and data plane key, run a turn against a stand-in model, check that
# `up` again changes no key, that --env-secrets reaches the install, that
# uninstall then up keeps the sessions, and that destroy removes everything.
#
# Usage: AGENTD_TAG=smoke scripts/smoke-agentd-k8s.sh target/debug/agentd
# The image ghcr.io/everruns/agentd:$AGENTD_TAG must be pullable by the
# cluster (the workflow loads a locally built one into kind).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
AGENTD="$(realpath "${1:?usage: $0 <agentd binary>}")"
TAG="${AGENTD_TAG:-latest}"
NS="${AGENTD_NAMESPACE:-agentd-smoke}"
PORT="${AGENTD_PORT:-17700}"
WORK="$(mktemp -d)"
PF=""
fail() { echo "::error title=agentd k8s smoke::$*" >&2; exit 1; }

k() { "$AGENTD" k8s "$@" --namespace "$NS"; }
up() {
  k up --chart "$ROOT/charts/agentd" --image-tag "$TAG" \
    --memory-budget-mb 256 --set resources.requests.cpu=100m \
    --set resources.requests.memory=256Mi --set resources.limits.memory=1Gi \
    --timeout 5m "$@"
}
cleanup() {
  [ -n "$PF" ] && kill "$PF" 2>/dev/null || true
  if [ "${KEEP:-}" != 1 ]; then
    kubectl --namespace "$NS" get pods,pvc,secrets 2>/dev/null || true
    kubectl --namespace "$NS" logs statefulset/agentd --tail 80 2>/dev/null || true
    "$AGENTD" k8s destroy --namespace "$NS" --yes >/dev/null 2>&1 || true
    rm -rf "$WORK"
  fi
}
trap cleanup EXIT

forward() {
  [ -n "$PF" ] && kill "$PF" 2>/dev/null || true
  k port-forward --port "$PORT" >"$WORK/pf.log" 2>&1 &
  PF=$!
  for _ in $(seq 1 30); do curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1 && return; sleep 1; done
  cat "$WORK/pf.log" >&2
  fail "no /health through the port-forward"
}
BASE="http://127.0.0.1:$PORT"
api() { # method path [body] -> body; fails on a non-2xx status
  local method="$1" path="$2" body="${3:-}"
  local args=(-sS -X "$method" -H "Authorization: Bearer $KEY" -H 'content-type: application/json' --max-time 90)
  [ -n "$body" ] && args+=(--data "$body")
  curl -f "${args[@]}" "$BASE$path"
}
until_ok() { # retry while the shard elects
  for _ in $(seq 1 60); do
    if out="$(api "$@" 2>/dev/null)"; then echo "$out"; return 0; fi
    sleep 1
  done
  fail "$1 $2 never succeeded"
}
secret_of() { kubectl --namespace "$NS" get secret "$1" -o jsonpath='{.data}'; }

echo "==> up"
up --yes
KEY="$(k key)"
[ "${#KEY}" -ge 24 ] || fail "key too short: ${#KEY}"
k status | tee "$WORK/status.txt"
grep -q "Health     ok" "$WORK/status.txt" || fail "status does not report health"
keys_before="$(secret_of agentd-api-keys)"
dp_before="$(secret_of agentd-dp-key)"

echo "==> a stand-in model in the cluster"
cat > "$WORK/model.py" <<'PY'
import http.server, json
SEEN = []
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        SEEN.append(self.headers.get("authorization", ""))
        chunks = [
            {"id": "1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": "pong"}, "finish_reason": None}]},
            {"id": "1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
             "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}},
        ]
        body = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(body.encode())
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(SEEN).encode())
http.server.ThreadingHTTPServer(("0.0.0.0", 8080), H).serve_forever()
PY
kubectl --namespace "$NS" create configmap model --from-file=model.py="$WORK/model.py"
kubectl --namespace "$NS" create deployment model --image=python:3.13-alpine --port=8080 \
  -- python -u /model/model.py
kubectl --namespace "$NS" patch deployment model --type=json -p '[
  {"op":"add","path":"/spec/template/spec/volumes","value":[{"name":"model","configMap":{"name":"model"}}]},
  {"op":"add","path":"/spec/template/spec/containers/0/volumeMounts","value":[{"name":"model","mountPath":"/model"}]}]'
kubectl --namespace "$NS" expose deployment model --port=8080
kubectl --namespace "$NS" rollout status deployment/model --timeout=180s

echo "==> push a model key and an agent, run a turn"
forward
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/v1/agents")" = 401 ] || fail "anonymous call not refused"
until_ok PUT /v1/secrets/model-key \
  "{\"value\":\"key-of-the-smoke\",\"bind\":{\"model\":\"Standin\",\"provider_type\":\"openai\",\"base_url\":\"http://model.$NS.svc:8080/v1\",\"api\":\"chat_completions\"}}" >/dev/null
mkdir -p "$WORK/agents"
printf '{"name":"helper","instructions":"Answer.","model":{"provider":"Standin","model":"standin-large"}}\n' > "$WORK/agents/helper.json"
AGENTD_URL="$BASE" AGENTD_API_KEY="$KEY" "$AGENTD" push "$WORK/agents" | grep -q helper || fail "agentd push"
session="$(until_ok POST /v1/sessions '{"agent_id":"helper","labels":{"app":"smoke"}}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
reply="$(api POST "/v1/sessions/$session/messages?wait=true" '{"text":"ping"}')"
grep -q '"status":"completed"' <<<"$reply" || fail "turn did not complete: $reply"
grep -q pong <<<"$reply" || fail "no reply from the model: $reply"

echo "==> up again changes no key"
up
[ "$(secret_of agentd-api-keys)" = "$keys_before" ] || fail "API key changed"
[ "$(secret_of agentd-dp-key)" = "$dp_before" ] || fail "data plane key changed"

echo "==> --env-secrets copies provider keys and the install pushes them"
OPENAI_API_KEY=sk-smoke-not-a-real-key up --env-secrets
kubectl --namespace "$NS" get secret agentd-provider-keys >/dev/null || fail "no provider keys Secret"
forward
found=""
for _ in $(seq 1 30); do
  if api GET /v1/secrets 2>/dev/null | grep -q env-openai; then found=1; break; fi
  sleep 2
done
[ -n "$found" ] || fail "env-openai not pushed: $(api GET /v1/secrets)"

echo "==> uninstall keeps the volume and keys; up brings the session back"
k uninstall
kubectl --namespace "$NS" get pvc data-agentd-0 >/dev/null || fail "volume deleted by uninstall"
up
[ "$(k key)" = "$KEY" ] || fail "key changed across uninstall"
forward
until_ok GET "/v1/sessions?label=app=smoke" | grep -q "$session" || fail "session lost across uninstall"
until_ok GET /v1/agents/helper | grep -q '"revision":1' || fail "agent lost across uninstall"

echo "==> destroy removes everything"
kill "$PF" 2>/dev/null || true
PF=""
kubectl --namespace "$NS" delete deployment,service,configmap model --wait >/dev/null
k destroy --yes
for _ in $(seq 1 60); do
  kubectl get namespace "$NS" >/dev/null 2>&1 || break
  sleep 2
done
! kubectl get namespace "$NS" >/dev/null 2>&1 || fail "namespace $NS left behind"

echo "agentd k8s smoke passed"
