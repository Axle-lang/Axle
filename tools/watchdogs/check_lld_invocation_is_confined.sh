#!/usr/bin/env bash
# Confine the linker's invocation to the kernel's one door.
#
# LLD is linked into the compiler and called in-process, through
# `axle_codegen_kernel::machine::lld_link`. That door is what makes two
# properties hold at once: nothing unwinds across the C++ boundary (the shim
# catches), and a linker that has declared its state spent is never called
# again (the door's poison flag). Both are properties of *the call*, so a
# second caller reaching the C symbol on its own has neither, and nothing
# about the resulting build looks wrong until a link silently runs on corrupt
# state.
#
# The rule is therefore on the call, not on the guarding around it — the same
# argument `check_object_emit_is_confined.sh` makes for `write_to_file`. A gate
# saying "every link must go through the poison check" has nothing to grep: a
# path that reached the shim directly is exactly the path with no check to find.
#
# Two rules, because there are two ways back to a subprocess:
#
#   1. `axle_lld_link_*` — the shim's C symbol — is named only in the door.
#   2. no `Command::new` in codegen names a linker binary. Spawning `lld-link`
#      again would work on the maintainer's machine and reintroduce, silently,
#      the `PATH` requirement the in-process link exists to remove: a user
#      without LLD installed would get "program not found" from a compiler that
#      contains a linker.
#
# Allowlisted, and why:
#   * `axle_codegen_kernel/src/lld.rs` — the door itself; this IS the home.
#   * comment lines, and inline test modules.
#   * `cc / gcc / clang` on the Unix path: that driver is not a linker, it is
#     what supplies `crt1.o`, the dynamic loader and the sysroot search paths.
#     Replacing it with an in-process `lld::elf::link` would mean synthesising
#     all three, which Axle does not do — see `binary/linker.rs`'s header.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
CODEGEN="${ROOT}/crates/3-codegen/axle_codegen/src"
KERNEL="${ROOT}/crates/3-codegen/axle_codegen_kernel/src"
GATE="check_lld_invocation_is_confined"

# Rule 1: the shim's symbol, in every shape — the `unsafe extern` declaration
# and the call, which rustfmt may leave on a line of its own after a broken
# argument list.
SYMBOL='axle_lld_link_[a-z]+'
# Rule 2: a linker binary handed to `Command::new`.
#
# Read over a **joined window** rather than a line. `scan_production_hits`
# greps line by line and `[[:space:]]` never spans a newline, so once rustfmt
# puts the argument on its own line the call reads
#
#     Command::new(
#         "lld-link",
#     )
#
# and a line-shaped pattern sees neither half — which is the shape the
# formatter produces on its own for a long call. The rule has to be written
# against what the file looks like after `cargo fmt`, not before.
#
# Bracket expressions rather than backslash escapes — `[(]` and `[.]` need
# no escaping at all, so the pattern survives the shell, the `-v` assignment
# and awk's own escape processing unchanged. A `\(` here does not.
SPAWN='Command::new[[:space:]]*[(][[:space:]]*"?[^")]*(lld-link|ld[.]lld)'

# Emit `file:line:joined` for every three-line window whose join matches, so
# the result goes through the same production filter a plain grep's would.
scan_joined_window() {
    local pattern="$1" root="$2"
    [[ -d "$root" ]] || return 0
    find "$root" -name '*.rs' -type f -print0 2>/dev/null |
        xargs -0 -r awk -v pat="$pattern" '
            FNR == 1 { p2 = ""; p1 = "" }
            {
                joined = p2 " " p1 " " $0
                if (joined ~ pat) printf "%s:%d:%s\n", FILENAME, (FNR >= 2 ? FNR - 2 : 1), joined
                p2 = p1; p1 = $0
            }' 2>/dev/null
}

status=0

symbol_hits=$( { [[ -d "$CODEGEN" ]] && scan_production_hits "${SYMBOL}" "${CODEGEN}"
    [[ -d "$KERNEL" ]] && scan_production_hits "${SYMBOL}" "${KERNEL}"; } |
    grep -vE '^[^:]+:[0-9]+:[[:space:]]*(//|\*)' |
    grep -vE '^[^:]+/axle_codegen_kernel/src/lld\.rs:' || true)

if [[ -n "$symbol_hits" ]]; then
    echo "${GATE}: FAIL — the LLD shim is reached outside the kernel's door:"
    printf '%s\n' "$symbol_hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Link through 'axle_codegen_kernel::machine::lld_link'. Reaching the shim"
    echo "directly skips the poison flag that stops a second link running on"
    echo "state LLD has already declared spent — an image nothing reports as"
    echo "suspect."
    status=1
fi

spawn_hits=$( { scan_joined_window "${SPAWN}" "${CODEGEN}"
    scan_joined_window "${SPAWN}" "${KERNEL}"; } |
    filter_production_hits |
    grep -vE '^[^:]+:[0-9]+:[[:space:]]*(//|\*)' || true)

if [[ -n "$spawn_hits" ]]; then
    echo "${GATE}: FAIL — a linker binary is spawned as a subprocess:"
    printf '%s\n' "$spawn_hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "LLD is linked into this compiler; call it through"
    echo "'axle_codegen_kernel::machine::lld_link'. Spawning it again puts lld-link"
    echo "back on the user's PATH as a requirement, which is the whole thing"
    echo "the in-process link removes."
    status=1
fi

if [[ "$status" -eq 0 ]]; then
    echo "${GATE}: OK (the linker is reached through the kernel's door alone)."
fi
exit "$status"
