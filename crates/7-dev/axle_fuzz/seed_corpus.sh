#!/usr/bin/env bash
# Seed the cargo-fuzz corpus with the existing compile_pass / compile_fail
# samples. Coverage-guided fuzzing converges much faster when started
# from inputs that already exercise diverse pipeline paths.
#
# Usage (from this directory):
#   bash seed_corpus.sh
#
# Idempotent: re-running it overwrites files in corpus/<target>/ with
# the latest sample contents. cargo-fuzz dedupes by file hash so
# duplicate seeds are harmless.
set -euo pipefail

cd "$(dirname "$0")"
samples_root="../../../tests/samples"

if [[ ! -d "$samples_root" ]]; then
    echo "error: $samples_root not found — run from crates/7-dev/axle_fuzz/" >&2
    exit 1
fi

# Only feed `find` directories that actually exist — `set -e` would
# otherwise abort the whole seed if a subset of the samples tree is
# absent (e.g. a future branch that ships only one side).
sample_dirs=()
[[ -d "$samples_root/compile_pass" ]] && sample_dirs+=("$samples_root/compile_pass")
[[ -d "$samples_root/compile_fail" ]] && sample_dirs+=("$samples_root/compile_fail")
if [[ ${#sample_dirs[@]} -eq 0 ]]; then
    echo "error: neither compile_pass/ nor compile_fail/ under $samples_root" >&2
    exit 1
fi

for target in fuzz_lexer fuzz_parse fuzz_sema fuzz_codegen; do
    corpus="corpus/$target"
    mkdir -p "$corpus"
    count=0
    # Every .axle file under compile_pass / compile_fail is a valid
    # seed for every front-end target — they all stress the lexer
    # first, and the later-stage targets simply gate on the earlier
    # stages succeeding.
    while IFS= read -r -d '' src; do
        # Use a filename derived from the source path so the
        # corpus stays browseable. Strip the leading prefix and
        # replace path separators with underscores.
        name="${src#${samples_root}/}"
        name="${name//\//_}"
        cp "$src" "$corpus/$name"
        count=$((count + 1))
    done < <(find "${sample_dirs[@]}" -name '*.axle' -print0)

    # Committed regression seeds (minimised past crashes) live under
    # regression/<target>/ and must survive every re-seed so a fixed
    # crash can never fall out of the corpus. `.gitkeep` placeholders
    # are skipped.
    reg="regression/$target"
    if [[ -d "$reg" ]]; then
        while IFS= read -r -d '' src; do
            cp "$src" "$corpus/regression_$(basename "$src")"
            count=$((count + 1))
        done < <(find "$reg" -type f ! -name '.gitkeep' -print0)
    fi
    echo "$target: seeded $count file(s) into $corpus/"
done

# fuzz_hir_meta_roundtrip eats bincode bytes, not .axle text. Seed
# from any *_meta.bin produced by `cargo build` (axle_stdlib + axle_runtime
# build.rs scripts write them into target/**/build/<crate>-*/out/). A cold
# checkout has none, so we tell the user to build first rather than fail.
meta_corpus="corpus/fuzz_hir_meta_roundtrip"
mkdir -p "$meta_corpus"
meta_count=0
build_root="../../../target"
if [[ -d "$build_root" ]]; then
    while IFS= read -r -d '' bin; do
        # File hash in the name keeps the seeds unique when several
        # build profiles co-exist (debug + release).
        name="$(basename "$(dirname "$(dirname "$bin")")")_$(basename "$bin")"
        cp "$bin" "$meta_corpus/$name"
        meta_count=$((meta_count + 1))
    done < <(find "$build_root" -name '*_meta.bin' -print0 2>/dev/null)
fi
# Committed regression blobs (minimised past roundtrip crashes) always
# seed, independent of a local build having produced any *_meta.bin.
reg_meta="regression/fuzz_hir_meta_roundtrip"
if [[ -d "$reg_meta" ]]; then
    while IFS= read -r -d '' bin; do
        cp "$bin" "$meta_corpus/regression_$(basename "$bin")"
        meta_count=$((meta_count + 1))
    done < <(find "$reg_meta" -type f ! -name '.gitkeep' -print0)
fi
if [[ "$meta_count" -eq 0 ]]; then
    echo "fuzz_hir_meta_roundtrip: no *_meta.bin found under target/ and no" \
         "committed regression blobs — run \`cargo build --workspace\` once," \
         "then rerun this script" >&2
else
    echo "fuzz_hir_meta_roundtrip: seeded $meta_count file(s) into $meta_corpus/"
fi

echo "done. run: cargo +nightly fuzz run <target>"
