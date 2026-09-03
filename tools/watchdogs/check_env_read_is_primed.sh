#!/usr/bin/env bash
# The environment-read gate — keep every `getenv` in the runtime on the one
# thread that exists before a thread is created.
#
# `axle_runtime::os_env` hands back a value copied out of a pointer that
# points *into* the environment table. `setenv` / `putenv` / `unsetenv` free
# the string they replace and may reallocate the table itself, and they take
# no lock a reader could join — `std::env::set_var` serialises against its own
# internal lock precisely because there is nothing else to serialise against.
# A read racing a write is a use-after-free, and it is silent: the bytes are
# usually still there.
#
# The race is removed rather than guarded. `os_thread::spawn` forces both
# readers to their cached answer *before* it creates a thread, so every query
# in the process runs while there is exactly one. That is a property of the
# **call sites**, not of `os_env`: a third caller anywhere else would read the
# environment at whatever later moment it first runs, from whichever thread
# reached it first, and nothing inside `os_env` could tell.
#
# So this gate is on who calls, and it is two rules:
#
#   1. `os_env::is_set` / `os_env::read_ascii` are called from the two primed
#      readers and nowhere else.
#   2. `os_thread::spawn` still primes both. A reader that is no longer primed
#      is the same defect with the call site left in place.

set -euo pipefail

ROOT="${1:-$(pwd)}"
RUNTIME="${ROOT}/crates/4-runtime/axle_runtime/src"
GATE="check_env_read_is_primed"

[ -d "$RUNTIME" ] || { echo "${GATE}: SKIPPED — no axle_runtime at ${RUNTIME}"; exit 0; }

# The two readers, each of which caches its answer. A file added here must
# also be primed by `os_thread::spawn`, or rule 2 below is what fails.
ALLOWED_READERS="exception/verbose.rs host/llc.rs"

status=0

# ── Rule 1: no third caller ─────────────────────────────────────────────────
# Both spellings of a reader: the qualified call, and a `use` that imports the
# module or a name out of it and then calls it bare.
hits=$(grep -rn --include='*.rs' -E 'os_env::[{[:space:]]*(is_set|read_ascii)|use[^;]*os_env(::|;)' "$RUNTIME" || true)
while IFS= read -r hit; do
    [ -n "$hit" ] || continue
    file="${hit%%:*}"
    rel="${file#"$RUNTIME"/}"
    # The seam's own module and its tests describe the call, they do not make it.
    case "$rel" in ffi/os_env.rs) continue ;; esac
    allowed=0
    for ok in $ALLOWED_READERS; do
        [ "$rel" = "$ok" ] && allowed=1
    done
    if [ "$allowed" -eq 0 ]; then
        echo "${GATE}: FAIL — ${rel} reads the environment outside the primed readers"
        echo "    ${hit}"
        echo "    Either cache it in one of: ${ALLOWED_READERS}, or prime it from os_thread::spawn."
        status=1
    fi
done <<< "$hits"

# ── Rule 2: spawn still primes both ─────────────────────────────────────────
SPAWN="${RUNTIME}/concurrency/os_thread.rs"
for reader in "verbose::prime" "llc::prime"; do
    if ! grep -q "${reader}()" "$SPAWN" 2>/dev/null; then
        echo "${GATE}: FAIL — os_thread.rs no longer calls ${reader}()"
        echo "    A reader that is not primed queries the environment from whichever"
        echo "    thread reaches it first, which is the use-after-free this gate closes."
        status=1
    fi
done

if [ "$status" -eq 0 ]; then
    echo "${GATE}: OK (every environment read is primed before the first spawn)"
fi
exit "$status"
