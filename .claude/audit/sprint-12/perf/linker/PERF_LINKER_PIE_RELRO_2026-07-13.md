# Perf linker — PIE / RELRO / `-z now`

**Date:** 2026-07-13
**Lens:** PIE / RELRO / liaison eager-lazy — coût perf des indirections
GOT/PLT vs durcissement

> Consolidation sprint-12, lentille NEUVE. Lecture seule. Distincte de
> `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE` (qui effleurait
> PIE/indirection/lazy sous l'angle « linkage runtime ») : ici l'angle est
> **le coût cycle des indirections en boucle chaude** et le levier
> `RelocMode::Static` déjà exposé mais jamais câblé. Cible :
> `codegen_kernel/target.rs:19-23`, `codegen/lib.rs:163-190`
> (`pin_reloc_flags`), `compiler/mod.rs:56-190`, `binary/linker.rs:301-351`.
> `file:line` réels ; `(à confirmer)` = dépend du défaut driver de la distro.

---

## Résumé

Le défaut de relocation est **PIC** (`codegen_kernel/target.rs:23 :
`DEFAULT_RELOC = RelocMode::PIC``), donc le driver `cc` produit un
exécutable **PIE** (`-pie` par défaut sur les distros modernes). `Compiler`
stampe alors les flags de module PIC/PIE via `pin_reloc_flags`
(`lib.rs:181-190`) — **seulement pour PIC**, un build `Static` étant
position-dépendant et sautant ce stamp (`lib.rs:169-176`). Un chemin
`RelocMode::Static` existe (`compiler/mod.rs:159-163`,
`with_reloc_mode(Static)`) mais **aucun flag CLI ne le sélectionne** : tous
les binaires produits sont PIE.

Le coût perf du PIE est réel pour un langage compute : accès aux globals via
RIP-relative (peu cher) mais **appels dynamiques via PLT** (libm/libc/pthread
sont dynamiques, cf. fiche STATIC_LIBC) avec **binding lazy** (aucun `-z now`
passé → défaut driver = RELRO partiel + PLT paresseux). En boucle chaude
appelant `sin`/`cos`/`pow`, chaque premier appel traverse le stub PLT + le
resolver ; ensuite une indirection GOT permanente. `-z now` + full RELRO
résout au démarrage (pas de check lazy par appel), `-fno-plt` remplace le stub
par un appel indirect GOT direct, et `RelocMode::Static`/`-no-pie` supprime
**entièrement** GOT/PLT pour un exécutable auto-contenu.

Compte : **1 S2 · 2 S3 · 1 S4**.

---

## Findings

### [S2] `RelocMode::Static` / `-no-pie` exposé mais non câblé — aucun binaire ne l'utilise
- **Problème** : `Compiler::with_reloc_mode(RelocMode::Static)` existe
  (`compiler/mod.rs:159-163`) et `pin_reloc_flags` gère proprement le cas
  (skip du stamp PIC, `lib.rs:187-188`), mais le CLI ne l'active jamais —
  `make_compiler` (`cli/pipeline/mod.rs`) ne pose ni `--static`/`--no-pie` ni
  `with_reloc_mode`. Le défaut PIC/PIE s'applique à 100 % des builds, y compris
  `-O`-élevé compute-lourd où l'indirection GOT/PLT coûte le plus.
- **Pourquoi** : PIE impose que tout accès à un symbole externe (libm dynamique)
  passe par GOT/PLT. Un exécutable `Static`/`-no-pie` adresse directement
  (relocations absolues résolues au link) → zéro indirection sur les appels et
  les globals. Pour un binaire de calcul court-l-lived, c'est aussi un gain de
  **démarrage** (pas de relocation PIE à appliquer par ld.so).
- **Correction** : exposer un flag CLI `--no-pie` / `--static-reloc` qui appelle
  `with_reloc_mode(RelocMode::Static)` et ajoute `-no-pie` à l'invocation
  `cc` (`linker.rs:configure_unix_linker`). Trade-off à documenter : perte
  d'ASLR (durcissement). Défaut = PIE (statu quo, sûr) ; opt-in perf pour les
  charges compute mesurées.
- **Réf** : `compiler/mod.rs:159-163`, `lib.rs:181-190`,
  `codegen_kernel/target.rs:23`, `cli/pipeline/mod.rs:280-286`.

### [S3] Binding lazy par défaut — aucun `-z now` / `-fno-plt` pour les appels chauds
- **Problème** : l'invocation Unix (`linker.rs:308-347`) ne passe **ni**
  `-Wl,-z,now` **ni** `-fno-plt`. Le défaut driver est le binding paresseux :
  le premier appel à chaque symbole dynamique (libm `pow`, `exp`, …) traverse
  le stub PLT → `_dl_runtime_resolve` → réécrit la slot GOT. En boucle, seul le
  premier tour paie, mais le stub PLT reste un saut indirect supplémentaire vs
  `-fno-plt` (appel direct `call *GOT`).
- **Pourquoi** : lazy binding optimise le démarrage d'un programme qui touche
  peu de symboles ; pour un binaire compute qui martèle libm, l'eager binding
  (`-z now`) + full RELRO élimine le check lazy et durcit le GOT en read-only.
  `-fno-plt` supprime l'aller-retour PLT indépendamment.
- **Correction** : coupler au flag perf du finding S2 — en mode opt-in
  performance, ajouter `-Wl,-z,relro,-z,now` + `-fno-plt`. Mesurer sur une
  charge libm-lourde (`axle bench`) ; le gain est nul sur du calcul pur sans
  appel externe, non-nul dès qu'il y a des transcendantes en boucle.
- **Réf** : `linker.rs:308-347` (aucun `-z`), fiche STATIC_LIBC (libm
  dynamique).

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
  `-z relro` partiel par défaut ; mode perf → `-z now,relro` ; `Static`/-no-pie
  → RELRO sans objet). Documenter dans `docs/codegen/binary/linker.md`.
