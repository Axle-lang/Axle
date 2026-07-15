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
Remaining: the native runtime hot symbols (`axle_refcount_increment/decrement`,
`axle_arena_allocate`, `axle_shared_alloc`) still live in `libaxle_runtime.a`
as native code, never folded into bitcode, so they cannot be inlined into a
user hot loop even though the PLT indirection to reach them is now gone for
a final static exe.

- **P1 (hot)** — F1 `RelocMode::Static`/`-no-pie` for a final ELF/Linux
  executable is **landed** (`Compiler::with_final_exe` → `reloc_mode()` →
  `linker.rs` `LINKER_NO_PIE`); F2 refcount/arena native code still lives
  outside bitcode → never inlined/LTO'd into user hot loops — genuinely open,
  needs an @architect-level runtime-bitcode-split decision.
- **P2** — F6 lazy binding / no `-z now`: **moot for the case that mattered**
  — F1 landed for the final-exe path, so the runtime PLT indirection this
  finding was trying to avoid is already gone there; `-z now`/`-z relro`
  remain a pure security-hardening tradeoff for any surviving PIE path
  (`--pie` escape hatch), not a perf gap.
- **P3** — F7 `.a` runtime bâti `target-cpu=generic`, non re-tuné au `--native`
  user (genuinely open); F8 ICF Unix **landed** (`-Wl,--icf=safe`); F9
  `CodeModel::Small` validé (pas un gap).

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

### [P1-hot] — **crates/axle_runtime/src/lib.rs:46** + **Cargo.toml (`crate-type=["staticlib","rlib"]`)** — les symboles runtime chauds ne sont PAS en bitcode → jamais inlinés
**Gap.** `RUNTIME_BITCODE` (`runtime/src/lib.rs:46`,
`include_bytes!(".../runtime.bc")`) ne contient que les **deux modules `.axle`**
`runtime/console` + `runtime/lang` (cf. `build.rs` §"Build artefacts" et
`README.md`). Les symboles natifs réellement chauds — `axle_refcount_increment`,
`axle_refcount_decrement`, `axle_arena_allocate`, `axle_shared_alloc`,
`axle_mutex_lock/unlock` — sont du **code Rust natif compilé dans
`libaxle_runtime.a`** (crate-type `staticlib`). Ils arrivent au linker comme du
code-objet figé : le `default<O…>` LLVM (`pipeline.rs:175`) ne les voit jamais
sous forme d'IR, donc **aucun inlining ni IPO** ne peut les fondre dans une
boucle chaude user. Contraste : le **stdlib** (et les 2 modules `.axle` runtime)
sont foldés en bitcode *avant* les passes (`pipeline.rs:62`,
`link_extra_bitcodes`) → inlinables, internalisés (`internalize_post_link`,
`post_link.rs:25`), DCE par `globaldce`. Le runtime natif rate toute cette
chaîne.

Un `axle_refcount_increment` est ~3 instructions (`lock incl` + branche) :
le **coût d'appel** (setup args, `call`, return) domine le corps, et sous PIE
(F1) s'y ajoute le saut PLT. C'est le profil-type d'un candidat à l'inlining
qui n'arrive jamais à l'optimiseur.

**Fix.** Deux pistes (design, hors scope édition) :
1. Émettre les shims natifs chauds (refcount inc/dec, bump-alloc arène fast
   path) **aussi en bitcode embarqué** (comme un `runtime_hot.bc` ajouté à
   `with_extra_bitcode`, `axle_cli/src/pipeline/mod.rs:254`) afin que LLVM les
   inline et les internalise après fold ; garder l'`.a` natif comme fallback
   pour les chemins froids.
2. À défaut, fournir une **archive bitcode LTO** du runtime (LTO « plein » au
   link via lld `-flto`) pour autoriser l'inlining cross-archive.
**Gain attendu.** Inlining de l'inc/dec refcount et du fast-path arène dans les
boucles chaudes → suppression du prologue/épilogue d'appel + du saut PLT sur le
chemin le plus exécuté du modèle mémoire 4-tiers (heap shared / arène).
**Ref.** `runtime/src/lib.rs:46`, `runtime/Cargo.toml` (`crate-type`),
`runtime/README.md` §"Build artefacts", `pipeline.rs:54-85 & 119-138`,
`post_link.rs:25-38`, `cli/pipeline/mod.rs:253-254`.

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
