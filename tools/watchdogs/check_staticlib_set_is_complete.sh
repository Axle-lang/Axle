#!/usr/bin/env bash
# Require every build line that assembles the Axle archives to name all of them.
#
# The compiler passes every staticlib `axle_common::abi::libraries` declares
# on every link line and refuses to build without any of them. A CI job or a
# repository recipe that builds the set by hand therefore has to build the
# whole set — and the set is exactly what gets forgotten: when the TLS archive
# became mandatory, the job that made it so updated one build file and left
# five others naming two archives, so every harness that links a program
# (`EXPECTED_EXIT` samples, `axle bench`) failed with `RuntimeLibNotFound`.
#
# The rule: a `cargo build` line that names AT LEAST TWO of the archive stems
# as `-p <stem>` is building the set, and must name every stem. A line that
# names one is a targeted rebuild (`cargo build -p axle_runtime` after a
# runtime edit) and is left alone. The stems are read from the SSOT, not
# carried here, so the fourth archive makes this gate demand four.
#
# Scanned: CI definitions (`.github/`, `.gitlab/`), the repository-root `.md`
# files, `crates/**/*.md`, `docs/`, `docs/internal/`, `.claude/rules/` — and
# `Cargo.toml`, whose profile comments carry recipes too. A comment is not
# stripped here, on purpose: rule 1 polices *recipes a human copies*, and a
# `.md` paragraph and a `# cargo build …` line above a profile are the same
# thing. `[profile.release-libs]` documented itself with a two-of-four line
# that no rule read — rule 1 did not scan the file, and rule 2 strips comments
# because prose does not ship.
# Not scanned: `.claude/roadmap/` (the ledger quotes the wrong form on
# purpose), `.claude/audit/` (dated records), and this suite's own fixtures.

set -uo pipefail

ROOT="${1:-$(pwd)}"
# `.claude/worktrees/` holds agent checkouts of the whole repository, fixtures
# included; both scans prune it so the gate reads this tree only.
GATE="check_staticlib_set_is_complete"
SSOT="crates/0-base/axle_common/src/abi/libraries.rs"

[ -f "$ROOT/$SSOT" ] || { echo "${GATE}: SKIPPED — no ${SSOT} under ${ROOT}"; exit 0; }

mapfile -t STEMS < <(sed -n 's/^pub const [A-Z_]*_STEM: &str = "\([a-z_]*\)";$/\1/p' "$ROOT/$SSOT")
if [ "${#STEMS[@]}" -lt 2 ]; then
    echo "${GATE}: FAIL — read ${#STEMS[@]} archive stem(s) from ${SSOT}; the *_STEM constants moved or were respelled"
    exit 1
fi

# Files whose build lines are allowed to name a strict subset of the set,
# each with the reason the line does not link anything.
#   .gitlab/ci/fuzz.yml, .github/workflows/fuzz.yml — want only the two build.rs
#                         producers of *_meta.bin seeds; they never link a program.
ALLOWLIST=(
    ".gitlab/ci/fuzz.yml"
    ".github/workflows/fuzz.yml"
)

is_allowed() {
    local rel="$1"
    for a in "${ALLOWLIST[@]}"; do
        [ "$rel" = "$a" ] && return 0
    done
    return 1
}