- **Réf** : `linker.rs:308-347`, `docs/codegen/binary/linker.md`.

### [S4] `pin_reloc_flags` stampe PIC seulement — cohérent, à préserver
- **Problème/observation** : `pin_reloc_flags` (`lib.rs:181-190`) ne pose les
  module flags `PIC Level`/`PIE Level` **que** pour `RelocMode::PIC`, et saute
  pour `Static` (`lib.rs:187`). C'est **correct** : stamper un PIE level sur un
  objet à relocations absolues induirait le linker en erreur (`lib.rs:169-176`).
- **Pourquoi** : la cohérence entre les flags de module et le `RelocMode` de la
  `TargetMachine` d'émission est nécessaire ; le code la garantit déjà.
- **Correction** : **aucune** — point fort. Le jour où le S2 câble `Static`,
  ce garde-fou évite le miscompile silencieux. À préserver tel quel.
- **Réf** : `lib.rs:163-190`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S2 | `Static`/`-no-pie` exposé mais jamais câblé | −indirections GOT/PLT, démarrage (opt-in) |
| S3 | Lazy binding, pas de `-z now`/`-fno-plt` | appels libm chauds plus directs |
| S3 | RELRO implicite (défaut distro) | reproductibilité perf/sécu |
| S4 | `pin_reloc_flags` PIC-only cohérent | — (préserver) |

**Verdict** : Axle produit **exclusivement du PIE avec binding lazy**, un
défaut sûr mais sous-optimal pour la charge compute qui appelle des
transcendantes dynamiques en boucle. Le levier majeur (`RelocMode::Static`)
est **déjà implémenté et sûrement gardé** (`pin_reloc_flags`) — il ne manque
que le flag CLI qui l'active et l'ajout `-no-pie` à l'invocation. Un mode perf
opt-in (`--no-pie` + `-z now` + `-fno-plt`) est le gain net, à mesurer, sans
toucher le défaut durci. Ne rien changer au défaut PIE ni au garde-fou
`pin_reloc_flags`.
