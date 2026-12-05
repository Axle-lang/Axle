#!/usr/bin/env bash
# Builds the four staticlibs the compiler links into every Axle program.
#
# # Why this is a script and not a cargo alias
#
# Three things have to hold at once, and none of them fits in `Cargo.toml`:
#
# 1. **`-Zbuild-std` is nightly-only**, so these archives are built by a
#    *different* toolchain than the rest of the repository. The nightly is
#    dated, never `nightly`: an undated one moves, and the day rustc's LLVM
#    passes 21 the archives' bitcode stops being readable by the linked
#    LLVM 21 and cross-language LTO breaks — silently, because a native COFF
#    link keeps working. `check_toolchain_llvm_matches.sh` holds that.
# 2. **The panic strategy cannot live in the profile.** `panic =
#    "immediate-abort"` requires `cargo-features` in the root manifest, which
#    makes the manifest unparseable by stable cargo — `cargo metadata`
#    included, so rust-analyzer and every third-party tool would need nightly
#    too. Passing it as a flag keeps the manifest readable by both.
# 3. **`--target` stops cargo propagating `.cargo/config.toml` rustflags to
#    build scripts**, and `axle_runtime`'s build script links LLVM (`/MT`).
#    Without `+crt-static` on the host side it fails at
#    `/failifmismatch: RuntimeLibrary`. Hence the `[host]` config below.
#
# `RUSTFLAGS` would *replace* the config's rustflags rather than add to them,
# which is what drops `+crt-static` and the SDK `-L` paths; they are repeated
# here for that reason.
set -euo pipefail
cd "$(dirname "$0")/../.."

TOOLCHAIN="${AXLE_LIBS_TOOLCHAIN:-nightly-2026-01-15}"
# `cargo` on a Windows host; `cargo xwin` when CI cross-builds the MSVC target
# from Linux. Word-split deliberately — it is a command, not a path.
CARGO="${AXLE_LIBS_CARGO:-cargo}"
# rustup's proxy strips a leading `+toolchain` only when it is argv[1]. With
# `AXLE_LIBS_CARGO="cargo xwin"` the toolchain must land *between* the two
# words — `cargo +tc xwin build`, never `cargo xwin +tc build`, which hands
# `+tc` to cargo-xwin's own parser as an unknown subcommand.
CARGO_BIN="${CARGO%% *}"
CARGO_REST="${CARGO#"$CARGO_BIN"}"
PROFILE="${AXLE_LIBS_PROFILE:-release-libs}"
HOST_TRIPLE="$(rustc "+$TOOLCHAIN" -vV | sed -n 's/^host: //p')"

# `-Zbuild-std` needs an explicit `--target` — it cannot rebuild `std` for the
# host unit — which is also why the output lands in
# `target/<triple>/<profile>/` and not `target/<profile>/`.
#
# Defaulted to the host rather than to a triple: the bare `tools/scripts/build-libs.sh`
# CLAUDE.md documents has to work wherever it is run, and hard-coding
# `x86_64-pc-windows-msvc` made it an MSVC cross-build on a Linux box. CI names
# its own (`AXLE_LIBS_TARGET=x86_64-unknown-linux-gnu`).
TARGET="${AXLE_LIBS_TARGET:-$HOST_TRIPLE}"

# The set is declared once, in `axle_common::abi::libraries`; this line is
# held to the whole set by `check_staticlib_set_is_complete.sh`.
PKGS="-p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor"

# The target's own rustflags, read from `.cargo/config.toml` rather than
# repeated here. `CARGO_ENCODED_RUSTFLAGS` *replaces* that table instead of
# adding to it, so anything the config sets — `+crt-static`, the SDK `-L`
# paths — must be carried across or it is silently dropped, and the
# `/failifmismatch: RuntimeLibrary` that follows names neither. Reading them
# keeps one copy: the config stays the one place the SDK version is edited.
# Answers nothing — not a failure — for a target the config does not mention:
# a Linux host has no `[target.<its triple>]` section, and `grep`'s exit 1 under
# `set -o pipefail` would otherwise kill this script with an empty log. Both
# bracket spellings are matched; cargo accepts `[target."triple"]` too, and a
# pattern that missed it would drop the flags **silently** — the one outcome
# this function exists to prevent.
config_rustflags_for() {
    sed -n "/^\[target\.\"\?$1\"\?\]/,/^\[/p" .cargo/config.toml 2>/dev/null \
        | sed -n '/rustflags *= *\[/,/^]/p' \
        | { grep -oE '"[^"]*"' || true; } | tr -d '"'
}

# Read into an array so a path with spaces ("Program Files (x86)") stays one
# argument, then join with `\x1f` — cargo's separator for the encoded form,
# and the only shape such a path survives.
TARGET_FLAGS=()
while IFS= read -r line; do
    [ -n "$line" ] && TARGET_FLAGS+=("$line")
done <<EOF
$(config_rustflags_for "$TARGET")
EOF
# The panic strategy that strips `std`'s reporter out of the shipped archives.
TARGET_FLAGS+=("-Zunstable-options" "-Cpanic=immediate-abort")

encoded=""
for f in "${TARGET_FLAGS[@]}"; do
    if [ -z "$encoded" ]; then encoded="$f"; else encoded="$encoded$(printf '\037')$f"; fi
done
CARGO_ENCODED_RUSTFLAGS="$encoded"
export CARGO_ENCODED_RUSTFLAGS

# The build scripts are the host's, and `--target` stops cargo handing them the
# table above — so `axle_runtime`'s, which links LLVM (`/MT`), loses
# `+crt-static` and dies on `/failifmismatch: RuntimeLibrary`. Give them the
# host's own flags, and **not** the panic strategy: a build script is a host
# tool, not a shipped archive.
HOST_FLAGS="$(config_rustflags_for "$HOST_TRIPLE" | sed "s/.*/'&'/" | paste -sd, -)"

if [ -n "$HOST_FLAGS" ]; then
    exec "$CARGO_BIN" "+$TOOLCHAIN" $CARGO_REST build --profile "$PROFILE" --target "$TARGET" \
        -Z build-std=std,panic_abort \
        -Z host-config -Z target-applies-to-host \
        --config 'target-applies-to-host=false' \
        --config "host.rustflags=[$HOST_FLAGS]" \
        $PKGS "$@"
else
    exec "$CARGO_BIN" "+$TOOLCHAIN" $CARGO_REST build --profile "$PROFILE" --target "$TARGET" \
        -Z build-std=std,panic_abort $PKGS "$@"
fi
