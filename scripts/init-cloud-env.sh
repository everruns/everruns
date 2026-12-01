#!/usr/bin/env bash
# Fast initialization for cloud agent environments (Claude Code on web, CI, etc.)
# Installs pre-built binaries instead of compiling from source.
#
# Usage: ./scripts/init-cloud-env.sh
#
# This script installs:
# - just: command runner (see justfile)
# - gh: GitHub CLI (for PR/issue operations)
# - doppler: secrets manager CLI
#
# Run this BEFORE any other commands in a fresh cloud environment.

set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/caddy-version.sh"

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

info() { echo -e "${GREEN}[INFO]${NC} $1"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $1"; }
error() { echo -e "${RED}[ERROR]${NC} $1"; exit 1; }

# Disable incremental compilation — saves ~3 GB, not useful for single builds
export CARGO_INCREMENTAL=0

# Ensure ~/.cargo/bin exists and is in PATH
INSTALL_DIR="${HOME}/.cargo/bin"
mkdir -p "$INSTALL_DIR"
if [[ ":$PATH:" != *":$INSTALL_DIR:"* ]]; then
    export PATH="$INSTALL_DIR:$PATH"
fi

install_just() {
    if command -v just &> /dev/null; then
        info "just already installed: $(just --version)"
        return 0
    fi

    info "Installing just (pre-built binary)..."

    # Detect architecture
    ARCH=$(uname -m)
    case "$ARCH" in
        x86_64)  JUST_ARCH="x86_64" ;;
        aarch64) JUST_ARCH="aarch64" ;;
        *)       error "Unsupported architecture: $ARCH" ;;
    esac

    # Pinned version — the upstream just.systems installer resolves the version
    # through api.github.com/repos/casey/just/releases/latest, and a cloud-agent
    # session scopes the GitHub API to this repository, so that call returns 403
    # and the install fails. Release assets on github.com are not scoped, so
    # pinning and fetching the asset directly is what works here — the same
    # reason gh, caddy and doppler below are pinned.
    JUST_VERSION="1.58.0"
    JUST_SHA256=""
    case "$JUST_ARCH" in
        x86_64)  JUST_SHA256="4a5cc2f53e6f0f8c59092a6cc38291eb729d46a7dd95d3ae582008881b84931d" ;;
        aarch64) JUST_SHA256="748237128c4c40cbdabc65e841d05ceba13cc23a91eaba395495894c1d9764df" ;;
        *)       error "Unsupported architecture for checksum verification: $JUST_ARCH" ;;
    esac

    JUST_TARBALL="just-${JUST_VERSION}-${JUST_ARCH}-unknown-linux-musl.tar.gz"
    JUST_URL="https://github.com/casey/just/releases/download/${JUST_VERSION}/${JUST_TARBALL}"

    # Download and extract
    local temp_dir
    temp_dir=$(mktemp -d)
    trap 'rm -rf -- "${temp_dir:-}"' RETURN EXIT

    info "Downloading just v${JUST_VERSION}..."
    curl -fsSL --connect-timeout 10 --max-time 60 --retry 2 --retry-delay 2 "$JUST_URL" -o "$temp_dir/$JUST_TARBALL"

    info "Verifying just checksum..."
    echo "${JUST_SHA256}  $temp_dir/$JUST_TARBALL" | sha256sum -c - >/dev/null

    tar -xzf "$temp_dir/$JUST_TARBALL" -C "$temp_dir"

    # Install binary
    cp "$temp_dir/just" "$INSTALL_DIR/just"
    chmod +x "$INSTALL_DIR/just"

    if command -v just &> /dev/null; then
        info "just installed: $(just --version)"
    else
        error "Failed to install just"
    fi
}

