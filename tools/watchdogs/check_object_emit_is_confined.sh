#!/usr/bin/env bash
# Confine LLVM's backend invocation to the kernel's one door.
#
# `TargetMachine::write_to_file` is the last step of a compile, and it happily
# writes an object from a module nobody verified: the linker accepts it, the
# build is green, and the first sign is the produced program misbehaving. So
# the write does not stand alone — `axle_codegen_kernel::machine::verify_and_write`
# verifies first and is the only place that names it, and
# `binary/object/machine.rs::write_module` is the only Axle-side caller.
#
# The rule is on the *call*, not on the verification, because that is what
# makes the mistake unwritable. A gate saying "every emit path must verify" has
# nothing to grep: an emit path that reached inkwell on its own is exactly the
# path that has no `verify` line to find. A gate on `write_to_file` catches the
# reaching itself, whatever the caller then did or did not do around it.
#
# The bill: the split-binary path reused the pass pipeline's `TargetMachine`
# and called `write_to_file` on it inline, so every `-O ≥ 1` build of two or
# more codegen units skipped the verification the single-module build does —
# on the one path where the modules are new.
#
# Allowlisted, and why:
#   * `axle_codegen_kernel/src/emit.rs` — the door itself; this IS the home.
#   * comment lines, and inline test modules (a test may drive a machine
#     directly to build the artefact it is about to assert on).

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
CODEGEN="${ROOT}/crates/3-codegen/axle_codegen/src"
KERNEL="${ROOT}/crates/3-codegen/axle_codegen_kernel/src"

# The call, in every shape rustfmt gives it: inline `machine.write_to_file(`,
# the continuation line `.write_to_file(` a broken chain leaves behind, and
# the UFCS spelling `TargetMachine::write_to_file(machine, …)`.
PATTERN='(\.|TargetMachine::)write_to_file[[:space:]]*\('

hits=$( { [[ -d "$CODEGEN" ]] && scan_production_hits "${PATTERN}" "${CODEGEN}"
    [[ -d "$KERNEL" ]] && scan_production_hits "${PATTERN}" "${KERNEL}"; } |
    grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' |
    grep -vE '^[^:]+/axle_codegen_kernel/src/emit\.rs:' || true)

if [[ -n "$hits" ]]; then
    echo "TargetMachine::write_to_file called outside the kernel's emit door:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Emit through 'axle_codegen_kernel::machine::verify_and_write', or — from"
    echo "axle_codegen — through 'binary::write_module', which wraps it with"
    echo "the machine choice and the stage timings. A module written without"
    echo "verification produces an object the linker accepts and the program"
    echo "does not survive, with no diagnostic naming either."
    exit 1
fi

echo "OK: object emission goes through the kernel's emit door."
