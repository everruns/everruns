#!/usr/bin/env bash
# Smoke for `agentd k8s up --ha` (crates/agentd/src/k8s.rs, charts/agentd
# ha.yaml) on the current kubectl context: a three-node shard, two
# executors and two gateways over an in-cluster SeaweedFS (the S3 stand-in
# Everruns uses in local dev and CI). Runs a turn, deletes a shard node and an
# executor and runs turns through the loss and after it, then destroys.
#
# Usage: AGENTD_TAG=smoke scripts/smoke-agentd-k8s-ha.sh target/debug/agentd
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
AGENTD="$(realpath "${1:?usage: $0 <agentd binary>}")"
TAG="${AGENTD_TAG:-latest}"
NS="${AGENTD_NAMESPACE:-agentd-ha}"
PORT="${AGENTD_PORT:-17701}"
WORK="$(mktemp -d)"
PF=""
fail() { echo "::error title=agentd k8s HA smoke::$*" >&2; exit 1; }
kc() { kubectl --namespace "$NS" "$@"; }
k() { "$AGENTD" k8s "$@" --namespace "$NS"; }

cleanup() {
  [ -n "$PF" ] && kill "$PF" 2>/dev/null || true
  if [ "${KEEP:-}" != 1 ]; then
    kc get pods,pvc 2>/dev/null || true
    for c in shard executor gateway; do
      echo "--- $c logs"
      kc logs --selector "app.kubernetes.io/component=$c" --prefix --tail 40 2>/dev/null || true
    done
    "$AGENTD" k8s destroy --namespace "$NS" --yes >/dev/null 2>&1 || true
    kubectl delete namespace "$NS" --ignore-not-found --wait=false >/dev/null 2>&1 || true
    rm -rf "$WORK"
  fi
}
trap cleanup EXIT

echo "==> SeaweedFS and a stand-in model"
kubectl create namespace "$NS"
cp "$ROOT/local/seaweedfs-s3-config.json" "$WORK/s3.json"
kc create configmap seaweedfs --from-file=s3.json="$WORK/s3.json"
kc apply -f - <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: { name: seaweedfs }
spec:
  selector: { matchLabels: { app: seaweedfs } }
  template:
    metadata: { labels: { app: seaweedfs } }
    spec:
      containers:
        - name: weed
          image: mirror.gcr.io/chrislusf/seaweedfs:latest
          args: ["server", "-dir=/data", "-s3", "-s3.port=8333", "-s3.config=/etc/seaweedfs/s3.json"]
          ports: [{ containerPort: 8333 }]
          volumeMounts:
            - { name: config, mountPath: /etc/seaweedfs }
            - { name: data, mountPath: /data }
      volumes:
        - { name: config, configMap: { name: seaweedfs } }
        - { name: data, emptyDir: {} }
---
apiVersion: v1
kind: Service
metadata: { name: seaweedfs }
spec:
  selector: { app: seaweedfs }
  ports: [{ port: 8333 }]
YAML
kc create secret generic s3 \
  --from-literal=AWS_ACCESS_KEY_ID=everruns --from-literal=AWS_SECRET_ACCESS_KEY=everruns-secret \
  --from-literal=AWS_REGION=us-east-1 --from-literal=AWS_ENDPOINT="http://seaweedfs.$NS.svc:8333" \
  --from-literal=AWS_ALLOW_HTTP=true
kc create configmap model --from-file=model.py="$ROOT/scripts/lib/agentd-standin-model.py"
kc apply -f - <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: { name: model }
spec:
  selector: { matchLabels: { app: model } }
  template:
    metadata: { labels: { app: model } }
    spec:
      containers:
        - name: model
          image: python:3.13-alpine
          command: ["python", "-u", "/model/model.py"]
          ports: [{ containerPort: 8080 }]
          readinessProbe: { httpGet: { path: /, port: 8080 }, periodSeconds: 2 }
          volumeMounts: [{ name: model, mountPath: /model }]
      volumes: [{ name: model, configMap: { name: model } }]
---
apiVersion: v1
kind: Service
metadata: { name: model }
spec:
  selector: { app: model }
  ports: [{ port: 8080 }]
YAML
kc rollout status deployment/seaweedfs --timeout=180s
kc rollout status deployment/model --timeout=180s
for _ in $(seq 1 30); do
  if echo 's3.bucket.create -name agentd' | kc exec -i deployment/seaweedfs -- weed shell >/dev/null 2>&1; then
    break
  fi
  sleep 2
done