install_gh() {
    if command -v gh &> /dev/null; then
        info "gh already installed: $(gh --version | head -1)"
        return 0
    fi

    info "Installing gh (GitHub CLI, pre-built binary)..."

    # Detect architecture
    ARCH=$(uname -m)
    case "$ARCH" in
        x86_64)  GH_ARCH="amd64" ;;
        aarch64) GH_ARCH="arm64" ;;
        armv7l)  GH_ARCH="armv6" ;;
        *)       error "Unsupported architecture: $ARCH" ;;
    esac

    # Pinned version — skip GitHub API call to avoid rate limits and hangs
    GH_VERSION="2.63.2"
    # From gh_${GH_VERSION}_checksums.txt in the same release.
    GH_SHA256=""
    case "$GH_ARCH" in
        amd64) GH_SHA256="912fdb1ca29cb005fb746fc5d2b787a289078923a29d0f9ec19a0b00272ded00" ;;
        arm64) GH_SHA256="0f31e2a8549c64b5c1679f0b99ce5e0dac7c91da9e86f6246adb8805b0f0b4bb" ;;
        armv6) GH_SHA256="483c64a4502a56eee1be592e50e6a6ae41663a2f0471c2187dc550c6a3f63696" ;;
        *)     error "Unsupported architecture for checksum verification: $GH_ARCH" ;;
    esac

    GH_TARBALL="gh_${GH_VERSION}_linux_${GH_ARCH}.tar.gz"
    GH_URL="https://github.com/cli/cli/releases/download/v${GH_VERSION}/${GH_TARBALL}"

    # Download and extract
    local temp_dir
    temp_dir=$(mktemp -d)
    trap 'rm -rf -- "${temp_dir:-}"' RETURN EXIT

    info "Downloading gh v${GH_VERSION}..."
    curl -fsSL --connect-timeout 10 --max-time 60 --retry 2 --retry-delay 2 "$GH_URL" -o "$temp_dir/$GH_TARBALL"

    info "Verifying gh checksum..."
    echo "${GH_SHA256}  $temp_dir/$GH_TARBALL" | sha256sum -c - >/dev/null

    tar -xzf "$temp_dir/$GH_TARBALL" -C "$temp_dir"

    # Install binary
    cp "$temp_dir/gh_${GH_VERSION}_linux_${GH_ARCH}/bin/gh" "$INSTALL_DIR/gh"
    chmod +x "$INSTALL_DIR/gh"

    if command -v gh &> /dev/null; then
        info "gh installed: $(gh --version | head -1)"
    else
        error "Failed to install gh"
    fi
}

install_doppler() {
    if command -v doppler &> /dev/null; then
        info "doppler already installed: $(doppler --version 2>/dev/null)"
        return 0
    fi

    info "Installing Doppler CLI (pre-built binary)..."

    # Detect architecture
    ARCH=$(uname -m)
    case "$ARCH" in
        x86_64)  DOP_ARCH="amd64" ;;
        aarch64) DOP_ARCH="arm64" ;;
        *)       error "Unsupported architecture: $ARCH" ;;
    esac

    # Pinned version — skip GitHub API call to avoid rate limits and hangs
    DOP_VERSION="3.75.2"
    DOP_SHA256=""
    case "$DOP_ARCH" in
        amd64) DOP_SHA256="bfc58d21baa3da2e177a74fb7fbbb8529170b560b1363ac5420de56a2786c489" ;;
        arm64) DOP_SHA256="b2cb9e8312a088f5e87bc3c1a4e0bd3162cf8f8aa8ed73adfc08cc50a32e9f4f" ;;
        *)     error "Unsupported architecture for checksum verification: $DOP_ARCH" ;;
    esac

    DOP_TARBALL="doppler_${DOP_VERSION}_linux_${DOP_ARCH}.tar.gz"
    DOP_URL="https://github.com/DopplerHQ/cli/releases/download/${DOP_VERSION}/${DOP_TARBALL}"

    # Download and extract
    local temp_dir
    temp_dir=$(mktemp -d)
    trap 'rm -rf -- "${temp_dir:-}"' RETURN EXIT

    info "Downloading doppler v${DOP_VERSION}..."
    curl -fsSL --connect-timeout 10 --max-time 60 --retry 2 --retry-delay 2 "$DOP_URL" -o "$temp_dir/$DOP_TARBALL"

    info "Verifying doppler checksum..."
    echo "${DOP_SHA256}  $temp_dir/$DOP_TARBALL" | sha256sum -c - >/dev/null

    tar -xzf "$temp_dir/$DOP_TARBALL" -C "$temp_dir"

    # Install binary
    cp "$temp_dir/doppler" "$INSTALL_DIR/doppler"
    chmod +x "$INSTALL_DIR/doppler"

    if command -v doppler &> /dev/null; then
        info "doppler installed: $(doppler --version 2>/dev/null)"
    else
        error "Failed to install doppler"
    fi
}

