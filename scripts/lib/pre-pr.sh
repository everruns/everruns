#!/usr/bin/env bash
# Pre-PR checks: validates code is ready for pull request

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

echo "🔍 Running pre-PR checks..."
echo ""
FAILED=0

# 0. Check branch is rebased on latest main
echo "0️⃣  Checking branch is rebased on main..."
if git fetch origin main --quiet 2>/dev/null; then
  MAIN_HEAD=$(git rev-parse origin/main 2>/dev/null)
  MERGE_BASE=$(git merge-base HEAD origin/main 2>/dev/null)
  if [ "$MAIN_HEAD" = "$MERGE_BASE" ]; then
    echo "   ✅ Branch is rebased on latest main"
  else
    echo "   ⚠️  Branch is not rebased on latest main"
    echo "      Run: git fetch origin main && git rebase origin/main"
    echo "      (This is a warning, not blocking)"
  fi
else
  echo "   ⚠️  Could not fetch origin/main (offline or no remote)"
fi
echo ""

# 1. Shared pre-push checks (formatting, clippy, Cargo.lock, UI fmt/lint, migrations, repo guards)
echo "1️⃣  Running shared pre-push checks..."
if bash "$PROJECT_ROOT/scripts/lib/pre-push.sh"; then
  echo "   ✅ Pre-push checks passed"
else
  echo "   ❌ Pre-push checks failed"
  FAILED=1
fi
echo ""

# 2. Rust tests
echo "2️⃣  Running Rust tests..."
if cargo test --all-features --lib --bins; then
  echo "   ✅ Rust tests passed"
else
  echo "   ❌ Rust tests failed"
  FAILED=1
fi
echo ""

# 3. UI build
echo "3️⃣  Building UI..."
cd "$PROJECT_ROOT/apps/ui"
if pnpm run build; then
  echo "   ✅ UI build passed"
else
  echo "   ❌ UI build failed"
  FAILED=1
fi
cd "$PROJECT_ROOT"
echo ""

# 4. OpenAPI spec freshness
echo "4️⃣  Checking OpenAPI spec freshness..."
TEMP_SPEC=$(mktemp)
TEMP_ERR=$(mktemp)
if cargo run --locked -p everruns-server --features openapi --bin export-openapi > "$TEMP_SPEC" 2> "$TEMP_ERR"; then
  node scripts/canonicalize-openapi.mjs "$TEMP_SPEC"
  if diff -q "$PROJECT_ROOT/docs/api/openapi.json" "$TEMP_SPEC" > /dev/null 2>&1; then
    echo "   ✅ OpenAPI spec is up to date"
  else
    echo "   ❌ OpenAPI spec is out of date!"
    echo "      Run: ./scripts/export-openapi.sh"
    FAILED=1
  fi
else
  sed 's/^/   /' "$TEMP_ERR"
  echo "   ❌ Failed to generate OpenAPI spec"
  FAILED=1
fi
rm -f "$TEMP_SPEC" "$TEMP_ERR"
echo ""

# 5. Docs build
echo "5️⃣  Building docs..."
cd "$PROJECT_ROOT/apps/docs"
if pnpm run check && pnpm run build; then
  echo "   ✅ Docs build passed"
else
  echo "   ❌ Docs build failed"
  FAILED=1
fi
cd "$PROJECT_ROOT"
echo ""

# Summary
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
if [ $FAILED -eq 0 ]; then
  echo "✅ All pre-PR checks passed!"
  echo "   Ready to create a pull request."
else
  echo "❌ Some checks failed. Please fix the issues above."
  exit 1
fi
