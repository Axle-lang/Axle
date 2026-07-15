# Perf linker — Linkage runtime

**Date:** 2026-06-29
**Lens:** perf

Périmètre : `crates/axle_codegen/src/binary/{linker.rs,lib_lookup.rs,object.rs,mod.rs}`,
`crates/axle_codegen/src/compiler/pipeline.rs`, `post_link.rs`, `target.rs`.
Contexte : `.claude/docs/codegen/binary/{linker,lib-lookup}.md`,
`crates/axle_runtime/README.md`, `crates/axle_runtime/Cargo.toml`,
`Cargo.toml` (profils workspace), `tools/check_single_libc_binding.sh`.
Lentille distincte des 30 audits sprint-11 : **stratégie de linkage runtime** —
PIE/indirection, internalisation/inlining des symboles runtime après link,
binding lazy/now, `--as-needed`, parité opt/features runtime↔programme, pulls
libc redondants. Aucune édition, aucune feature ; observations + fix + gain.

---

## Résumé

Le pipeline de link est correct et défensif (sélection linker par *target*,
gc-sections, strip-debug, lookup relocatable). Il pose `--as-needed`
(les `-lrt`/`-lutil` redondants retombent du `NEEDED`), `--exclude-libs,ALL`,
`--icf=safe`, et — pour une **exécutable finale ELF/Linux**
(`Compiler::with_final_exe(true)`, the CLI's `axle build`/`axle run` path) —
`RelocMode::Static` + `-no-pie`: F1 is landed for the path that matters
(the final binary). The relocatable-artefact paths (`--emit=object|asm`,
the bitcode blobs) deliberately stay `PIC` (`Compiler::blob_compiler`
pins it even if the caller's `Compiler` was configured `with_final_exe`).
F2 is landed too, via a different (and cheaper) channel than a runtime
bitcode split: `axle_refcount_increment`/`_decrement` are emitted as an
inline, guarded `atomicrmw` directly by codegen (`hir_codegen/alloc/refcount.rs`,
no runtime call on the fast path at all); `axle_arena_allocate`'s bump-pointer
fast path is emitted inline by `hir_codegen/alloc/arena_inline.rs::emit_fast_path`
(only the slow/refill path calls into the runtime); and `axle_shared_free`,
`axle_shared_downgrade`, `axle_weak_upgrade`, `axle_string_free`,
`axle_string_byte_len` are each single-sourced in `axle_runtime` as a
self-contained Rust body compiled two ways (the staticlib symbol AND a
standalone `--emit=llvm-ir` blob), named + collected in
`axle_runtime::RUNTIME_NATIVE_IR`, and folded by `axle_codegen` into the user
module in one call — `Compiler::with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)`
→ `axle_codegen_kernel::NativeIrRegistry::fold_into` — so LLVM inlines them at
`-O ≥ 1` instead of crossing the `.a` boundary. `axle_weak_decrement` stays a
plain out-of-line staticlib call by design: folded in alongside
`axle_shared_free` it becomes byte-identical post-optimisation, and `-O ≥ 2`'s
`mergefunc` pass then tries an invalid `GlobalAlias` between two
`available_externally` definitions (see `axle_runtime::mem::shared_obj`'s
module doc). `axle_mutex_lock`/`_unlock` remain genuinely out-of-line (real
OS-level blocking calls, not leaf candidates).

- **P1 (hot)** — F1 `RelocMode::Static`/`-no-pie` for a final ELF/Linux
  executable is **landed** (`Compiler::with_final_exe` → `reloc_mode()` →
  `linker.rs` `LINKER_NO_PIE`); F2 is **landed**: refcount inc/dec inline
  as `atomicrmw`, the arena bump-alloc fast path is emitted inline, and the
  `Shared<T>`/`Weak<T>` free/downgrade/upgrade + string free/length leaves
  fold in as `available_externally` and inline at `-O ≥ 1` (native-IR leaf
  mechanism, `axle_codegen_kernel::NativeIrRegistry`). Only
  `axle_weak_decrement` (a deliberate, documented exception) and
  `axle_mutex_lock`/`_unlock` (genuine OS calls) still cross the `.a`
  boundary on every call.
- **P2** — F6 lazy binding / no `-z now`: **moot for the case that mattered**
  — F1 landed for the final-exe path, so the runtime PLT indirection this
  finding was trying to avoid is already gone there; `-z now`/`-z relro`
  remain a pure security-hardening tradeoff for any surviving PIE path
  (`--pie` escape hatch), not a perf gap.
- **P3** — F7 `.a` runtime bâti `target-cpu=generic`, non re-tuné au `--native`
  user: **partially narrowed by F2, still genuinely open on the residual**.
  A native-IR leaf that fully inlines (the common case at `-O ≥ 1`) is
  codegen'd as part of the caller's function body, so it picks up the
  caller's host-tuned `target-cpu`/`target-features` attributes for free —
  `import_native_ir` strips whatever attrs the leaf's own IR carries
  precisely so this subset check never blocks the fold (see
  `axle_codegen_kernel::link::relabel_defs_as_available_externally`). The
  gap survives only for calls that stay out-of-line (inlining declined,
  `-O0`, cross-compile, or `axle_weak_decrement`/`axle_mutex_lock`/`_unlock`
  by design): those resolve to the `.a` body, which `axle_runtime`'s Cargo
  profile builds generic-CPU (no `-C target-cpu=native`/`RUSTFLAGS`). F8 ICF
  Unix **landed** (`-Wl,--icf=safe`); F9 `CodeModel::Small` validé (pas un
  gap).

---

## Findings

### [P1-hot, landed] — **compiler/mod.rs `reloc_mode()`**, **compiler/emit.rs `blob_compiler`**, **binary/linker.rs `LINKER_NO_PIE`**

**État.** `Compiler::reloc_mode()` is the single decision point every
`TargetMachine` reads: an explicit `with_reloc_mode` override always wins,
otherwise a **final ELF/Linux executable** (`Compiler::with_final_exe(true)`,
set by the CLI's `axle build`/`axle run` binary-emit path) resolves to
`RelocMode::Static`, and every other case (relocatable artefacts, macOS,
Windows, the stdlib/runtime bitcode blobs) keeps the `PIC` default.
`configure_unix_linker` (`binary/linker.rs`) emits `-no-pie`
(`flags::LINKER_NO_PIE`) exactly when the effective reloc is `Static`, on
the ELF branch only. `Compiler::blob_compiler()` pins `PIC` unconditionally
for `compile_hir_to_bitcode`, so a bitcode blob stays relocatable even if
the source `Compiler` was configured `with_final_exe(true)` (belt-and-suspenders,
tested in `compiler/emit.rs`'s
`test_blob_compiler_forces_pic_over_final_exe_linux`). This closes the hot-call
PLT/GOT indirection on refcount/arena calls and the startup relocation cost
for the path that matters — the final user binary — while never touching
the reproducible blob path or macOS/Windows.

**Ref.** `compiler/mod.rs::reloc_mode`, `compiler/emit.rs::blob_compiler`,
`binary/linker.rs` (`LINKER_NO_PIE` in `configure_unix_linker`),
`.claude/docs/codegen/binary/linker.md` §"Relocation / PIE policy".

---

### [P1-hot, landed] — refcount inc/dec inline as `atomicrmw`; arena bump-alloc, `Shared`/`Weak` free/downgrade/upgrade, and string free/length fold in as `available_externally`
**État.** `axle_refcount_increment`/`_decrement` are not runtime calls at all
on the hot path: codegen emits a guarded `atomicrmw add`/`sub` directly on the
header word (`hir_codegen/alloc/refcount.rs`) — the runtime symbols of the
same name exist only as the cold FFI-boundary fallback (`axle_runtime::mem::refcount`).
`axle_arena_allocate`'s bump-pointer fast path is emitted inline by
`hir_codegen/alloc/arena_inline.rs::emit_fast_path` (cursor load, bump, bounds
check, store — a runtime call only on the cold refill/OOM path). The
remaining hot leaves — `axle_shared_free`, `axle_shared_downgrade`,
`axle_weak_upgrade`, `axle_string_free`, `axle_string_byte_len` — are each
single-sourced in `axle_runtime` (`mem/shared_obj.rs`,
`ffi/marshal/string_free.rs`, `ffi/marshal/string_len.rs`) as a
self-contained Rust body with no dependency beyond libc/the Rust allocator,
compiled two ways by `axle_runtime/build.rs`: once into the ordinary
`libaxle_runtime.a` staticlib symbol, once standalone to textual LLVM IR.
`build.rs` generates the `axle_runtime::RUNTIME_NATIVE_IR: &[(&str, &[u8])]`
array (one `(name, include_bytes!(...))` pair per entry in its
`NATIVE_IR_LEAVES` list) that `src/lib.rs` `include!`s — declaring a leaf is
a one-line edit to that list, no hand-written `include_bytes!` anywhere.
`Compiler::with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)` registers
the whole batch on `axle_codegen_kernel::NativeIrRegistry` in one call;
`prepare_user_module`'s `import_native_ir` folds the registry into the user
module as `available_externally` (target-features stripped) at `-O ≥ 1` on a
host target, so LLVM inlines the leaf at its call site while the `.a` still
carries the real definition for any non-inlined call. `axle_mutex_lock`/
`_unlock` stay genuine out-of-line runtime calls (real OS mutex operations,
not leaf candidates). `axle_weak_decrement` is the sole exception among the
`Shared`/`Weak` lifecycle calls: co-locating it in the same leaf as
`axle_shared_free` makes the two bodies byte-identical once debug assertions
are stripped, and `-O ≥ 2`'s `mergefunc` pass then tries to replace one
`available_externally` definition with a `GlobalAlias` pointing at the
other — invalid IR (`available_externally` is not an alias-able definition).
It stays a plain staticlib call by design; see `axle_runtime::mem::shared_obj`'s
module doc for the full account.

**Verified.** `crates/axle_cli/tests/integration/native_ir_inline.rs` asserts
on the emitted LLVM IR (not just exit code — a broken fold is otherwise
silent, only slower): `axle_string_byte_len` / `axle_shared_free` /
`axle_shared_downgrade` / `axle_weak_upgrade` calls are present at `-O0`
(fold gated off) and fully gone at `-O3`; `axle_string_free` calls strictly
drop; `axle_weak_decrement`'s call count is pinned **unchanged** O0→O3 (the
documented exception, guarded so a future removal of that guard is caught
here rather than by an LLVM verifier crash in a user compile).

**Ref.** `axle_codegen_kernel::native_ir` (`NativeIrLeaf`/`NativeIrRegistry`),
`axle_codegen::compiler::mod::Compiler::with_native_ir_leaves`,
`axle_codegen::compiler::pipeline::import_native_ir`,
`axle_runtime::mem::{shared_obj,refcount}`, `axle_runtime/build.rs`
(`NATIVE_IR_LEAVES`, `generate_native_ir_registry`),
`hir_codegen/alloc/{refcount,arena_inline}.rs`,
`crates/axle_cli/tests/integration/native_ir_inline.rs`.

---

### [P2, moot for the landed path] — **linker.rs:313-343** — binding paresseux par défaut, pas de `-z now` / RELRO
**État.** Toujours aucun `-Wl,-z,now` ni `-Wl,-z,relro`. Mais F1 est
désormais landed pour l'exécutable final ELF/Linux — `RelocMode::Static`
retire carrément la PLT pour le runtime statiquement lié sur ce chemin,
rendant `-z now` sans objet pour ces symboles. Le finding ne redevient
pertinent que pour un binaire qui reste PIE via l'échappatoire
`--pie` (`with_reloc_mode(PIC)`) — auquel cas c'est un arbitrage
sécurité/démarrage (eager binding vs latence startup), pas un pur gain perf.

**Ref.** `linker.rs:313-343`, `compiler/mod.rs::reloc_mode` (le `--pie`
escape hatch qui garde ce finding vivant dans ce seul cas).

---

### [P3] — **runtime/Cargo.toml** + **Cargo.toml:124-126** — `.a` runtime bâti `target-cpu=generic`, non re-tuné au `--native`
**Gap.** `libaxle_runtime.a` est compilé **une fois** au build du compilateur,
sous `[profile.release]` (`Cargo.toml:124-126` : `opt-level=3`, `lto=true`,
`codegen-units=1` — bon) mais avec le **CPU générique** (aucun `target-cpu=native`
/ `RUSTFLAGS` n'est posé pour ce crate). Quand un utilisateur compile son
programme en `--native -O3`, `host_tuned_cpu_attrs` (`pipeline.rs:206`) re-tune
le code user **et** la partie `.axle` du runtime (re-optimisée depuis
`RUNTIME_BITCODE` avec les features hôte) — mais le **code natif du `.a`**
(memcpy d'arène, boucles refcount) reste générique : pas d'AVX2/AVX-512 dans les
chemins natifs chauds. Asymétrie de tuning runtime↔programme.
**Fix.** (design) Soit pousser les chemins natifs chauds en bitcode (cf. F2,
qui résout aussi ce point), soit fournir une variante `.a` tunée hôte. À
**confirmer** : aucun `RUSTFLAGS=-Ctarget-cpu` détecté pour `axle_runtime`
dans `.cargo/config.toml` (fichier absent du grep) — *(à confirmer)*.
**Gain attendu.** Marginal hors charges memcpy/arène lourdes ; recouvert par F2.
**Ref.** `runtime/Cargo.toml`, `Cargo.toml:115-126 & 197-207`, `pipeline.rs:206-212`.

---

### [P3, landed] — **linker.rs `LINKER_ICF_SAFE`** — gc-sections + ICF désormais tous deux posés
**État.** Le dead-strip est en place (`-Wl,--gc-sections` +
strip conditionnel ELF, `-dead_strip -S` Mach-O) et lld reçoit désormais
`-Wl,--icf=safe` sur le chemin ELF (`flags::LINKER_ICF_SAFE`), fusionnant les
corps de fonction identiques (monomorphisations stdlib, thunks) sans risquer
l'identité de pointeur qu'un `--icf=all` menacerait.
**Ref.** `linker.rs` (`LINKER_ICF_SAFE` in `configure_unix_linker`),
`binary/linker/flags.rs`.

---

### [validé, pas un gap] — **object.rs:218** — `CodeModel::Small`
`CodeModel::Small` est le bon choix pour des exécutables petits/moyens
(adressage 32-bit PC-relatif direct, pas de séquences `movabs` du modèle Large).
Aucune action ; mentionné pour fermer la question « code model » de la lentille.
**Ref.** `object.rs:218`, `pipeline.rs:107 & 167`, `lib.rs:184`.

---

## Synthèse priorisée

| # | Prio | État | Levier restant |
|---|------|------|-----------------|
| F1 | P1-hot | **Landed** (`Compiler::reloc_mode`/`with_final_exe` → `LINKER_NO_PIE`; blobs pinned `PIC` via `blob_compiler`) | none |
| F2 | **P1-hot** | Genuinely open | refcount/arena native code still outside bitcode → never inlined; needs an @architect decision on what to fold into a `runtime_hot.bc` (or archive LTO) |
| F6 | P2 | **Moot** for the landed final-exe path (no PLT left to front-load); genuinely open only under the `--pie` escape hatch | tradeoff, security-policy call |
| F7 | P3 | Genuinely open | `.a` runtime built `target-cpu=generic`, not re-tuned to `--native`; largely subsumed once F2 lands |
| F8 | P3 | **Landed** (`-Wl,--icf=safe`) | none |
| F9 | — | Validé, non-gap | `CodeModel::Small` |

**Ce qui reste réellement ouvert.** F2 (native runtime hot symbols folded
into bitcode so they can inline into a user loop) is the sole structural
item — it needs a design decision on which symbols move to a
`runtime_hot.bc` and how that interacts with the `.a` fallback for cold
paths, not a flag change. F7 (host-CPU-tuned runtime `.a`) is minor and
mostly subsumed by F2. Every other finding in this fiche is landed or moot.
