# Perf linker — Flags lld

**Date:** 2026-06-29
**Lens:** perf

> Audit de CONSOLIDATION (lecture seule, aucune édition de code). Lentille
> unique : l'**invocation et les flags du linker lld** dans
> `binary/linker.rs`, croisée avec l'émission objet (`binary/object.rs`)
> et la résolution de libs (`binary/lib_lookup.rs`). Chaque finding =
> gap, fix, gain attendu (binaire plus petit / plus rapide), prérequis
> codegen éventuel. `(à confirmer)` marque tout ce qui dépend d'une
> version de toolchain / d'une API inkwell non vérifiable en lecture.

> **Note de périmètre** : le `post_link.rs` cité dans la consigne
> **n'existe pas** dans l'arbre. Le module `binary/` est
> `mod.rs` + `object.rs` + `linker.rs` + `lib_lookup.rs`
> (`crates/axle_codegen/src/binary/mod.rs:18-20`). Le post-link
> (déploiement des `.dll`) vit côté CLI
> (`crates/axle_cli/src/pipeline/emit.rs`, cf.
> `.claude/docs/codegen/binary/linker.md:72-78`), hors de ce SCOPE
> codegen. L'audit se concentre donc sur les trois fichiers réellement
> présents.

---

## Résumé

Le chemin Unix construit l'invocation lld dans
`configure_unix_linker` (`linker.rs:303-343`). Il pose
`--gc-sections`, le strip conditionnel (`--strip-all` release /
`--strip-debug` sous `AXLE_DEBUG_INFO`), `--as-needed`, `-z noexecstack`,
`--exclude-libs,ALL`, `--build-id=none`, `--icf=safe` et `-Wl,-O2` (const SSOT
dans `binary/linker/flags.rs`). `--gc-sections` now has function-grain
boundaries to cut on: `post_link::apply_section_partitioning` tags every
defined function `.text.<name>` (ELF only, functions only — a thread-local
global would break under a `.data.<name>` section, see its doc-comment), run
after `internalize_post_link` + `globaldce` so only the survivors are tagged.

- **P1 — landed**
  - [P1-1] Function-grain sectioning for `--gc-sections` to cut on is landed
    via `post_link::apply_section_partitioning` (manual per-function
    `set_section`, not a `TargetMachine`-level `FunctionSections` option —
    inkwell 0.9 exposes none). Data-sections is deliberately **not** done
    (TLS flag hazard, see the module doc) — the residual is data-grain DCE
    only, not a live gap.
  - [P1-2] `--icf=safe` is landed on the ELF path (`flags::LINKER_ICF_SAFE`).
    `safe` (not `all`) was the deliberate choice: Axle monomorphises
    generics, so `all` would risk folding two instantiations whose function
    pointers the program compares — `safe` preserves that identity.

- **P2 — landed / genuinely open**
  - [P2-4] `-Wl,-O2` is landed (`flags::LINKER_LTO_O2`).
  - [P2-5] RELR (`-z pack-relative-relocs`) remains **deliberately not
    emitted** — the code comment and `linker.md` both record the reason:
    it needs a glibc ≥ 2.36 loader, below Axle's supported floor. Genuinely
    open; revisit only if the supported-glibc floor rises.

- **P3 — landed / open**
  - [P3-8] `--build-id=none` is landed unconditionally on the ELF path
    (`flags::LINKER_BUILD_ID_NONE`) — the driver's own `--build-id` cost is
    avoided.
  - [P3-9] `-lrt -lutil` redundant on glibc ≥ 2.34 / musl — already filtered
    from `NEEDED` by `--as-needed` (present); a per-target lib list would
    close the residual at the source, not yet done.
  - [P3-10] `--hash-style=gnu` / RELRO (`-z relro -z now`) — démarrage vs
    durcissement (tradeoff, pas un pur gain perf). Genuinely open, policy
    call.

---

## Findings

### [P1-1, landed] — **crates/axle_codegen/src/post_link.rs:95-129** (croisé `linker.rs` `LINKER_GC_SECTIONS`)

