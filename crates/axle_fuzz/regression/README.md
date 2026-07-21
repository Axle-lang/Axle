# Fuzz regression seeds

Committed, permanent reproducers for crashes libFuzzer has found. Unlike
`corpus/` and `artifacts/` (both gitignored, machine-local), everything
under `regression/<target>/` is version-controlled and:

1. **re-seeded into the live corpus** on every `bash seed_corpus.sh`, so a
   fixed crash can never silently regress past the fuzzer again;
2. **replayed on the stable toolchain** by the `cargo test --workspace`
   mirrors, so a root-cause regression fails a normal PR run without
   waiting for a scheduled nightly fuzz job:
   - `fuzz_sema` inputs → `axle_cli` integration `hir_well_formed`
     (I-SEMA-3 / I-SEMA-5 oracle);
   - `fuzz_hir_meta_roundtrip` blobs → `axle_cli` integration
     `stdlib_meta_roundtrip`.

## Layout

```
regression/
├── fuzz_sema/                 *.axle — parse-clean inputs; must analyse
│                              without tripping the HIR oracle (may Err
│                              from sema, must never panic / dup a NodeId)
└── fuzz_hir_meta_roundtrip/   *.bin  — bincode blobs; decode must not
                               panic and must roundtrip bit-stably
```

## Promoting a crash

When `cargo +nightly fuzz run <target>` writes
`artifacts/<target>/crash-<sha>`:

```bash
# 1. minimise
cargo +nightly fuzz tmin <target> artifacts/<target>/crash-<sha>
# 2. commit the minimised input under the matching folder, named for the
#    bug it guards (not the sha), e.g.:
cp artifacts/<target>/minimized-from-<sha> \
   regression/<target>/i_sema_5_dup_nodeid_<shape>.axle
# 3. re-seed so the fuzzer keeps it, and confirm the stable mirror now
#    reproduces (fails before the fix, passes after):
bash seed_corpus.sh
cargo test -p axle_cli --test integration hir_well_formed
```

A seed committed here must have been **observed to reproduce** the crash
before its root-cause fix, and to pass after — an unverified seed is
decoration (see the repo doctrine "a green check is a claim, not a fact").

## Pending reproducers (not yet minted)

Two live crashes are tracked in `.claude/roadmap/remaining.md` §15.3; their
minimised inputs must be dropped here once a fuzz run reproduces them:

- **`fuzz_sema` — duplicate `HirNodeId` (I-SEMA-5).** A parse-clean shape
  whose lowering mints two expression nodes sharing an id. Drop the `.axle`
  under `fuzz_sema/`; the `hir_well_formed` mirror will then lock it.
- **`fuzz_hir_meta_roundtrip` — unstable bincode roundtrip.** A byte
  sequence that decodes to a `StdlibMetadata` whose re-encoding differs.
  Drop the `.bin` under `fuzz_hir_meta_roundtrip/`.
