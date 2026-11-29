# Perf linker — static vs dynamic libc/libm & the runtime staticlib

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** static vs dynamic linking of libc/libm and of the runtime staticlib (`axle_rt_*`) — start-up
+ cross-library inlining

> Read-only. The angle is **the static/dynamic nature of each linked library and
> its impact on start-up (ld.so) and on cross-library inlining**. Target: `binary/linker/argv.rs` (`unix`, `elf_flags`, `unix_user_libs`),
> 293-371`, `binary/lib_lookup.rs`, `crates/4-runtime/axle_runtime/Cargo.toml`, `Cargo.toml` (profiles).
> Current locations: the link line is `binary/linker/argv.rs` (`unix`), the flags `binary/linker/flags.rs`,
> the archive table `binary/lib_lookup.rs`.
> Real `file:line`; `(to be confirmed)` = depends on the system libc.

---

## Summary

The linking scheme is **hybrid**: the two Axle staticlibs (`libaxle_stdlib.a`, `libaxle_runtime.a`) are
linked **statically** (resolved through the `ARCHIVES` table, `binary/lib_lookup.rs:71`, looked up at `:103`),
while **libc/libm/pthread/dl/rt/util are dynamic** (`-lpthread -ldl -lm -lrt -lutil`, `binary/linker/argv.rs:97`,
no `-static` on the Unix line). This is the right default for
a general-purpose language: the runtime staticlib avoids a `libaxle_runtime.so` to deploy and its PLT
indirection, and dynamic libc avoids the pitfalls of static glibc (NSS, `dlopen`).

The **start-up** cost is bounded: `-Wl,--as-needed` (`LINKER_AS_NEEDED`, `binary/linker/flags.rs:70`) is
emitted **before** any `-l` (ordering justified in `binary/linker/argv.rs:8` and pinned by the ordering test
`binary/linker/argv.rs:408-429`), so a library none of whose symbols is referenced produces no
`DT_NEEDED`. What remains is the **cross-library inlining** cost: a dynamic libm forbids inlining
`sin`/`cos`/`pow` into user code (except what the LLVM lowering materialises as an intrinsic, e.g.
`sqrt`→`sqrtsd`).

Count: **1 S3 · 2 S4**.

---

## Findings

### [S3] Dynamic libm blocks the inlining of transcendental functions in a hot loop
- **Problem**: libm being linked dynamically (`-lm`, `binary/linker/argv.rs:97`), a call to `sin`/`cos`/`pow`/`exp`
  in a user loop stays an external call through the PLT — LLVM cannot inline it nor constant-fold it at
  link time. Only the functions that the LLVM lowering recognises as intrinsics (`sqrt`→`sqrtsd`,
  `fabs`, `fma` if `-mfma`) escape the indirection.
- **Why**: inlining/constant-folding of a math routine requires its body to be visible in the optimised
  unit. A static libm **with LTO plugin** would open it; a static libm **without** LTO would at least let
  ICF and `--gc-sections` trim the dead code, but not inline. The real perf switch is a cross-library LTO,
  outside the scope of this record (the cross-library LTO work is ledger §6.11).
- **Fix**: in the short term, make sure that as much math as possible goes through the **LLVM intrinsics**
  (set upstream, contract CONV-001) rather than through `@link` calls to libm, so that the lowering
  materialises them as instructions rather than as `call`. In the medium term: offer a `-static` + libm LTO
  profile `(to be confirmed: requires an available static libm)`.
- **Ref**: `binary/linker/argv.rs:97` (`-lm`), `hir_codegen/functions/declare.rs:390` (the external
  `link_symbol` a declaration carries), ledger §6.11.

### [S4] Dynamic libc → fixed ld.so start-up cost, not eliminated for short binaries
- **Problem**: every Axle binary depends on libc.so; ld.so must `mmap`/relocate/resolve it at start-up.
  For a short-lived CLI tool, this fixed cost (~ms) dominates the useful time.
- **Why**: a fully **static** executable (`-static`, musl) removes ld.so → near-instant start-up. But static
  glibc is discouraged (NSS/`getaddrinfo`/`dlopen` broken), and the current path assumes glibc + CRT injected
  by the driver (`binary/linker/argv.rs:67-71`) — a `-static` glibc is not safe.
- **Fix**: do **not** force `-static` on glibc. The clean lever is a dedicated **musl-static** target (the
  doc on `argv.rs::unix` notes it as unsupported today: no per-target CRT/lib selection). It is a
  target workstream, not a flag. Document it as a follow-up.
- **Ref**: `binary/linker/argv.rs:67-71`.

### [S4] Runtime staticlib opaque to LTO — except the leaves imported as IR (pointer)
- **Problem**: `libaxle_runtime.a` is linked statically (good: no runtime `.so`/PLT) and remains an opaque
  `.a` at IR level for **everything not declared a leaf**. The breach exists: `Compiler::import_native_ir`
  (`compiler/pipeline.rs:217`, called at `:90`) imports the IR of named leaves as `available_externally`
  via `axle_codegen_kernel::native_ir` (`fold_into`, `native_ir.rs:101`), which makes them inlinable. Source of truth for the
  list: `axle_runtime/build/native_ir.rs:63` (`NATIVE_IR_LEAVES`), whose rows are the shared-object allocator
  (`src/mem/shared/shared_obj.rs`), the string free / length / byte-at marshal leaves, the `vmath` kernels
  (late inline) and the `sdiv` magic (out of line, so it is a real call). **Neither the arena nor the string concat
  is in it**, and the fold is gated on `-O ≥ 2` (`runs_optimiser`), the exact host target and the absence of
  alloc-stats (`compiler/fold.rs:64-75`): an `-O0`, `-O1` or cross build always calls through the opaque archive.
- **Why**: static ≠ visible to LTO. Outside the imported leaves, the staticlib is linked as an **object
  already compiled** by lld, with no bitcode plugin: the staticlib gains the absence of dynamic indirection,
  but not the inlining.
- **Fix**: **out of scope** of this record (ledger §6.11, `roadmap/perf.md`). Do not re-decide it here.
- **Ref**: `crates/4-runtime/axle_runtime/Cargo.toml:9` (`crate-type`), `crates/3-codegen/axle_codegen/src/compiler/fold.rs:64-75`,
  `crates/4-runtime/axle_runtime/build/native_ir.rs:63`.

---

## Synthesis

| Severity | Finding | Expected gain |
|---|---|---|
| S3 | Dynamic libm blocks inlining of transcendental functions | hot-loop math (via intrinsics) |
| S4 | Dynamic libc → fixed ld.so cost (musl-static = a workstream) | start-up of short binaries |
| S4 | Runtime staticlib opaque to LTO outside the imported leaves (pointer to §6.11) | — (out of scope) |

**Verdict**: the hybrid scheme (Axle staticlibs static + libc/libm dynamic) is the right default and
already removes the dynamic indirection of the runtime; `--as-needed` further bounds the `DT_NEEDED`
entries to what is strictly referenced. The inlining of transcendental functions goes through favouring
LLVM intrinsics over libm calls. Fully static linking (musl) is a target workstream, not a flag, and
static glibc is to be avoided. The LTO opacity of the runtime staticlib remains the underlying lever
outside the leaves named in `NATIVE_IR_LEAVES`, handled elsewhere.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Transcendental functions stay libm calls in hot loops (no static libm, no libm LTO) | Not started | the `@link` declarations (`std::ffi::libm`) and the link argv (`-lm`) | §574, §578 |
| musl / non-glibc Unix target unsupported (CRT and lib list hard-coded for glibc) | Not started | `binary/linker/argv.rs` (`unix`) | `tooling.md`, bullet "musl / non-glibc Unix unsupported" |
| Runtime staticlib opaque to LTO outside the imported leaves (`NATIVE_IR_LEAVES`) | Not started | `crates/4-runtime/axle_runtime/build/native_ir.rs`, `crates/3-codegen/axle_codegen/src/compiler/fold.rs` (native IR import) | §6.11 (adjacent) |