**État.** Le chemin Linux/BSD passe `-Wl,--gc-sections`
(`linker.rs:338`), et l'objet a désormais des frontières au grain
fonction pour ce DCE à trancher : `post_link::apply_section_partitioning`
tague chaque fonction définie `.text.<name>` (ELF seulement, gated par
`TargetSpec::is_linux`), après `internalize_post_link` + `globaldce` — donc
seuls les survivants (jamais les corps stdlib morts, déjà éliminés en amont)
sont sectionnés. `--gc-sections` peut donc retirer une fonction Axle
individuelle non atteinte, pas seulement un membre d'archive entier.

Ceci n'est **pas** passé par la `TargetMachine` (`object.rs:211-220`,
toujours sans `FunctionSections`/`DataSections` — inkwell 0.9 n'expose pas ce
réglage), mais par un post-traitement manuel du module avant émission
objet : un mécanisme différent de celui envisagé par ce finding, au même
effet pour les fonctions. Les **data** restent en un seul bloc : une
globale thread-local (`axle_arena_cursor`, `SHF_TLS`) sectionnée en
`.data.<name>` casserait le flag TLS au merge linker — data-sections est
donc un non-gap voulu, pas un résidu à fermer.
(Les `.a` Axle restent élagués au grain *membre d'archive*, ce qui est
indépendant de ce flag.)

**Ref.** `linker.rs:338`, `object.rs:211-220`, `post_link.rs:95-129`,
`.claude/docs/codegen/binary/linker.md:49-51`.

---

### [P1-2, landed] — **crates/axle_codegen/src/binary/linker.rs** `LINKER_ICF_SAFE`

**État.** `-Wl,--icf=safe` is emitted on the ELF path
(`configure_unix_linker`, via `flags::LINKER_ICF_SAFE`). `safe` was chosen
over `all`: Axle monomorphises generics, so distinct instantiations can
produce byte-identical bodies, and a program may compare their function
pointers — `safe` only folds bodies lld proves are never address-compared,
preserving that identity; `all` would risk collapsing it. Windows already
defaults to `/OPT:ICF` (`configure_windows_linker`).

**Ref.** `linker.rs` (`LINKER_ICF_SAFE` in `configure_unix_linker`),
`binary/linker/flags.rs`, `.claude/docs/codegen/binary/linker.md:49-51`.

---

### [P2-4, landed] — **crates/axle_codegen/src/binary/linker.rs** `LINKER_LTO_O2`

**État.** `-Wl,-O2` is emitted on the ELF path
(`flags::LINKER_LTO_O2`), enabling lld's own string/section merging at
link time. Windows already gets `/OPT:REF` by default outside `/DEBUG`.

**Ref.** `linker.rs` (`LINKER_LTO_O2`), `binary/linker/flags.rs`.

---

### [P2-5] — **crates/axle_codegen/src/binary/linker.rs:313-343** (croisé `object.rs:217`)

**Gap.** L'objet est émis en `RelocMode::PIC` (`object.rs:217`), et le
driver gcc/clang produit par défaut un **PIE**. Un PIE embarque une
relocation relative par pointeur de données à l'adresse-base → une
section `.rela.dyn` qui peut être volumineuse, traitée intégralement par
le loader au démarrage. Le format **RELR** (`-z pack-relative-relocs`)
compacte ces relocations relatives d'un ordre de grandeur.

**Fix.** Ajouter `-Wl,-z,pack-relative-relocs` sur le chemin ELF.

**Gain attendu.** Binaire plus petit (`.rela.dyn` compactée en `.relr.dyn`)
**et** démarrage plus rapide (moins de relocations à appliquer). Effet
croissant avec la taille du programme / le nombre de pointeurs statiques.

**Prérequis codegen.** Aucun côté émission. **Prérequis runtime** : glibc
≥ 2.36 (ou loader supportant RELR) sur la cible (à confirmer selon la
politique de cibles supportées ; sur une glibc trop ancienne le flag est
soit ignoré soit refusé → à garder derrière une détection ou la même
couture multiplateforme que le reste).

**Ref.** `object.rs:211-220` (PIC), `linker.rs:313-343`.

---

### [P3-8, landed] — **crates/axle_codegen/src/binary/linker.rs** `LINKER_BUILD_ID_NONE`

