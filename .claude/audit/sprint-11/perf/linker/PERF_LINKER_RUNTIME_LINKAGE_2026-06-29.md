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
gc-sections, strip-debug, lookup relocatable). Mais il **laisse sur la table
les leviers perf de linkage runtime les plus rentables** : tout est compilé
`RelocMode::PIC` (donc binaire PIE sur Linux → indirection PLT/GOT sur **chaque
appel runtime chaud** + relocations au démarrage), les symboles natifs chauds
du runtime (`axle_refcount_increment/decrement`, `axle_arena_allocate`,
`axle_shared_alloc`) vivent dans `libaxle_runtime.a` **en code natif non
inlinable** (seuls les deux modules `.axle` console/lang sont en bitcode), et le
link traîne `-lrt -lutil -lpthread -ldl -lm` **sans `--as-needed`** ni
`--exclude-libs` ni `-z now`.

- **P1 (hot)** — F1 `RelocMode::PIC` codé en dur → PIE → indirection PLT sur les
  appels runtime chauds + relocs au démarrage ; F2 refcount/arena natifs hors
  bitcode → jamais inlinés/LTO dans les boucles chaudes user.
- **P2** — F3 pas de `-Wl,--as-needed` (DT_NEEDED inutiles) ; F4 `-lrt`/`-lutil`
  redondants sur glibc ≥ 2.34 ; F5 pas de `-Wl,--exclude-libs,ALL` (dynsym
  gonflé, pas de direct-binding) ; F6 binding lazy par défaut, pas de `-z now`.
- **P3** — F7 `.a` runtime bâti `target-cpu=generic`, non re-tuné au `--native`
  user ; F8 pas d'ICF (`--icf=all`) ; F9 `CodeModel::Small` validé (pas un gap).

---

## Findings