in_scope() {
    local rel="$1"
    case "$rel" in
        tools/watchdogs/fixtures/*|.claude/roadmap/*|.claude/audit/*) return 1 ;;
        .github/*|.gitlab/*) return 0 ;;
        Cargo.toml|*/Cargo.toml) return 0 ;;
        *.md)
            case "$rel" in
                */*) case "$rel" in crates/*|docs/*|docs/internal/*|.claude/rules/*) return 0 ;; *) return 1 ;; esac ;;
                *) return 0 ;;
            esac ;;
        *) return 1 ;;
    esac
}

violations=""
while IFS= read -r rel; do
    in_scope "$rel" || continue
    is_allowed "$rel" && continue
    while IFS= read -r hit; do
        [ -n "$hit" ] || continue
        lineno="${hit%%:*}"
        line="${hit#*:}"
        named=0
        for stem in "${STEMS[@]}"; do
            # A here-string, never a pipe into `grep -q`: under `pipefail` a
            # producer still writing when grep has matched and left takes
            # SIGPIPE, and the pipeline then reports the archive missing.
            if grep -Eq -- "(^|[[:space:]])-p[[:space:]]+${stem}([^A-Za-z0-9_]|$)" <<<"$line"; then
                named=$((named + 1))
            fi
        done
        if [ "$named" -ge 2 ] && [ "$named" -lt "${#STEMS[@]}" ]; then
            violations+="    ${rel}:${lineno}: ${line}"$'\n'
        fi
    done < <(grep -nE 'cargo([[:space:]]+\+[^[:space:]]+)?([[:space:]]+xwin)?[[:space:]]+build([[:space:]]|$)' "$ROOT/$rel" 2>/dev/null)
done < <(cd "$ROOT" && find . \( -path './target' -o -path './web/node_modules' -o -path './.git' -o -path './.claude/worktrees' \) -prune -o \( -name '*.yml' -o -name '*.yaml' -o -name '*.md' -o -name 'Cargo.toml' \) -type f -printf '%P\n')

# Drop the comment forms the scanned manifests use: `#` for TOML/YAML and
# `<!-- … -->` for WiX. Line-based, so a block comment's opening and closing
# lines go and its body does not — enough for the paragraph shapes here, and
# the direction it errs is toward reporting, never toward silence.
strip_comments() {
    sed -e 's/<!--.*-->//' -e '/<!--/,/-->/d' -e 's/[[:space:]]*#.*$//' "$1" 2>/dev/null
}

# ── Rule 2: a job that *ships* the archives ships all of them ───────────────
#
# Building the set is not the same duty as publishing it, and the second is the
# one that reached users: the release job built the fourth archive and copied
# three, so every `axle build` against the published toolchain failed at
# `RuntimeLibNotFound`. Rule 1 could not see it — it reads `cargo build` lines
# and counts `-p` flags, and a `cp` line carries neither.
#
# Counted per file rather than per line, because one `cp` names one archive:
# the question is whether a job that copies any of them copies all of them.
#
# **A CI job is not the only thing that ships.** An installer manifest does
# too, and it reaches users by a path no pipeline exercises: nothing in CI
# installs a package and compiles with it, so a `.deb` whose `assets` names
# two archives and a `.msi` whose `<File>` list names two are both green
# forever and both hand the user a toolchain that fails on its first build.
# Scanning `*.yml` alone missed exactly that — hence `Cargo.toml`
# (cargo-deb's `[package.metadata.deb] assets`) and the WiX sources.
copy_violations=""
while IFS= read -r rel; do
    named=0
    missing=""
    # Prose does not ship. A profile comment naming two archives, or a
    # header paragraph naming three, would otherwise be counted as a
    # shipping list and make this gate cry wolf on a file that publishes
    # nothing — which is how a gate gets switched off. Stripped once, then
    # read through a here-string: the same `grep -q` SIGPIPE race as above,
    # which is how a complete manifest was reported two archives short on a
    # loaded runner.
    stripped="$(strip_comments "$ROOT/$rel")"
    for stem in "${STEMS[@]}"; do
        if grep -Eq -- "(lib${stem}\.a|${stem}\.lib)([^A-Za-z0-9_]|$)" <<<"$stripped"; then
            named=$((named + 1))
        else
            missing="${missing} ${stem}"
        fi
    done
    if [ "$named" -ge 2 ] && [ "$named" -lt "${#STEMS[@]}" ]; then
        copy_violations+="    ${rel}: ships ${named} of ${#STEMS[@]} archives, missing:${missing}"$'\n'
    fi
done < <(cd "$ROOT" && find . \( -path './target' -o -path './web/node_modules' -o -path './.git' -o -path './.claude/worktrees' -o -path './tools/watchdogs/fixtures' \) -prune -o \( -name '*.yml' -o -name '*.yaml' -o -name 'Cargo.toml' -o -name '*.wxs' -o -name '*.wxs.in' \) -type f -printf '%P\n')

if [ -n "$copy_violations" ]; then
    echo "${GATE}: FAIL — a job publishes the Axle archives and leaves one out"
    printf '%s' "$copy_violations"
    echo "    A toolchain that ships a subset compiles nothing: the compiler passes"
    echo "    every one of ${STEMS[*]} on each link line and refuses without any."
    exit 1
fi

if [ -n "$violations" ]; then
    echo "${GATE}: FAIL — a build line assembles the Axle archives and leaves one out"
    printf '%s' "$violations"
    echo "    The linker takes every one of: ${STEMS[*]}. A line that builds the set"
    echo "    builds the whole set (a single -p <stem> is a targeted rebuild and is fine)."
    exit 1
fi

echo "${GATE}: OK (every line that builds or ships the archives names all of: ${STEMS[*]})"
