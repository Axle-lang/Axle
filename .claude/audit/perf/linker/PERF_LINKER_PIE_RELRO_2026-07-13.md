# Perf linker — PIE / RELRO / `-z now`

**Date:** 2026-07-13
**Lens:** PIE / RELRO / liaison eager-lazy — coût perf des indirections
GOT/PLT vs durcissement

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Distincte de
> `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE` (qui effleurait
> PIE/indirection/lazy sous l'angle « linkage runtime ») : ici l'angle est
> **le coût cycle des indirections en boucle chaude**. Cible :
> `codegen_kernel/target.rs:24`, `codegen/lib.rs:195-203`
> (`pin_reloc_flags`), `compiler/mod.rs:308-313`, `binary/linker.rs:293-371`.
> `file:line` réels ; `(à confirmer)` = dépend du défaut driver de la distro.

---

## Résumé

Le défaut du *kernel* est **PIC** (`codegen_kernel/target.rs:24 :
`DEFAULT_RELOC = RelocMode::PIC``), mais un **exécutable ELF final sous Linux**
bascule en `RelocMode::Static` (`Compiler::reloc_mode`, `compiler/mod.rs:308-313`,
sur `final_exe && is_linux()`) et reçoit `LINKER_NO_PIE` (`-no-pie`,
`binary/linker/flags.rs:83`, émis `linker.rs:324-326`). Le flag CLI `--pie`
(`cli_args.rs:158`, `:203`) pose un `reloc_override` qui ramène la construction
en `PIC` et supprime le `-no-pie`. Tout artefact **non final** (objets, blobs
bitcode) et toute cible macOS/Windows restent `PIC`. `Compiler` stampe les
module flags PIC/PIE via `pin_reloc_flags` (`lib.rs:195`) — **seulement pour
PIC**, un build `Static` étant position-dépendant et sautant ce stamp
(`lib.rs:201-203`).

Le coût résiduel n'est donc plus le PIE mais le **lien dynamique** : libm / libc
/ pthread sont dynamiques (cf. fiche STATIC_LIBC), donc les appels externes
passent encore par GOT/PLT, avec **binding lazy** (aucun `-z now` passé → défaut
driver = RELRO partiel + PLT paresseux). En boucle chaude appelant
`sin`/`cos`/`pow`, chaque premier appel traverse le stub PLT + le resolver ;
ensuite une indirection GOT permanente. `-z now` + full RELRO résout au
démarrage (pas de check lazy par appel) ; `-fno-plt` remplace le stub par un
appel indirect GOT direct.

Compte : **2 S3 · 1 S4**.

---

## Findings

### [S3] Binding lazy par défaut — aucun `-z now` / `-fno-plt` pour les appels chauds
- **Problème** : l'invocation Unix (`linker.rs:309-371`) ne passe **ni**
  `-Wl,-z,now` **ni** `-fno-plt` — le seul `-z` émis est
  `-Wl,-z,noexecstack` (`linker.rs:335`). Le défaut driver est le binding
  paresseux : le premier appel à chaque symbole dynamique (libm `pow`, `exp`, …) traverse
  le stub PLT → `_dl_runtime_resolve` → réécrit la slot GOT. En boucle, seul le
  premier tour paie, mais le stub PLT reste un saut indirect supplémentaire vs
  `-fno-plt` (appel direct `call *GOT`).
- **Pourquoi** : lazy binding optimise le démarrage d'un programme qui touche
  peu de symboles ; pour un binaire compute qui martèle libm, l'eager binding
  (`-z now`) + full RELRO élimine le check lazy et durcit le GOT en read-only.
  `-fno-plt` supprime l'aller-retour PLT indépendamment.
- **Correction** : en mode opt-in performance, ajouter `-Wl,-z,relro,-z,now`
  + `-fno-plt`. Mesurer sur une charge libm-lourde (`axle bench`) ; le gain est nul sur du calcul pur sans
  appel externe, non-nul dès qu'il y a des transcendantes en boucle.
- **Réf** : `linker.rs:309-371`, fiche STATIC_LIBC (libm dynamique).

### [S3] RELRO laissé au défaut driver — non déterministe selon la distro
- **Problème** : aucune directive RELRO explicite. Le niveau (full / partial /
  none) dépend du défaut du `cc` local `(à confirmer selon la distro)`. Deux
  machines de build peuvent produire des GOT à durcissement différent →
  reproductibilité perf/sécurité floue.
- **Pourquoi** : RELRO partiel (défaut Debian/Ubuntu) laisse le `.got.plt`
  écrivable pour le lazy binding ; full RELRO (`-z now,relro`) le scelle. Le
  choix a un coût perf (eager) et un effet sécurité, et il ne devrait pas être
  implicite.
- **Correction** : rendre RELRO explicite et cohérent avec le mode (PIE →
  `-z relro` partiel par défaut ; mode perf → `-z now,relro`). Le mode par
  défaut est `Static`/-no-pie, mais libc reste dynamique donc le GOT subsiste.
  Documenter dans `.claude/docs/codegen/binary/linker.md`.
- **Réf** : `linker.rs:309-371`, `.claude/docs/codegen/binary/linker.md`.

### [S4] `pin_reloc_flags` stampe PIC seulement — cohérent, à préserver
- **Problème/observation** : `pin_reloc_flags` (`lib.rs:195`) ne pose les
  module flags `PIC Level`/`PIE Level` **que** pour `RelocMode::PIC`, et saute
  pour `Static` (`lib.rs:201-203`). C'est **correct** : stamper un PIE level sur
  un objet à relocations absolues induirait le linker en erreur.
- **Pourquoi** : la cohérence entre les flags de module et le `RelocMode` de la
  `TargetMachine` d'émission est nécessaire ; le code la garantit déjà.
- **Correction** : **aucune** — point fort. C'est ce garde-fou qui rend le
  défaut `Static` de l'exécutable final sûr. À préserver tel quel.
- **Réf** : `lib.rs:179-203`, `compiler/mod.rs:308-313`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | Lazy binding, pas de `-z now`/`-fno-plt` | appels libm chauds plus directs |
| S3 | RELRO implicite (défaut distro) | reproductibilité perf/sécu |
| S4 | `pin_reloc_flags` PIC-only cohérent | — (préserver) |

**Verdict** : le levier majeur est pris — un exécutable ELF final sous Linux
est **non-PIE** par défaut (`RelocMode::Static` → `-no-pie`), avec `--pie` comme
retour opt-in au PIE pour les distros durcies, et `pin_reloc_flags` garantit que
les module flags suivent le `RelocMode`. Ce qui reste est le **binding
dynamique** : libc/libm restent des `.so`, donc GOT/PLT et binding paresseux
subsistent pour les appels externes. Un mode perf opt-in (`-z now` + `-fno-plt`)
est le gain net restant, à mesurer sur une charge libm-lourde. Ne rien changer
au garde-fou `pin_reloc_flags`.
