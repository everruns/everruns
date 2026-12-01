#!/usr/bin/env bash
# Setup operations: init, upload-agents, seed

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

cmd="${1:-}"
shift || true

apply_port_prefix_defaults

case "$cmd" in
  init)
    echo "🔧 Installing all development dependencies..."
    echo ""

    # require_command is defined in common.sh (sourced above)

    echo "🧪 Preflight checks..."

    # Caddy reverse proxy
    echo "🔀 Reverse proxy:"
    if ! caddy_supports_connect_retries; then
      echo "  Installing caddy..."
      ARCH=$(uname -m)
      case "$ARCH" in
        x86_64)  CADDY_ARCH="amd64" ;;
        aarch64) CADDY_ARCH="arm64" ;;
        arm64)   CADDY_ARCH="arm64" ;;
        *)       echo "  ⚠️  Unsupported architecture: $ARCH, skipping caddy"; CADDY_ARCH="" ;;
      esac
      if [ -n "$CADDY_ARCH" ]; then
        # Caddy uses "mac" not "darwin" in release asset names
        case "$(uname -s)" in
          Darwin) CADDY_OS="mac" ;;
          *)      CADDY_OS=$(uname -s | tr '[:upper:]' '[:lower:]') ;;
        esac
        CADDY_VERSION="2.11.4"
        CADDY_SHA512=""
        case "${CADDY_OS}_${CADDY_ARCH}" in
          linux_amd64) CADDY_SHA512="8220d1f013b6f27510247b2360c9e0ca9f018feebd82515f07635318b34ff9777ccc8fd0b6e6f2486ce3a33fe389fbb7db12d05baa474f4587509fb4f5ebf1c9" ;;
          linux_arm64) CADDY_SHA512="d5a7c423853c24a799765e0e8210d5c7c22a8f56ed37a3cae2fb9f58be138853c02b4efd6b59d576e6d8c7c0d30b9c1592deeaa6a536ff69bcca23b8c1ea709c" ;;
          mac_amd64)   CADDY_SHA512="e04eb10f9ce7e2e079bc9bff1bd5d3a3164888d1edbb1a49e5d15be4eab691b57e89ed36bb29c65ba43f1ba8d9279e0967b1003991c13fe4cb78384c3caf25de" ;;
          mac_arm64)   CADDY_SHA512="3190ae0df98b59ab4b6021556fa35adc3c526a4f3e138776b0eaec8a037cc26121cbbb1ad53453f565551b47d37d5ba4755e2c2c3652256737fe2ce9e53c8ec0" ;;
          *)           echo "  ❌ Unsupported Caddy platform for checksum verification: ${CADDY_OS}_${CADDY_ARCH}"; exit 1 ;;
        esac
        CADDY_URL="https://github.com/caddyserver/caddy/releases/download/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_${CADDY_OS}_${CADDY_ARCH}.tar.gz"
        TEMP_DIR=$(mktemp -d)
        curl -fsSL "$CADDY_URL" -o "$TEMP_DIR/caddy.tar.gz"
        if command -v sha512sum &> /dev/null; then
          echo "${CADDY_SHA512}  $TEMP_DIR/caddy.tar.gz" | sha512sum -c - >/dev/null
        elif command -v shasum &> /dev/null; then
          echo "${CADDY_SHA512}  $TEMP_DIR/caddy.tar.gz" | shasum -a 512 -c - >/dev/null
        else
          rm -rf "$TEMP_DIR"
          echo "  ❌ sha512sum or shasum required to verify caddy download"
          exit 1
        fi
        tar -xzf "$TEMP_DIR/caddy.tar.gz" -C "$TEMP_DIR" caddy
        mkdir -p "$HOME/.cargo/bin"
        mv "$TEMP_DIR/caddy" "$HOME/.cargo/bin/caddy"
        chmod +x "$HOME/.cargo/bin/caddy"
        rm -rf "$TEMP_DIR"
        echo "  ✅ caddy installed: $(caddy version 2>/dev/null || echo 'installed')"
      fi
    else
      echo "  ✅ caddy already installed: $(caddy version 2>/dev/null)"
    fi

    # PostgreSQL (needed for start-all / start-production)
    echo ""
    echo "🐘 PostgreSQL:"
    if command -v pg_ctl &> /dev/null || [ -d "/usr/lib/postgresql" ]; then
      pg_ver=$(pg_ctl --version 2>/dev/null | grep -oE '[0-9]+' | head -1 || ls /usr/lib/postgresql 2>/dev/null | sort -V | tail -1)
      echo "  ✅ PostgreSQL $pg_ver already installed"
    else
      echo "  Installing PostgreSQL..."
      case "$(uname -s)" in
        Darwin)
          if command -v brew &> /dev/null; then
            brew install postgresql@17
            echo "  ✅ PostgreSQL installed via Homebrew"
          else
            echo "  ❌ Homebrew not found. Install PostgreSQL manually: brew install postgresql@17"
            exit 1
          fi
          ;;
        Linux)
          if command -v apt-get &> /dev/null; then
            sudo apt-get update -qq && sudo apt-get install -y -qq postgresql >/dev/null 2>&1
            echo "  ✅ PostgreSQL installed via apt"
          else
            echo "  ❌ apt-get not found. Install PostgreSQL manually for your distro."
            exit 1
          fi
          ;;
        *)
          echo "  ❌ Unsupported OS: $(uname -s). Install PostgreSQL manually."
          exit 1
          ;;
      esac
    fi

    # Valkey / Redis (optional — used for distributed rate limiting)
    echo ""
    echo "🔑 Valkey/Redis:"
    if command -v valkey-server &> /dev/null; then
      echo "  ✅ valkey-server already installed"
    elif command -v redis-server &> /dev/null; then
      echo "  ✅ redis-server already installed (used as Valkey substitute)"
    else
      echo "  Installing Valkey/Redis..."
      case "$(uname -s)" in
        Darwin)
          if command -v brew &> /dev/null; then
            brew install valkey 2>/dev/null || brew install redis
            echo "  ✅ Installed via Homebrew"
          else
            echo "  ⚠️  Homebrew not found. Install valkey/redis manually (optional)."
          fi
          ;;
        Linux)
          if command -v apt-get &> /dev/null; then
            if sudo apt-get install -y -qq valkey >/dev/null 2>&1; then
              echo "  ✅ valkey installed via apt"
            elif sudo apt-get install -y -qq redis-server >/dev/null 2>&1; then
              echo "  ✅ redis-server installed via apt"
            else
              echo "  ⚠️  Could not install Valkey/Redis (optional — per-instance rate limiting will be used)"
            fi
          else
            echo "  ⚠️  apt-get not found. Install valkey/redis manually (optional)."
          fi
          ;;
        *)
          echo "  ⚠️  Unsupported OS for auto-install. Install valkey/redis manually (optional)."
          ;;
      esac
    fi

    # NATS (optional — used for push-based event delivery and task notifications)
    echo ""
    echo "📡 NATS:"
    if command -v nats-server &> /dev/null; then
      echo "  ✅ nats-server already installed"
    else
      echo "  Installing NATS server..."
      case "$(uname -s)" in
        Darwin)
          if command -v brew &> /dev/null; then
            brew install nats-server
            echo "  ✅ Installed via Homebrew"
          else
            echo "  ⚠️  Homebrew not found. Install nats-server manually (optional)."
          fi
          ;;
        Linux)
          # Download pre-built nats-server binary (pinned version, verified SHA-256)
          nats_version="2.11.3"
          arch=""
          nats_sha256=""
          arch=$(uname -m)
          case "$arch" in
            x86_64)
              arch="amd64"
              nats_sha256="9cdab8b2e2488128caee6519e2f15f1aa33a78b4386ee1776a06b4818d7ec197"
              ;;
            aarch64)
              arch="arm64"
              nats_sha256="24a56aa64219aa6668a18e2d0ea9108d72472852e47677b384c856fc412ae4c7"
              ;;
            *)
              arch=""
              ;;
          esac
          if [ -n "$arch" ] && command -v curl &> /dev/null && command -v sha256sum &> /dev/null; then
            nats_url="https://github.com/nats-io/nats-server/releases/download/v${nats_version}/nats-server-v${nats_version}-linux-${arch}.tar.gz"
            tmp_dir=""
            tmp_dir=$(mktemp -d)
            if curl -fsSL "$nats_url" -o "$tmp_dir/nats.tar.gz" 2>/dev/null; then
              if echo "${nats_sha256}  $tmp_dir/nats.tar.gz" | sha256sum -c - >/dev/null 2>&1; then
                tar -xzf "$tmp_dir/nats.tar.gz" -C "$tmp_dir" 2>/dev/null
                nats_bin=""
                nats_bin=$(find "$tmp_dir" -name nats-server -type f | head -1)
                if [ -n "$nats_bin" ]; then
                  mkdir -p "$HOME/.local/bin"
                  cp "$nats_bin" "$HOME/.local/bin/nats-server"
                  chmod +x "$HOME/.local/bin/nats-server"
                  echo "  ✅ nats-server v${nats_version} installed to ~/.local/bin/"
                  # Ensure ~/.local/bin is in PATH
                  if ! echo "$PATH" | grep -q "$HOME/.local/bin"; then
                    echo "  ℹ️  Add ~/.local/bin to PATH: export PATH=\"\$HOME/.local/bin:\$PATH\""
                  fi
                else
                  echo "  ⚠️  Could not extract nats-server (optional — PG NOTIFY + in-memory delivery will be used)"
                fi
              else
                echo "  ❌ nats-server checksum verification failed; refusing to install"
                rm -rf "$tmp_dir"
                exit 1
              fi
            else
              echo "  ⚠️  Could not download nats-server (optional — PG NOTIFY + in-memory delivery will be used)"
            fi
            rm -rf "$tmp_dir"
          else
            echo "  ⚠️  curl/sha256sum not found or unsupported arch ($arch). Install nats-server manually (optional)."
          fi
          ;;
        *)
          echo "  ⚠️  Unsupported OS for auto-install. Install nats-server manually (optional)."
          ;;
      esac
    fi

    # Rust tools
    echo "📦 Rust tools:"
    if ! command -v sqlx &> /dev/null; then
      echo "  Installing sqlx-cli..."
      cargo install sqlx-cli --locked --no-default-features --features postgres
    else
      echo "  ✅ sqlx-cli already installed"
    fi
    if ! command -v cargo-deny &> /dev/null; then
      echo "  Installing cargo-deny..."
      cargo install cargo-deny --locked
    else
      echo "  ✅ cargo-deny already installed"
    fi
    if ! command -v cargo-watch &> /dev/null; then
      echo "  Installing cargo-watch (for auto-reload)..."
      cargo install cargo-watch --locked
    else
      echo "  ✅ cargo-watch already installed"
    fi

    # UI dependencies
    echo ""
    echo "🖥️  UI setup:"
    if ! command -v node &> /dev/null; then
      echo "  ⚠️  node not found! Please install Node.js to use the UI."
      echo "     You can install it from: https://nodejs.org/"
      exit 1
    else
      echo "  ✅ node found: $(node --version)"
    fi
    if ! command -v pnpm &> /dev/null; then
      if command -v corepack &> /dev/null; then
        echo "  Installing pnpm via corepack..."
        corepack enable 2>/dev/null || true
        corepack prepare pnpm@10.33.0 --activate 2>/dev/null || true
      fi
      if ! command -v pnpm &> /dev/null && command -v npm &> /dev/null; then
        echo "  Installing pnpm via npm..."
        npm install -g pnpm@10.33.0
      fi
    fi
    if ! command -v pnpm &> /dev/null; then
      echo "  ⚠️  pnpm not found and could not be installed. Install manually: https://pnpm.io/installation"
      exit 1
    fi
    echo "  ✅ pnpm found: $(pnpm --version)"
    echo "  📦 Installing UI dependencies..."
    cd "$PROJECT_ROOT/apps/ui"
    pnpm install
    echo "  🎭 Installing Playwright browsers..."
    pnpm exec playwright install chromium || echo "  ⚠️  Playwright browser install failed (may work in CI)"
    cd "$PROJECT_ROOT"

    # Docs dependencies
    echo ""
    echo "📚 Docs setup:"
    echo "  📦 Installing docs dependencies..."
    cd "$PROJECT_ROOT/apps/docs"
    pnpm install
    cd "$PROJECT_ROOT"

    echo ""
    echo "✅ All development dependencies ready!"
    ;;

  upload-agents)
    echo "📤 Uploading example agents..."
    API_URL="${API_URL:-http://localhost:${API_PORT}}"
    EXAMPLES_DIR="$PROJECT_ROOT/examples/agents"

    # Check API is healthy
    if ! curl -s "$API_URL/health" > /dev/null 2>&1; then
      echo "❌ API not reachable at $API_URL"
      echo "   Start the server first: just server"
      exit 1
    fi

    # Check for jq
    if ! command -v jq &> /dev/null; then
      echo "❌ jq is required but not installed"
      echo "   Install with: apt-get install jq (or brew install jq)"
      exit 1
    fi

    # Build CLI if needed, honoring the configured shared build cache.
    cli_target_dir="${CARGO_TARGET_DIR:-$PROJECT_ROOT/target}"
    if [[ -f "$cli_target_dir/release/everruns" ]]; then
      CLI_PATH="$cli_target_dir/release/everruns"
    elif [[ -f "$cli_target_dir/debug/everruns" ]]; then
      CLI_PATH="$cli_target_dir/debug/everruns"
    else
      echo "📦 Building everruns CLI..."
      cargo build -p everruns-cli --release
      CLI_PATH="$cli_target_dir/release/everruns"
    fi

    # Reuse CLI authentication and API routing for package operations.
    agents_api_url="${API_URL%/}/api"
    existing_agents=$("$CLI_PATH" --api-url "$agents_api_url" agents list --output json | jq -r '.data[].name')

    # Upload all example agents
    uploaded=0
    skipped=0
    failed=0
    for agent_file in "$EXAMPLES_DIR"/*/agent.toml; do
      if [[ ! -f "$agent_file" ]]; then
        continue
      fi

      display_name=$("$CLI_PATH" agents validate "$(dirname "$agent_file")" --output json | jq -er '.name')

      if echo "$existing_agents" | grep -Fxq "$display_name"; then
        echo "   ⏭️  Skipping '$display_name' (already exists)"
        skipped=$((skipped + 1))
        continue
      fi

      echo "   🌱 Creating '$display_name'..."
      if "$CLI_PATH" --api-url "$agents_api_url" agents import "$(dirname "$agent_file")" --quiet; then
        echo "      ✅ Created"
        uploaded=$((uploaded + 1))
      else
        echo "      ❌ Failed to create"
        failed=$((failed + 1))
      fi
    done

    echo ""
    echo "📊 Upload complete: $uploaded created, $skipped skipped, $failed failed"
    if [[ "$failed" -gt 0 ]]; then
      exit 1
    fi
    ;;

  seed)
    exec "$PROJECT_ROOT/scripts/patch-provider-keys.sh" "$@"
    ;;

  *)
    echo "Usage: $0 {init|upload-agents|seed}"
    exit 1
    ;;
esac
