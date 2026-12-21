#!/bin/sh
set -eu

MODE="${1:-both}"
SRC_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"

install_antigravity() {
    DEST="${HOME}/.gemini/config/plugins/rattle-contracts"
    mkdir -p "$DEST/skills/rattle-contracts" "$DEST/rules"
    cp "$SRC_DIR/plugin.json" "$DEST/plugin.json"
    cp "$SRC_DIR/README.md" "$DEST/README.md"
    cp "$SRC_DIR/rules/AGENTS.md" "$DEST/rules/AGENTS.md"
    cp "$SRC_DIR/skills/rattle-contracts/SKILL.md" "$DEST/skills/rattle-contracts/SKILL.md"
    printf 'Installed Antigravity plugin -> %s\n' "$DEST"
}

install_claude() {
    DEST="${HOME}/.claude/skills/rattle-contracts"
    mkdir -p "$DEST"
    cp "$SRC_DIR/skills/rattle-contracts/SKILL.md" "$DEST/SKILL.md"
    printf 'Installed Claude Code skill -> %s\n' "$DEST"
}

case "$MODE" in
    antigravity) install_antigravity ;;
    claude) install_claude ;;
    both)
        install_antigravity
        install_claude
        ;;
    *)
        printf 'Usage: sh %s [antigravity|claude|both]\n' "$0" >&2
        exit 1
        ;;
esac