**État.** `-Wl,--build-id=none` is emitted unconditionally on the ELF path
(`flags::LINKER_BUILD_ID_NONE`), overriding whatever the distro's gcc specs
would otherwise inject — the driver never computes the build-id hash, and
the linked image stays byte-reproducible (pairs with `TargetCpu::Generic`,
`object.rs:26-40`).

**Ref.** `linker.rs` (`LINKER_BUILD_ID_NONE`), `object.rs:26-40`.

---

### [P3-9] — **crates/axle_codegen/src/binary/linker.rs:338-339**

**Gap.** `-lrt` et `-lutil` sont listés en dur. Sur glibc ≥ 2.34 leurs
symboles sont **repliés dans `libc.so`** (les libs sont des stubs vides) ;
sur musl ils n'existent pas en libs séparées (le code le note déjà,
`linker.rs:328-334`). Ce sont donc des `-l` redondants.

**Fix.** `--as-needed` (présent) les fait déjà tomber automatiquement du
`NEEDED` quand aucun symbole ne les requiert. À terme, une liste de libs
par-cible (annoncée en commentaire `linker.rs:333-334`) supprimerait l'entrée à
la source.

**Gain attendu.** `NEEDED` plus court, démarrage marginalement plus
rapide. Déjà couvert par `--as-needed` ; une liste par-cible fermerait le
résidu.

**Prérequis codegen.** Aucun. **Ref.** `linker.rs:335-339`,
`.claude/docs/codegen/binary/lib-lookup.md:46-51`.

---

### [P3-10] — **crates/axle_codegen/src/binary/linker.rs:313-343**

**Gap.** Ni `--hash-style=gnu` ni RELRO (`-z relro -z now`). Le GNU hash
accélère la résolution de symboles au démarrage (le driver Linux le met
souvent déjà par défaut → souvent déjà couvert). `-z relro` + `-z now`
durcit le GOT mais `-z now` force le **binding eager** (résout tous les
symboles au lancement) : c'est un **tradeoff**, pas un pur gain perf —
démarrage plus lent, appels ultérieurs sans coût PLT.

**Fix.** N'agir que si une politique sécurité l'exige ; sinon laisser le
défaut paresseux (meilleur temps de démarrage). Documenter le choix.

**Gain attendu.** Durcissement ; impact perf **ambigu** (eager binding ↔
démarrage). À ne pas adopter sous prétexte « perf ».

**Prérequis codegen.** Aucun. **Ref.** `linker.rs:313-343`.

---

## Synthèse priorisée

| Prio | Finding | État | Action restante |
|---|---|---|---|
| **P1-1** | function-grain sections for `--gc-sections` | **Landed** (functions, via `post_link::apply_section_partitioning`) | none — data-sections is a deliberate non-gap (TLS hazard) |
| **P1-2** | ICF absent (ELF) | **Landed** (`-Wl,--icf=safe`) | none |
| **P2-4** | `-O2` linker absent | **Landed** (`-Wl,-O2`) | none |
| **P2-5** | RELR absent (PIE) | Genuinely open | deferred by design: needs glibc ≥ 2.36 loader, below Axle's supported floor |
| **P3-8** | coût `--build-id` driver | **Landed** (`--build-id=none` unconditional) | none |
| **P3-9** | `-lrt -lutil` redondants | Mostly covered | already dropped from `NEEDED` by `--as-needed`; a per-target lib list would close the residual at the source |
| **P3-10** | hash-style / RELRO | Genuinely open | tradeoff (eager binding vs startup), a security-policy call, not a pure perf win |

**Lecture d'ensemble.** Chaque flag de cette fiche vit en SSOT nommée dans
`binary/linker/flags.rs` (CONV-005/007) ; le seul finding non purement additif
(P1-1, function-sections) est résolu par un mécanisme différent de celui
envisagé — un post-traitement manuel du module (`post_link.rs`) plutôt
qu'une option de `TargetMachine`, qui n'existe pas dans l'API inkwell 0.9
utilisée ici. Les deux items réellement ouverts (RELR, hash-style/RELRO)
sont l'un bloqué par le plancher glibc supporté, l'autre un arbitrage
sécurité/démarrage — aucun des deux n'est un simple oubli.