echo "==> up --ha"
small=(--set ha.shard.resources.requests.cpu=100m --set ha.shard.resources.requests.memory=128Mi
  --set ha.executor.resources.requests.cpu=100m --set ha.executor.resources.requests.memory=128Mi
  --set ha.gateway.resources.requests.cpu=50m --set ha.gateway.resources.requests.memory=64Mi)
k up --yes --ha --chart "$ROOT/charts/agentd" --image-tag "$TAG" \
  --store s3://agentd/install --store-secret s3 --executors 2 --gateways 2 \
  --memory-budget-mb 256 "${small[@]}" --timeout 6m
KEY="$(k key)"
k status | tee "$WORK/status.txt"
grep -q "Health     ok" "$WORK/status.txt" || fail "status does not report health"
[ "$(kc get pods --selector app.kubernetes.io/component=shard --no-headers | wc -l)" = 3 ] || fail "not 3 shard nodes"

forward() {
  [ -n "$PF" ] && kill "$PF" 2>/dev/null || true
  k port-forward --port "$PORT" >"$WORK/pf.log" 2>&1 &
  PF=$!
  for _ in $(seq 1 30); do curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1 && return; sleep 1; done
  cat "$WORK/pf.log" >&2
  fail "no /health through the port-forward"
}
BASE="http://127.0.0.1:$PORT"
api() {
  local method="$1" path="$2" body="${3:-}"
  local args=(-sS -X "$method" -H "Authorization: Bearer $KEY" -H 'content-type: application/json' --max-time 120)
  [ -n "$body" ] && args+=(--data "$body")
  curl -f "${args[@]}" "$BASE$path"
}
until_ok() {
  for _ in $(seq 1 90); do
    if out="$(api "$@" 2>/dev/null)"; then echo "$out"; return 0; fi
    sleep 2
  done
  fail "$1 $2 never succeeded"
}
turn() { # session text -> fails unless the turn completes with the model's reply
  local reply
  for _ in $(seq 1 30); do
    if reply="$(api POST "/v1/sessions/$1/messages?wait=true" "{\"text\":\"$2\"}" 2>/dev/null)" \
      && grep -q '"status":"completed"' <<<"$reply" && grep -q pong <<<"$reply"; then
      return 0
    fi
    sleep 3
    forward
  done
  fail "turn '$2' did not complete: ${reply:-no answer}"
}

echo "==> push, create a session, run a turn"
forward
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/v1/agents")" = 401 ] || fail "anonymous call not refused"
until_ok PUT /v1/secrets/model-key \
  "{\"value\":\"key-of-the-smoke\",\"bind\":{\"model\":\"Standin\",\"provider_type\":\"openai\",\"base_url\":\"http://model.$NS.svc:8080/v1\",\"api\":\"chat_completions\"}}" >/dev/null
until_ok PUT /v1/agents/helper \
  '{"name":"helper","instructions":"Answer.","model":{"provider":"Standin","model":"standin-large"}}' >/dev/null
session="$(until_ok POST /v1/sessions '{"agent_id":"helper","labels":{"app":"smoke"}}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
turn "$session" one

echo "==> lose a shard node and an executor; turns keep running"
kc delete pod "agentd-shard-0" "agentd-executor-0" --wait=false
turn "$session" two
kc rollout status statefulset/agentd-shard --timeout=300s
kc rollout status statefulset/agentd-executor --timeout=300s
turn "$session" three
messages="$(until_ok GET "/v1/sessions/$session/messages")"
for text in one two three; do
  grep -q "\"$text\"" <<<"$messages" || fail "message '$text' missing after the loss: $messages"
done

echo "==> up again keeps the keys"
dp_before="$(kc get secret agentd-dp-key -o jsonpath='{.data}')"
k up --chart "$ROOT/charts/agentd" --image-tag "$TAG" "${small[@]}" --timeout 6m
[ "$(kc get secret agentd-dp-key -o jsonpath='{.data}')" = "$dp_before" ] || fail "data plane key changed"
[ "$(k key)" = "$KEY" ] || fail "API key changed"

echo "==> destroy removes the install"
kill "$PF" 2>/dev/null || true
PF=""
k destroy --yes
[ -z "$(kc get pvc,secret --selector app.kubernetes.io/instance=agentd --no-headers 2>/dev/null)" ] \
  || fail "volumes or keys left behind"
kubectl get namespace "$NS" >/dev/null 2>&1 || fail "namespace deleted while SeaweedFS was still in it"

echo "agentd k8s HA smoke passed"