### [P1-hot] — **object.rs:217**, **compiler/pipeline.rs:106 & 166**, **lib.rs:183** — `RelocMode::PIC` codé en dur partout
**Gap.** Les quatre points de création de `TargetMachine` passent tous
`RelocMode::PIC` en littéral :
- `binary/object.rs:217` (`write_module_to_file`, chemin object-emit final),
- `compiler/pipeline.rs:106` (`strip_dead_globals`),
- `compiler/pipeline.rs:166` (`pass_target_machine`, le pipeline d'opt),
- `lib.rs:183` (target machine générique).

Sur Linux/ELF, PIC produit un exécutable **PIE**. Conséquences perf pour un
binaire Axle qui est une *application* finale (pas une bibliothèque partagée) :
1. **Chaque appel vers le runtime** (`axle_refcount_increment`,
   `axle_refcount_decrement`, `axle_arena_allocate`, `axle_shared_alloc`,
   `axle_mutex_lock`…) passe par une entrée **PLT** + résolution **GOT** au lieu
   d'un `call` direct PC-relatif. Sur une boucle qui inc/dec un refcount à
   chaque itération, c'est une indirection ajoutée sur le chemin le plus chaud.
2. Les accès aux **données globales** (table de seed de hash, vtables, globals
   stdlib) passent par le GOT (un load de plus) au lieu d'un adressage
   PC-relatif direct.
3. Au **démarrage**, le loader applique les relocations `R_X86_64_RELATIVE` du
   PIE (coût O(#relocations)) avant d'entrer dans `main`.

Le commentaire de `object.rs:28-34` justifie `Generic` vs `Native` pour la
repro, mais **personne ne justifie PIC** : c'est un défaut hérité non remis en
cause pour la cible « exécutable autonome ».

**Fix.** Pour les cibles *exécutable* non-Windows, choisir
`RelocMode::Static` (ou `DynamicNoPic`) et passer `-no-pie` au driver cc dans
`configure_unix_linker` (`linker.rs:303`). Garder `PIC` pour : (a) la cible
Windows (déjà gérée à part), (b) la génération des **blobs bitcode stdlib/runtime
reproductibles** (`compile_hir_to_bitcode`, qui bypass `prepare_user_module`),
(c) une cible cross où l'environnement l'exige. Le `RelocMode` doit devenir un
champ dérivé de `TargetSpec` + intention (exe vs blob), pas un littéral — à
router comme un *fait* (cohérent avec l'esprit CONV-001 : la décision de forme
est prise en amont, pas redécidée à 4 endroits).

**Gain attendu.** Hot-call : suppression de l'indirection PLT/GOT sur tous les
appels runtime chauds (refcount/arena) — mesurable sur une boucle allocatrice
ou ref-comptée serrée. Startup : moins de relocations à traiter avant `main`
(gain net sur les binaires courts / micro-bench). À mesurer via
`axle bench` avant/après sur `tests/debug/intensive.axle` + lecture `--emit=asm`
(disparition des `@plt`).
**Ref.** `object.rs:211-220`, `pipeline.rs:98-109`, `pipeline.rs:160-171`,
`lib.rs:178-185` ; doc `.claude/docs/codegen/binary/linker.md` (à compléter avec
la politique reloc).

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

### [P2] — **linker.rs:335-339** — pas de `-Wl,--as-needed` : tous les libs deviennent DT_NEEDED
**Gap.** `configure_unix_linker` ajoute inconditionnellement
`-lpthread -ldl -lm -lrt -lutil` (`linker.rs:335-339`). Sans `--as-needed`, lld
insère une entrée **DT_NEEDED** pour chacune **même si aucun symbole n'en est
référencé**. Au démarrage, le dynamic loader doit `mmap` + traiter chaque objet
partagé listé (résolution de la table, application des relocs de la lib). Pour un
binaire Axle qui n'utilise ni threads ni `libutil`, ce sont des bibliothèques
chargées pour rien.

**Fix.** Encadrer les `-l*` par `-Wl,--as-needed` (et éventuellement
`-Wl,--no-as-needed` rétabli après si une lib doit rester forcée). lld ne garde
alors un DT_NEEDED que si un symbole indéfini est effectivement satisfait par la
lib.
**Gain attendu.** Startup : moins d'objets partagés à charger/relocaliser avant
`main` (gain net et reproductible sur les binaires courts, typiques des
micro-bench `axle bench`). Aucun effet sur le hot-path après démarrage.
**Ref.** `linker.rs:328-339` ; doc linker.md §"Unix".

---

### [P2] — **linker.rs:338-339** — `-lrt` / `-lutil` redondants sur glibc ≥ 2.34
**Gap.** Depuis glibc 2.34, les symboles de `librt` (`clock_*`, `shm_*`,
timers POSIX) et de `libutil` sont **repliés dans `libc.so.6`** ; `librt.so` /
`libutil.so` ne sont plus que des stubs vides conservés pour compat. Les pulls
explicites `linker.rs:338` (`-lrt`) et `linker.rs:339` (`-lutil`) ajoutent donc
deux DT_NEEDED qui ne résolvent rien sur une distro moderne. Le commentaire
amont (`linker.rs:328-334`) reconnaît déjà le caractère « usually pulled in
transitively » mais les garde « explicit » par prudence musl.

**Fix.** Combiné à F3 (`--as-needed`), ces deux entrées disparaîtraient
automatiquement quand aucun symbole n'est requis. Idéalement, per-target lib
list (glibc moderne : drop `-lrt -lutil` ; musl : déjà fold dans libc) — la TODO
est notée dans le commentaire mais non implémentée.
**Note watchdog.** `tools/check_single_libc_binding.sh` ne voit **que** les
`@link_name(...)` côté `.axle` (`ffi/*`) ; ces pulls driver-level
(`-lrt`/`-lutil`/`-lm`) lui sont **invisibles**. La dédup libc est donc garantie
côté surface Axle mais pas côté ligne de commande linker — angle mort à
documenter.
**Gain attendu.** Startup : −2 DT_NEEDED sur la cible glibc moderne (mineur mais
gratuit). Aucun risque correctness (les symboles restent dans libc).
**Ref.** `linker.rs:328-339` ; `tools/check_single_libc_binding.sh`.

---

### [P2] — **linker.rs:303-343** — pas de `-Wl,--exclude-libs,ALL` : symboles runtime/stdlib exportés dans `.dynsym`
**Gap.** Les staticlibs `libaxle_runtime.a` / `libaxle_stdlib.a` apportent une
foule de symboles `axle_*` / `__axle_*`. Sans `--exclude-libs,ALL`, lld peut
laisser certains de ces symboles dans la **table de symboles dynamiques**
(`.dynsym`) de l'exécutable. Effets : `.dynsym`/`.dynstr` plus gros (binaire +
lourd → plus de pages à mapper au démarrage), et surtout l'éditeur de liens
dynamique doit considérer ces symboles comme **interposables**, ce qui empêche
le *direct binding* et peut maintenir une indirection GOT là où un binding local
suffirait. `internalize_post_link` (`post_link.rs:25`) ne traite **que** le
module LLVM user, pas le code natif des `.a` — il ne peut donc pas cacher ces
symboles.

**Fix.** Sur ELF, ajouter `-Wl,--exclude-libs,ALL` (cache de la table dynamique
tout symbole provenant d'archives statiques). Compatible avec le statut
« exécutable autonome » du binaire Axle (rien n'a besoin de `dlopen` les
symboles runtime).
**Gain attendu.** Startup : `.dynsym` réduit → moins à charger ; et, conjugué à
F1 (Static), favorise le binding local direct (moins d'indirection résiduelle).
**Ref.** `linker.rs:303-343`, `post_link.rs:25-38`.

---

### [P2] — **linker.rs:313-343** — binding paresseux par défaut, pas de `-z now` / RELRO
**Gap.** Aucun `-Wl,-z,now` ni `-Wl,-z,relro`. Le binding **lazy** par défaut
laisse la résolution PLT des symboles runtime au **premier appel** (latence sur
le premier inc/dec refcount, premier `arena_allocate`…) et garde le GOT
inscriptible. Sous PIE (F1 non corrigé), la première invocation de chaque
symbole runtime paie le resolver `_dl_runtime_resolve`.

**Fix.** Pour un exécutable de courte durée typique des bench, `-z now`
front-charge la résolution (supprime la latence first-call dispersée) et `-z
relro` (full RELRO) marque le GOT en lecture seule. **Subsumé par F1** : passer
en `RelocMode::Static`/`-no-pie` supprime carrément la PLT pour le runtime
statiquement lié, rendant `-z now` sans objet pour ces symboles.
**Gain attendu.** Mineur isolément ; pertinent surtout comme durcissement +
suppression de la latence first-call si F1 n'est pas retenu. À ne retenir que
**si** PIE reste imposé pour une raison de sécurité.
**Ref.** `linker.rs:313-343`.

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

### [P3] — **linker.rs:316-322** — gc-sections présent, mais pas d'ICF (`--icf=all`)
**Gap.** Le dead-strip est en place (`-Wl,--gc-sections` + `-Wl,--strip-debug`
ELF, `-dead_strip -S` Mach-O, `linker.rs:316-322`) — bon. Mais lld supporte
`--icf=all` (Identical Code Folding) qui fusionne les fonctions au corps
identique (fréquent avec les monomorphisations stdlib — HashMap×N, façades). Non
activé.
**Fix.** Ajouter `-Wl,--icf=all` sur ELF (lld le gère ; ld.bfd non, mais on est
toujours sur lld via `-fuse-ld=lld`, `linker.rs:313`).
**Gain attendu.** Taille binaire ↓ (moins de pages → léger gain startup +
meilleure densité I-cache sur les façades dupliquées). Pas d'effet hot-path
direct.
**Ref.** `linker.rs:313-322`.

---

### [validé, pas un gap] — **object.rs:218** — `CodeModel::Small`
`CodeModel::Small` est le bon choix pour des exécutables petits/moyens
(adressage 32-bit PC-relatif direct, pas de séquences `movabs` du modèle Large).
Aucune action ; mentionné pour fermer la question « code model » de la lentille.
**Ref.** `object.rs:218`, `pipeline.rs:107 & 167`, `lib.rs:184`.

---

## Synthèse priorisée

| # | Prio | Fichier:ligne | Levier | Gain (startup / hot-call) |
|---|------|---------------|--------|----------------------------|
| F1 | **P1-hot** | object.rs:217 ; pipeline.rs:106,166 ; lib.rs:183 | `RelocMode::Static`/`-no-pie` pour exe ELF (garder PIC pour blobs bitcode) | hot : −PLT/GOT sur appels runtime ; startup : −relocs PIE |
| F2 | **P1-hot** | runtime/lib.rs:46 ; runtime/Cargo.toml | refcount/arena natifs en bitcode (fold + inline + internalize) ou LTO d'archive | hot : inline inc/dec & bump-alloc dans boucles chaudes |
| F3 | P2 | linker.rs:335-339 | `-Wl,--as-needed` autour des `-l*` | startup : −DT_NEEDED inutiles |
| F4 | P2 | linker.rs:338-339 | drop `-lrt`/`-lutil` (glibc ≥2.34) ; invisible au watchdog libc | startup : −2 DT_NEEDED |
| F5 | P2 | linker.rs:303-343 | `-Wl,--exclude-libs,ALL` | startup : .dynsym ↓ ; favorise direct-binding |
| F6 | P2 | linker.rs:313-343 | `-z now`/`-z relro` (subsumé par F1 ; sinon si PIE imposé) | first-call latency ↓ ; durcissement |
| F7 | P3 | runtime/Cargo.toml ; Cargo.toml:124 | `.a` runtime non re-tuné `--native` (recouvert par F2) | marginal (memcpy/arène) |
| F8 | P3 | linker.rs:316-322 | `-Wl,--icf=all` | taille ↓ → I-cache/startup léger |
| F9 | — | object.rs:218 | `CodeModel::Small` validé | (rien) |

**Ordre d'attaque recommandé.** F1 d'abord (le plus gros levier hot+startup, et
préalable qui rend F6 caduc) ; mesurer `axle bench` + `--emit=asm` (disparition
des `@plt`) avant/après. Puis F2 (structurel : exige de décider quoi fold en
bitcode) pour faire tomber le coût d'appel runtime résiduel. Enfin le quartet
linker bon-marché F3/F4/F5/F8 d'un seul tenant dans `configure_unix_linker`
(`linker.rs:303-343`), bénéfice startup cumulatif et sans risque correctness.
Garde-fous : F1/F2 ne doivent jamais s'appliquer à `compile_hir_to_bitcode`
(blobs reproductibles, doivent rester PIC/generic) ni aux cibles cross/Windows
— router le choix comme un *fait* dérivé de `TargetSpec`+intention plutôt qu'un
littéral dupliqué (esprit CONV-001/CONV-007). Toujours re-mesurer : un delta
dans la std-dev n'est pas un gain.
