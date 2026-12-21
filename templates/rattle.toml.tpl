[policy]
default_scope = "pub"                # "pub" | "pub_crate" | "all"
require_exempt_reason_min_len = 10
banned_exempt_reasons = ["todo", "fixme", "trivial", "none", "n/a", "skip", "later", "temp"]
require_exempt_owner = false
enforce_exempt_expiry = true
warn_tautology = true
deny_tautology = false
purity_denied_methods = ["push", "pop", "insert", "remove", "clear", "write", "send", "set"]
purity_denied_macros = ["println", "eprintln", "print", "eprint", "dbg", "todo", "unimplemented"]

[ratchet]
baseline = "rattle-baseline.json"
allow_growth = false

[paths]
include = ["src/**/*.rs"]
exclude = ["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]
