#!/usr/bin/env bash
set -euo pipefail

# Initialize a self-contained local git workspace for the Beat 5 Release Audit demo.
# Usage: ./setup.sh [target_dir]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TARGET_DIR="${1:-$SCRIPT_DIR/workspace}"

rm -rf "$TARGET_DIR"
mkdir -p "$TARGET_DIR/.forthix" "$TARGET_DIR/fixtures" "$TARGET_DIR/src" "$TARGET_DIR/reports"

cp "$SCRIPT_DIR/.forthix/policy.toml" "$TARGET_DIR/.forthix/policy.toml"
cp "$SCRIPT_DIR/fixtures/issues.json" "$TARGET_DIR/fixtures/issues.json"

cd "$TARGET_DIR"
git init -q

export GIT_AUTHOR_NAME="Release Bot"
export GIT_AUTHOR_EMAIL="release@example.com"
export GIT_COMMITTER_NAME="Release Bot"
export GIT_COMMITTER_EMAIL="release@example.com"

cat > src/sandbox.rs <<'EOF'
// Canonical path guard prior to Landlock confinement.
pub fn check_path(path: &str) -> bool {
    !path.contains("..")
}
EOF
git add .forthix/policy.toml fixtures/issues.json src/sandbox.rs
git commit -q -m "feat(sandbox): enforce canonical path checks on fs.PATCH"

cat > src/verify.rs <<'EOF'
// Capability propagation across nested blocks.
pub fn verify_block() -> bool {
    true
}
EOF
git add src/verify.rs
git commit -q -m "fix(verify): propagate capabilities through nested TRY blocks"

cat > src/mcp.rs <<'EOF'
// Preload policy-allowed saved words from .forthix/words.sqlite.
pub fn preload_words() -> usize {
    0
}
EOF
git add src/mcp.rs
git commit -q -m "feat(mcp): preload policy-allowed saved words from sqlite"

cat > src/repl.rs <<'EOF'
// Nestable /try transactional branches with /commit and /discard.
pub fn try_depth() -> usize {
    0
}
EOF
git add src/repl.rs
git commit -q -m "feat(repl): add nestable /try branches with /commit and /discard"

cat > src/cli.rs <<'EOF'
// Zero-flag policy auto-discovery and inline code execution.
pub fn run_inline() -> bool {
    true
}
EOF
git add src/cli.rs
git commit -q -m "feat(cli): auto-discover policy and support inline code"

cat > README.md <<'EOF'
# Release Audit Demo Workspace

Sample repository for the Forthix compose → verify → save → compose walkthrough.
EOF
git add README.md
git commit -q -m "docs(readme): document zero-flag mcp setup and saved words"

echo "Initialized Beat 5 demo workspace at: $TARGET_DIR"
echo ""
echo "Next steps:"
echo "  cd \"$TARGET_DIR\""
echo "  export FORTHIC_GITHUB_FIXTURE=\"\$PWD/fixtures/issues.json\""
echo "  claude mcp add forthix -- forthix mcp"
echo ""
echo "Or run directly with the CLI:"
echo "  forthix vocab"
