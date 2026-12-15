#!/usr/bin/env bash
# Docs operations: dev, build

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

cmd="${1:-}"
DOCS_DIR="$PROJECT_ROOT/apps/docs"

case "$cmd" in
  dev)
    echo "📚 Starting docs development server..."
    cd "$DOCS_DIR"
    pnpm run dev
    ;;

  build)
    echo "🔨 Building docs for production..."
    cd "$DOCS_DIR"
    pnpm run check && pnpm run build
    echo "✅ Docs build complete!"
    ;;

  *)
    echo "Usage: $0 {dev|build}"
    exit 1
    ;;
esac
