# Shared steps of the self-hosted smokes (Docker Compose, everruns docker up,
# Helm): check the tag ships data plane v2, run one agent turn on LlmSim, and
# check the shard ran it. Source it; the caller defines
# `fail` and `step`.

# Installs run data plane v2 only, so a smoke needs the tag's shard image.
# A tag published before it (every release up to the first one with
# ghcr.io/everruns/agentd) has nothing to smoke: callers skip with a notice.
smoke_has_data_plane() {
  local tag="$1"
  if docker manifest inspect "ghcr.io/everruns/agentd:$tag" >/dev/null 2>&1; then
    return 0
  fi
  echo "::notice title=data plane::ghcr.io/everruns/agentd:$tag is not published; installs need it, skipping" >&2
  return 1
}

# Published images may predate the Platform namespace. Probe only public
# configuration; never retry a credential request or a write at another URL.
smoke_management_api_url() {
  local base="${1%/}" prefix status
  for prefix in platform legacy; do
    local url="$base/api/v1"
    [ "$prefix" != platform ] || url="$url/platform"
    status="$(curl -sS --max-time 10 -o /dev/null -w '%{http_code}' "$url/auth/config")" || return 1
    if [ "$status" = 200 ]; then
      printf '%s\n' "$url"
      return 0
    fi
    if [ "$prefix" != platform ] || [ "$status" != 404 ]; then
      printf 'Authentication configuration refused (%s)\n' "$status" >&2
      return 1
    fi
  done
}

# Sign in with a password and print a personal access token. $1 base URL,
# $2 email, $3 password.
smoke_token() {
  local base="$1" email="$2" password="$3" access token api
  api="$(smoke_management_api_url "$base")" || fail "could not select the management API"
  access="$(curl -fsS -X POST "$api/auth/login" -H "Content-Type: application/json" \
    -d "{\"email\":\"$email\",\"password\":\"$password\"}" | jq -r .access_token)" \
    || fail "sign-in failed"
  [ -n "$access" ] && [ "$access" != null ] || fail "login returned no access_token"
  token="$(curl -fsS -X POST "$api/auth/personal-access-tokens" \
    -H "Authorization: Bearer $access" -H "Content-Type: application/json" \
    -d '{"name":"smoke"}' | jq -r .token)" || fail "could not create a personal access token"
  case "$token" in evr_pat_*) ;; *) fail "PAT does not start with evr_pat_" ;; esac
  echo "$token"
}

# Select or provision the offline chat model on a disposable test install.
smoke_llmsim_model() {
  local api="$1" token="$2"
  local auth=(-H "Authorization: Bearer $token" -H "Content-Type: application/json")
  # LlmSim's default model name (crates/server/src/setup/seed/models.rs).
  local model_name="llmsim-default"
  local provider_id model

  provider_id="$(curl -fsS "$api/providers" "${auth[@]}" \
    | jq -r '[.data[] | select(.provider_type == "llmsim")][0].id // empty')" \
    || fail "could not list providers"
  if [ -z "$provider_id" ]; then
    provider_id="$(curl -fsS -X POST "$api/providers" "${auth[@]}" \
      -d '{"name":"LlmSim","provider_type":"llmsim"}' | jq -r .id)" \
      || fail "could not connect the LlmSim provider"
  fi
  case "$provider_id" in provider_*) ;; *) fail "LlmSim provider id is '$provider_id'" ;; esac
  model="$(curl -fsS "$api/models?limit=500" "${auth[@]}" \
    | jq -r --arg p "$provider_id" --arg m "$model_name" \
      '[.data[] | select(.provider_id == $p and .model_id == $m)][0].id // empty')" \
    || fail "could not list models"
  if [ -z "$model" ]; then
    model="$(curl -fsS -X POST "$api/providers/$provider_id/models" "${auth[@]}" \
      -d "{\"model_id\":\"$model_name\",\"display_name\":\"LlmSim Default\",\"capabilities\":[\"chat\",\"tools\"],\"enabled\":true}" \
      | jq -r .id)" || fail "could not create the LlmSim model"
  fi
  case "$model" in model_*) ;; *) fail "LlmSim model id is '$model'" ;; esac
  curl -fsS -X PATCH "$api/models/$model" "${auth[@]}" -d '{"enabled":true}' >/dev/null \
    || fail "could not enable the LlmSim model"
  echo "$model"
}