install_caddy() {
    if caddy_supports_connect_retries; then
        info "caddy already installed: $(caddy version 2>/dev/null)"
        return 0
    fi

    info "Installing Caddy (pre-built binary)..."

    # Detect architecture
    ARCH=$(uname -m)
    case "$ARCH" in
        x86_64)  CADDY_ARCH="amd64" ;;
        aarch64) CADDY_ARCH="arm64" ;;
        *)       error "Unsupported architecture: $ARCH" ;;
    esac

    CADDY_VERSION="2.11.4"
    # Caddy publishes sha512, not sha256, in caddy_${CADDY_VERSION}_checksums.txt.
    # ci.yml's shell-test job verifies the same artifact the same way.
    CADDY_SHA512=""
    case "$CADDY_ARCH" in
        amd64) CADDY_SHA512="8220d1f013b6f27510247b2360c9e0ca9f018feebd82515f07635318b34ff9777ccc8fd0b6e6f2486ce3a33fe389fbb7db12d05baa474f4587509fb4f5ebf1c9" ;;
        arm64) CADDY_SHA512="d5a7c423853c24a799765e0e8210d5c7c22a8f56ed37a3cae2fb9f58be138853c02b4efd6b59d576e6d8c7c0d30b9c1592deeaa6a536ff69bcca23b8c1ea709c" ;;
        *)     error "Unsupported architecture for checksum verification: $CADDY_ARCH" ;;
    esac

    CADDY_TARBALL="caddy_${CADDY_VERSION}_linux_${CADDY_ARCH}.tar.gz"
    CADDY_URL="https://github.com/caddyserver/caddy/releases/download/v${CADDY_VERSION}/${CADDY_TARBALL}"

    # Download and extract
    local temp_dir
    temp_dir=$(mktemp -d)
    trap 'rm -rf -- "${temp_dir:-}"' RETURN EXIT

    info "Downloading caddy v${CADDY_VERSION}..."
    curl -fsSL --connect-timeout 10 --max-time 60 --retry 2 --retry-delay 2 "$CADDY_URL" -o "$temp_dir/$CADDY_TARBALL"

    info "Verifying caddy checksum..."
    echo "${CADDY_SHA512}  $temp_dir/$CADDY_TARBALL" | sha512sum -c - >/dev/null

    tar -xzf "$temp_dir/$CADDY_TARBALL" -C "$temp_dir" caddy

    # Install binary
    cp "$temp_dir/caddy" "$INSTALL_DIR/caddy"
    chmod +x "$INSTALL_DIR/caddy"

    if command -v caddy &> /dev/null; then
        info "caddy installed: $(caddy version 2>/dev/null)"
    else
        error "Failed to install caddy"
    fi
}

configure_gh_repo() {
    # Set default repo for gh CLI (needed when git remote uses local proxy)
    # Extract repo from git remote URL (handles both github.com and proxy URLs)
    local remote_url repo

    remote_url=$(git remote get-url origin 2>/dev/null || echo "")
    if [[ -z "$remote_url" ]]; then
        warn "No git remote found, skipping gh repo configuration"
        return 0
    fi

    # Extract owner/repo from URL patterns:
    # - https://github.com/owner/repo.git
    # - git@github.com:owner/repo.git
    # - http://proxy@127.0.0.1:PORT/git/owner/repo
    if [[ "$remote_url" =~ github\.com[:/]([^/]+/[^/.]+) ]]; then
        repo="${BASH_REMATCH[1]}"
    elif [[ "$remote_url" =~ /git/([^/]+/[^/.]+) ]]; then
        repo="${BASH_REMATCH[1]}"
    else
        warn "Could not extract repo from remote URL: $remote_url"
        return 0
    fi

    # Remove .git suffix if present
    repo="${repo%.git}"

    # Check current default
    local current_default
    current_default=$(gh repo set-default --view 2>/dev/null || echo "")

    if [[ "$current_default" == *"$repo"* ]]; then
        info "gh default repo already set: $repo"
        return 0
    fi

    # gh repo set-default requires a remote pointing to GitHub
    # Add a 'github' remote if origin uses a proxy
    if [[ ! "$remote_url" =~ github\.com ]]; then
        local github_url="https://github.com/${repo}.git"
        if ! git remote get-url github &>/dev/null; then
            info "Adding 'github' remote: $github_url"
            git remote add github "$github_url"
        fi
        # Fetch main branch so github/main ref exists (needed for gh pr merge)
        # Always fetch in case remote exists but was never fetched
        if ! git rev-parse --verify github/main &>/dev/null; then
            info "Fetching main branch from github remote..."
            git fetch github main 2>/dev/null || warn "Failed to fetch github/main"
        fi
        # Use the github remote for set-default
        gh repo set-default github 2>/dev/null && info "gh default repo set: $repo" || warn "Failed to set default repo"
    else
        gh repo set-default "$repo" 2>/dev/null && info "gh default repo set: $repo" || warn "Failed to set default repo"
    fi
}


