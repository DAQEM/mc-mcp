#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC_DIR="$REPO_ROOT/.agents/skills"
DEST_DIR="${HOME}/.gemini/config/skills"

mkdir -p "$DEST_DIR"

for skill_dir in "$SRC_DIR"/*/; do
    skill="$(basename "$skill_dir")"
    rm -rf "$DEST_DIR/$skill"
    cp -R "$SRC_DIR/$skill" "$DEST_DIR/$skill"
    echo "Installed $skill -> $DEST_DIR/$skill"
done

echo "Done. Antigravity will now discover all skills across all workspaces."