# Start a session. $1 management API, $2 token, $3 agent id. The server answers
# /health seconds before a fresh install's shard takes sessions; until then a
# create is refused with 409 data_plane_unavailable, "try again". Only that
# answer is retried, for up to a minute.
smoke_create_session() {
  local api="$1" token="$2" agent_id="$3" response status body
  for _ in $(seq 1 30); do
    response="$(curl -sS -w '\n%{http_code}' -X POST "$api/sessions" \
      -H "Authorization: Bearer $token" -H "Content-Type: application/json" \
      -d "{\"agent_id\": \"$agent_id\"}")" || return 1
    status="${response##*$'\n'}"
    body="${response%$'\n'*}"
    case "$status" in
      2??) jq -r .id <<<"$body"; return 0 ;;
      409) grep -Eq "data_plane_unavailable|data plane did not take the session" <<<"$body" || break ;;
      *) break ;;
    esac
    sleep "${SMOKE_RETRY_SECONDS:-2}"
  done
  printf 'session create refused (%s): %s\n' "$status" "$body" >&2
  return 1
}

# Connect LlmSim, create an agent on it, start a session, send a message and
# wait for the turn. $1 base URL, $2 token, $3 a name for the agent. Prints
# the session id.
smoke_turn() {
  local base="$1" token="$2" name="$3" api
  api="$(smoke_management_api_url "$base")" || fail "could not select the management API"
  local auth=(-H "Authorization: Bearer $token" -H "Content-Type: application/json")
  local agent_id session_id model events=""
  model="$(smoke_llmsim_model "$api" "$token")" || fail "could not configure LlmSim"
  agent_id="$(curl -fsS -X POST "$api/agents" "${auth[@]}" \
    -d "{\"name\":\"$name\",\"system_prompt\":\"You are helpful.\",\"default_model_id\":\"$model\"}" | jq -r .id)"
  case "$agent_id" in agent_*) ;; *) fail "agent create returned '$agent_id'" ;; esac

  session_id="$(smoke_create_session "$api" "$token" "$agent_id")" || fail "could not create a session"
  case "$session_id" in session_*) ;; *) fail "session create returned '$session_id'" ;; esac
  curl -fsS -X POST "$api/sessions/$session_id/messages" "${auth[@]}" \
    -d '{"message": {"role": "user", "content": [{"type": "text", "text": "Hello!"}]}}' >/dev/null \
    || fail "send message failed"

  for _ in $(seq 1 60); do
    events="$(curl -fsS "$api/sessions/$session_id/events?limit=100" "${auth[@]}" | jq -r '.data[].type')"
    grep -qx turn.completed <<<"$events" && break
    grep -qx turn.failed <<<"$events" && fail "turn failed: $(tr '\n' ' ' <<<"$events")"
    sleep 2
  done
  grep -qx turn.completed <<<"$events" || fail "no turn.completed; events: $(tr '\n' ' ' <<<"$events")"
  grep -qx output.message.completed <<<"$events" || fail "turn completed without an assistant message"
  echo "$session_id"
}

# Check the data plane that ran the turns: $1 v2, then a command that runs
# `psql` against the install's database and takes SQL as its last argument.
# The control plane keeps session records for v2; execution events and actor
# leases belong to the shard, not its PostgreSQL tables.
smoke_check_plane() {
  local plane="$1"; shift
  local placed events actors
  placed="$("$@" "SELECT count(*) FROM dp_orgs" | tr -d '[:space:]')" || fail "could not read dp_orgs"
  events="$("$@" "SELECT count(*) FROM events" | tr -d '[:space:]')" || fail "could not read events"
  actors="$("$@" "SELECT count(*) FROM session_actors" | tr -d '[:space:]')" || fail "could not read session_actors"
  [ "$plane" = v2 ] || fail "only data plane v2 is installed, not $plane"
  [ "${placed:-0}" -ge 1 ] || fail "v2: no organization was placed on the data plane"
  [ "${events:-0}" = 0 ] || fail "v2: $events execution event(s) were written on the control plane"
  [ "${actors:-0}" = 0 ] || fail "v2: $actors actor lease(s) ran on the control-plane workers"
  echo "ok: the turn ran on $plane (placed orgs: $placed, control-plane events: $events, actors: $actors)"
}