configure_gh_auth() {
    if ! command -v gh &> /dev/null; then
        warn "gh not installed, skipping GitHub auth check"
        return 0
    fi

    # Prefer Doppler-managed token for non-interactive cloud auth.
    if command -v doppler &> /dev/null; then
        if doppler run -- bash -lc 'GH_TOKEN="$GITHUB_TOKEN" gh auth status >/dev/null 2>&1'; then
            info "gh authenticated via Doppler token"
            return 0
        fi
    fi

    # Fallback: direct environment token (if present).
    if [[ -n "${GITHUB_TOKEN:-}" ]]; then
        if GH_TOKEN="$GITHUB_TOKEN" gh auth status >/dev/null 2>&1; then
            info "gh authenticated via GITHUB_TOKEN"
        else
            warn "GITHUB_TOKEN present but gh auth check failed"
        fi
        return 0
    fi

    warn "gh not authenticated. Run: doppler run -- bash -lc 'GH_TOKEN=\"\$GITHUB_TOKEN\" gh auth status'"
}
configure_doppler() {
    if [[ -z "${DOPPLER_TOKEN:-}" ]]; then
        warn "DOPPLER_TOKEN not set, skipping Doppler configuration"
        return 0
    fi

    if ! command -v doppler &> /dev/null; then
        warn "doppler not installed, skipping configuration"
        return 0
    fi

    info "Configuring Doppler (project: everruns-dev, config: dev)..."
    doppler setup --project everruns-dev --config dev --no-interactive 2>/dev/null \
        && info "Doppler configured for everruns-dev/dev" \
        || warn "Failed to configure Doppler"
}

main() {
    echo "================================================"
    echo "  Cloud Environment Initialization"
    echo "  Installing pre-built binaries for fast setup"
    echo "================================================"
    echo ""

    START_TIME=$(date +%s)

    # Install all tools in parallel for faster setup
    install_just & PID_JUST=$!
    install_gh & PID_GH=$!
    install_doppler & PID_DOPPLER=$!
    install_caddy & PID_CADDY=$!

    INSTALL_FAILED=0
    wait $PID_JUST     || INSTALL_FAILED=1
    wait $PID_GH       || INSTALL_FAILED=1
    wait $PID_DOPPLER  || INSTALL_FAILED=1
    wait $PID_CADDY    || INSTALL_FAILED=1

    if [[ "$INSTALL_FAILED" -eq 1 ]]; then
        error "One or more tool installs failed"
    fi
    configure_gh_repo
    configure_doppler
    configure_gh_auth

    END_TIME=$(date +%s)
    ELAPSED=$((END_TIME - START_TIME))

    echo ""
    echo "================================================"
    info "Cloud environment ready in ${ELAPSED}s"
    echo ""
    echo "Installed tools:"
    echo "  - just $(just --version 2>/dev/null || echo '(not in PATH)')"
    echo "  - gh $(gh --version 2>/dev/null | head -1 || echo '(not in PATH)')"
    echo "  - doppler $(doppler --version 2>/dev/null || echo '(not in PATH)')"
    echo "  - caddy $(caddy version 2>/dev/null || echo '(not in PATH)')"
    echo ""
    echo "Next steps:"
    echo "  just --list              # See available commands"
    echo "  just init                # Full dev environment setup (for local dev)"
    echo "  See AGENTS.md            # Canonical coding-agent startup command"
    echo "  doppler run -- bash -lc 'GH_TOKEN=\"\$GITHUB_TOKEN\" gh auth status'"
    echo "================================================"
}

main "$@"
