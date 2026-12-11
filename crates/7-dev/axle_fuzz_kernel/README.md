# axle-fuzz-kernel

Coverage-guided fuzz harnesses for the **L0 mechanism that is pure algebra** —
`axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`, and the number theory both ends read
from `axle_common`. The LLVM kernel is not here: this crate links no LLVM.

## Why a separate crate from `axle_fuzz`

Two reasons, and both are the point rather than packaging convenience.

**The dependency list is the property under test.** The kernels are
language-agnostic mechanism (R-09, `check_l0_purity.sh`): they reference no HIR
node, no Axle type, and are meant to be testable apart from Axle's semantics.
A harness that had to pull in `axle_sema` to exercise them would be evidence
against that claim. This crate depends on `axle_common`, `axle_interval`, `axle_sema_kernel` and `axle_codegen_kernel`,
nothing else, and a kernel that stopped being self-contained would fail to
build here.

**`axle_fuzz` cannot be built on Windows.** Its dependency graph reaches
`axle_runtime`, whose build script does not survive a sanitizer build on
windows-msvc (`STATUS_ACCESS_VIOLATION`). That blocks every target in that
crate, including ones that never touch the runtime. Keeping the kernel targets
out of that graph keeps them runnable.

## Why these targets exist at all

Both surfaces are pure algebra with no `unsafe`, so a crash is the least
interesting thing they can do. What they can do is answer a question wrongly,
and every consumer of that answer **removes a runtime guard** on the strength of
it. So neither target's oracle is "it did not crash":

| target | oracle |
|---|---|
| `fuzz_sema_kernel` | concretisation soundness — a concrete operation on concrete members of the input intervals must land inside the abstract result, and `fits_index` / `is_nonneg` / `excludes_zero` / `excludes_neg_one` must hold for every member. Those four predicates are what delete a bounds check, a `count < 0` compare and the division traps. Plus the lattice laws the fixpoint engines assume, and the difference-bound domain's transitive query against the edges it was given. |
| `fuzz_codegen_kernel` | differential — `signed_magic_64`'s magic pair against Rust's own `/` (a wrong pair silently miscompiles every division by that constant and the program still exits 0), and `DenseMap` against `BTreeMap` (a codegen cache handing a lowering another slot's value). |

Precision is deliberately not asserted anywhere: a domain returning ⊤ costs a
guard and never safety, so every assertion constrains only the direction that
*removes* one.

## Setup

```bash
rustup install nightly
cargo install cargo-fuzz
```

`LLVM_SYS_211_PREFIX` must be set — the project already requires it for
`inkwell`, and `build.rs` reads it to put the clang sanitizer runtime on the
linker's search path. On windows-msvc the sanitizer-coverage section symbols
(`__start___sancov_cntrs` …) live in `clang_rt.asan_*`, which ships with LLVM
rather than with MSVC; without that directory the link fails with `LNK1104`, and
`-s none` fails differently because sancov is still instrumented in.

## Run

From this directory (`crates/7-dev/axle_fuzz_kernel/`):

```bash
# Windows only: the ASan runtime DLL must be resolvable at process start,
# or the target exits with STATUS_DLL_NOT_FOUND before running an input.
export PATH="$LLVM_SYS_211_PREFIX/lib/clang/21/lib/windows:$PATH"

cargo +nightly fuzz run --fuzz-dir . fuzz_sema_kernel
cargo +nightly fuzz run --fuzz-dir . fuzz_codegen_kernel
```

`--fuzz-dir .` is required: cargo-fuzz otherwise looks for `<workspace>/fuzz/`.

The runner stays in the foreground; `Ctrl-C` stops it. Corpus and reproducers
land under `corpus/<target>/` and `artifacts/<target>/`, both gitignored.

No corpus seeding: the input is a byte feed the harness reads structurally
(interval endpoints, divisors, map operations), not a source file, so there is
nothing meaningful to seed from. The feed never runs out — past the end it
yields zeros — so a short input exercises the domains' boundary values instead
of aborting.
