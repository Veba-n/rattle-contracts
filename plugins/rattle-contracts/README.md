# `rattle-contracts` Agent Plugin (Antigravity & Claude Code)

One-unit skill and rule bundle for driving [`rattle-contracts`](https://github.com/Veba-n/rattle-contracts) (`v0.5.0`) inside AI coding agents.

## Claude Code (Marketplace Install)

```text
/plugin marketplace add Veba-n/rattle-contracts
/plugin install rattle-contracts@rattle-contracts
```

## Antigravity (or Standalone Claude Skill)

From a clone of this repository:

```sh
sh plugins/rattle-contracts/install.sh antigravity   # ~/.gemini/config/plugins/rattle-contracts
sh plugins/rattle-contracts/install.sh claude        # ~/.claude/skills/rattle-contracts
sh plugins/rattle-contracts/install.sh both          # default
```

## Contents

- `plugin.json` — Antigravity plugin manifest
- `.claude-plugin/plugin.json` — Claude Code plugin manifest
- `skills/rattle-contracts/SKILL.md` — shared workflow skill (`init`, `baseline`, `check`, `verify`, `map`, `diff`, `proptest`, `kani`, DSL rules)
- `rules/AGENTS.md` — always-on Antigravity guardrails when enabled (active only in Rust repos using `rattle-contracts` / `rattle.toml`)
- `install.sh` — POSIX installer with zero external dependencies
