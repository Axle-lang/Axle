# Perf linker — Identical Code Folding (ICF)

**Date:** 2026-07-13
**Lens:** ICF (`--icf=safe/all`) — repli des corps de fonction binaire-identiques

> Consolidation sprint-12, lentille NEUVE : le repli de code identique par le
> linker. Lecture seule, aucune édition. Cible : l'invocation lld
> le partitionnement en sections et la source de duplication
> (monomorphisation générique). `file:line` réels ; `(à confirmer)` marque
> tout ce qui dépend de la toolchain hôte. Ne duplique pas
> `sprint-11/.../PERF_LINKER_LLD_FLAGS` ni `SECTIONS_STRIP`. Cible :
> `binary/linker.rs:293-371`, `binary/linker/flags.rs`, `post_link.rs:110-130`,
> `compiler/pipeline.rs:137`.

---

## Résumé

ICF **est câblé et effectif** sur la cible qui compte : Linux/ELF reçoit
`-Wl,--icf=safe` + `-Wl,-O2` (`binary/linker.rs:349-350`, consts
`binary/linker/flags.rs:94,96`), et `post_link::apply_section_partitioning`
place chaque fonction définie dans sa propre section `.text.<name>`
(`post_link.rs:110-130`, appelé `compiler/pipeline.rs:137-139`) — la granularité
de section qu'ICF exige. Axle monomorphise ses génériques (comment
`binary/linker/flags.rs:89`) : une même `HashMap<K,V>` instanciée pour plusieurs
types concrets laisse des corps binaire-identiques qu'aucune passe IR ne voit
ensemble (elles vivent dans le `.a` stdlib/runtime déjà compilé). ICF est donc
**le bon outil au bon endroit**. Le choix `safe` (pas `all`) est correct : les
closures prennent l'adresse de fonctions via des adaptateurs
(`expr/fn_value.rs:52-54,83`), donc l'identité de pointeur de fonction doit être
préservée. Windows reçoit son équivalent `/OPT:REF,ICF` (`linker.rs:209`, const
`flags.rs:49`, test `linker.rs:619-635`).

Les fuites sont aux **bords** : (a) désalignement du gate `is_linux`
(sections) vs `else`/`!is_macos` (flag `--icf`) → sur un ELF non-Linux
(FreeBSD) le flag part sans les sections ; (b) macOS ne reçoit aucun équivalent
de repli de code.

Compte : **2 S3 · 1 S4** (dont un point fort à préserver).

---

## Findings

### [S3] ICF passé sur ELF non-Linux, mais sections non partitionnées — repli quasi-nul
- **Problème** : le flag `--icf=safe` est émis dans la branche `else` (tout ce
  qui n'est pas macOS, `linker.rs:318-351`), donc **aussi pour FreeBSD /
  autres ELF**. Mais le partitionnement `.text.<name>` est gaté
  `if self.effective_target().is_linux()` (`compiler/pipeline.rs:137`). Sur un
  ELF non-Linux, ICF reçoit un objet où toutes les fonctions Axle vivent dans
  une unique section `.text` fusionnée → lld ne peut folder que ce que les
  `.a` stdlib/runtime apportent déjà en sections (rustc les émet), le code
  utilisateur monomorphisé reste non-replié.
- **Pourquoi** : ICF opère à la granularité **section**. Sans une section par
  fonction côté objet utilisateur, deux corps identiques restent noyés dans la
  même section et ne sont jamais candidats au repli.
- **Correction** : aligner les deux gates. Soit élargir
  `apply_section_partitioning` à tout ELF (`is_unix() && !is_macos()`), soit
  restreindre `--icf`/`--gc-sections` à `is_linux()`. Le partitionnement est
  sûr sur tout ELF (il ne touche que les fonctions, jamais les globals TLS —
  cf. `post_link.rs:92-99`), donc l'élargir est le fix propre.
- **Réf** : `compiler/pipeline.rs:137`, `binary/linker.rs:318-351`,
  `post_link.rs:110-130`.

### [S3] macOS n'a aucun équivalent de repli de code
- **Problème** : la branche macOS n'émet que `-Wl,-dead_strip` + `-Wl,-S`
  (`linker.rs:315-317`, consts `flags.rs:102,104`). ld64 fait du repli des
  littéraux/cstrings mais **pas
  du code identique** par défaut `(à confirmer)`. Les instanciations
  génériques dupliquées survivent dans le Mach-O.
- **Pourquoi** : `-dead_strip` élimine le mort (recoupe `--gc-sections`), pas
  le dupliqué vivant. ld64 n'expose pas d'ICF de code équivalent à lld ; c'est
  une limite d'outil, pas une omission triviale.
- **Correction** : pas de fix direct côté ld64. Le levier réel est **en amont**
  — une passe IR `mergefunc` sur le module fusionné (les comments
  `linker.rs:346-348` et `flags.rs:90-93` la mentionnent comme « pass-level
  `mergefunc` » complémentaire ; `config.rs` la force à partir de `-O2`, cf. le
  test `mergefunc` du même fichier). macOS bénéficie donc du repli au niveau IR
  dès `-O2`, et l'écart avec Linux se réduit sans dépendre du linker ; il
  subsiste pour tout ce qui vient des `.a` déjà compilés, qu'aucune passe IR ne
  voit.
- **Réf** : `linker.rs:315-317`, comments `linker.rs:346-348`, `flags.rs:90-93`.

### [S4] `--icf=safe` correct, mais aucune preuve sema n'ouvre la voie à `--icf=all`
- **Problème** : `safe` ne folde que les fonctions que lld **prouve** jamais
  address-comparées ; `all` folde plus mais casse l'identité de pointeur. Axle
  choisit `safe` par prudence (comment `linker.rs:324-326`). Or Axle
  internalise tout (`post_link.rs:25-38`) et pourrait, en principe, savoir en
  sema si un programme compare des pointeurs de fonction.
- **Pourquoi** : les closures matérialisent des adaptateurs dont l'adresse est
  prise (`expr/fn_value.rs:52-54,83`, `concurrency/thunk.rs:65`), donc `all` est
  globalement **incorrect** aujourd'hui — le choix `safe` est le bon défaut.
  Passer à `all` demanderait un fait sema « ce programme ne compare aucun
  pointeur de fonction » stampé sur le HIR (contrat CONV-001), ce qui n'existe
  pas et n'en vaut probablement pas le coût.
- **Correction** : **garder `safe`**. Documenter que `all` est bloqué par la
  sémantique des closures, pas par oubli. Point fort à préserver.
- **Réf** : `linker.rs:349`, `expr/fn_value.rs:52-54,83`,
  `concurrency/thunk.rs:65`.

---

## Synthèse

| Sévérité | Finding | Gain attendu |
|---|---|---|
| S3 | ICF flag sans sections sur ELF non-Linux | repli effectif hors Linux (taille) |
| S3 | macOS sans repli de code au link (levier = `mergefunc` IR, actif dès `-O2`) | parité taille cross-OS |
| S4 | `safe` verrouillé par les closures — garder | — (préserver) |

**Verdict** : ICF est correctement câblé et effectif **sur Linux/ELF et sur
Windows** (`/OPT:REF,ICF`), avec le bon choix conservateur (`safe`) dicté par
l'identité des closures. Les deux écarts restants sont des **bords de
portabilité** (ELF non-Linux, macOS), pas un défaut du cœur. Priorité : aligner
les deux gates `is_linux` (sections) / `!is_macos` (flag) — c'est un one-liner
qui débloque ICF sur tout ELF sans risque. Ne pas toucher `safe`.
