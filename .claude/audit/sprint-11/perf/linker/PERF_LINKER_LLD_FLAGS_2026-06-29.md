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
`configure_unix_linker` (`linker.rs:303-343`). Il pose déjà
`--gc-sections`, le strip conditionnel (`--strip-all` release /
`--strip-debug` sous `AXLE_DEBUG_INFO`), `--as-needed`, `-z noexecstack` et
`--exclude-libs,ALL` (const SSOT dans `binary/linker/flags.rs`). Il manque les
leviers de **réduction de taille** restants (ICF Unix, `-O2` linker, RELR).
Surtout, le `--gc-sections` présent est **largement inopérant** parce que la
`TargetMachine` (`object.rs:211-220`) n'émet pas l'objet en function-sections /
data-sections : le DCE au link n'a rien à trancher au grain fonction.

- **P1 — hot (le gain de taille/DCE est réel et bloqué aujourd'hui)**
  - [P1-1] `--gc-sections` sans `-ffunction-sections`/`-fdata-sections` à
    l'émission → DCE au link quasi no-op sur l'objet Axle.
  - [P1-2] `--icf=all` absent (chemins ELF + macOS) → aucun folding des
    fonctions identiques (thunks, monomorphisations génériques, dtors).

- **P2 — gains nets, à coût d'implémentation faible**
  - [P2-4] `-O2` linker absent → pas de tail-merge des chaînes `.rodata`,
    pas de dédup agressive.
  - [P2-5] RELR (`-z pack-relative-relocs`) absent pour le PIE → section
    de relocations grasse + relocation runtime plus lente au démarrage.

- **P3 — durcissement / nettoyage, gain perf marginal**
  - [P3-8] coût d'un `--build-id` injecté par le driver gcc (à confirmer).
  - [P3-9] `-lrt -lutil` redondants sur glibc ≥ 2.34 / musl — désormais
    filtrés du `NEEDED` par `--as-needed` (présent).
  - [P3-10] `--hash-style=gnu` / RELRO (`-z relro -z now`) — démarrage vs
    durcissement (tradeoff, pas un pur gain perf).

---

## Findings

### [P1-1] — **crates/axle_codegen/src/binary/linker.rs:320** (croisé `object.rs:211-220`)

**Gap.** Le chemin Linux/BSD passe `-Wl,--gc-sections`
(`linker.rs:319-322`) :

```
} else {
    cmd.arg("-Wl,--gc-sections");
    // strip conditionnel + as-needed + noexecstack ajoutés ensuite
}
```

Mais `--gc-sections` ne peut éliminer du code mort qu'au **grain
section**. Or l'objet `module.o` est produit par
`create_target_machine` (`object.rs:211-220`) **sans** activer
`FunctionSections` / `DataSections` : LLVM agglomère alors tout le code
dans un `.text` unique (et les data dans `.data`/`.rodata` uniques). Le
linker n'a donc **aucune frontière** pour retirer une fonction inutilisée
de l'objet Axle ; `--gc-sections` ne récupère que des sections déjà
entières et non référencées (rare pour le module principal). Le gain
attendu de DCE au link est en pratique proche de zéro sur l'objet émis.
(Les `.a` Axle restent élagués au grain *membre d'archive*, ce qui est
indépendant de ce flag.)

**Fix.** Émettre l'objet en function-/data-sections pour que
`--gc-sections` ait des frontières à trancher. C'est un **prérequis
codegen** (voir ci-dessous), pas un flag linker à ajouter ici. Une fois
les sections par fonction en place, `--gc-sections` retire réellement
les fonctions stdlib/runtime non atteintes par le programme.

**Gain attendu.** Binaire plus petit (souvent 5–20 % de `.text` sur un
programme qui ne touche qu'une fraction de la stdlib) ; aucun impact
runtime (DCE = pur retrait).

**Prérequis codegen.** `TargetMachine` doit être créée avec
`FunctionSections = true` / `DataSections = true`. L'appel
`object.rs:211` (`target.create_target_machine(...)`) n'expose **pas** ce
réglage dans la signature inkwell 0.9 utilisée ici (à confirmer : inkwell
0.9 n'offre pas `TargetMachineOptions`/`set_function_sections` ; il
faudrait soit une option LLVM passée autrement, soit un bump inkwell).
À cadrer avec le pipeline de passes codegen
(`.claude/docs/codegen/optimization/`).

**Ref.** `linker.rs:319-322`, `object.rs:211-220`,
`.claude/docs/codegen/binary/linker.md:49-51`.

---

### [P1-2] — **crates/axle_codegen/src/binary/linker.rs:316-322**

**Gap.** Aucun **Identical Code Folding**. Le chemin ELF ne passe pas
`--icf=all`, le chemin macOS ne passe pas son équivalent. lld (ELF)
supporte `--icf=all` (fold de sections au contenu identique) ; c'est un
levier de taille majeur pour un langage qui **monomorphise les
génériques** et émet des thunks/dtors répétitifs (beaucoup de fonctions
au corps bit-à-bit identique). Nuance plateforme : `lld-link` (Windows,
`configure_windows_linker`, `linker.rs:205-236`) active **`/OPT:ICF`
par défaut** en l'absence de `/DEBUG`, donc Windows folde déjà
gratuitement ; le trou est **Unix/ELF + macOS**.

**Fix.** Ajouter `-Wl,--icf=all` sur le chemin ELF (et l'équivalent
`-Wl,--icf=all` est aussi compris par lld-link, mais inutile car déjà
défaut). ICF est plus efficace au grain fonction → bénéficie du même
prérequis function-sections que P1-1.

**Gain attendu.** Binaire plus petit (folding des fonctions identiques) ;
neutre à légèrement positif au runtime (meilleure densité I-cache). Sur
du code génériquement monomorphisé, le gain peut être substantiel.

**Prérequis codegen.** Idem P1-1 : function-sections rend l'ICF efficace
au grain fonction ; sans lui l'ICF n'opère qu'au grain section agglomérée
(quasi nul). (à confirmer : `--icf=all` peut nécessiter
`--icf=all --print-icf-sections` pour audit, non requis en prod.)

**Ref.** `linker.rs:316-322` (chemin Unix), `linker.rs:205-236` (Windows,
défaut ICF), `.claude/docs/codegen/binary/linker.md:49-51`.

---

### [P2-4] — **crates/axle_codegen/src/binary/linker.rs:313**

**Gap.** Le linker tourne au niveau d'optimisation par défaut
(`-O0` côté lld) : seul `-fuse-ld=lld` est passé, jamais `-Wl,-O2`. lld à
`-O2` active le **tail-merging des chaînes** (`.rodata` / sections
mergeables `SHF_MERGE|SHF_STRINGS`) et une dédup plus agressive — utile
pour un compilateur qui émet beaucoup de littéraux string et de noms de
type (RTTI / messages).

**Fix.** Ajouter `-Wl,-O2`. (Windows : `lld-link` fait `/OPT:REF` par
défaut hors `/DEBUG` ; pas d'action requise côté MSVC.)

**Gain attendu.** Binaire plus petit (fusion des suffixes de chaînes
communs) ; coût de link négligeable (lld reste multithreadé).

**Prérequis codegen.** Pour que le tail-merge morde, les littéraux
doivent être émis dans des sections mergeables (`.rodata.str1.*`) — c'est
en général ce que fait LLVM par défaut, donc **probablement déjà
satisfait** (à confirmer en lisant l'asm émis :
`build --emit=asm`).

**Ref.** `linker.rs:313`.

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

### [P3-8] — **crates/axle_codegen/src/binary/linker.rs:313**

**Gap.** Le driver gcc des distros injecte fréquemment `--build-id` via
ses specs ; calculer le build-id impose un hash de tout l'output en fin
de link (coût mesurable sur gros binaires, et nuit à la reproductibilité
bit-à-bit visée par `TargetCpu::Generic`, `object.rs:26-40`).

**Fix.** Si profilé comme non négligeable, passer
`-Wl,--build-id=none` (ou `=sha1` explicite si l'identité est requise).

**Gain attendu.** Link légèrement plus rapide + sortie reproductible.

**Prérequis codegen.** Aucun. (à confirmer : dépend du driver/distro —
non observable en lecture statique, à mesurer avec `--build --timings`.)

**Ref.** `linker.rs:313`, `object.rs:26-40` (objectif reproductibilité).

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

| Prio | Finding | Fichier:ligne | Action | Gain | Prérequis codegen |
|---|---|---|---|---|---|
| **P1-1** | `--gc-sections` inopérant (pas de function-sections) | `linker.rs:320` + `object.rs:211` | activer function/data-sections à l'émission objet | binaire ↓ (DCE réel) | **oui** : `TargetMachine` function/data-sections (API inkwell à confirmer) |
| **P1-2** | `--icf=all` absent (ELF/macOS) | `linker.rs:316-322` | `-Wl,--icf=all` (ELF) | binaire ↓ (fold monomorphisations) | dépend de P1-1 pour grain fonction |
| **P2-4** | `-O2` linker absent | `linker.rs:313` | `-Wl,-O2` | binaire ↓ (tail-merge strings) | sections mergeables (proba. déjà) |
| **P2-5** | RELR absent (PIE) | `linker.rs:313-343` + `object.rs:217` | `-Wl,-z,pack-relative-relocs` | binaire ↓ + démarrage ↑ | runtime glibc ≥ 2.36 (à confirmer) |
| **P3-8** | coût `--build-id` driver | `linker.rs:313` | `-Wl,--build-id=none` si profilé | link ↑ + reproductible | non (à mesurer) |
| **P3-9** | `-lrt -lutil` redondants | `linker.rs:338-339` | couvert par `--as-needed` ; liste par-cible pour fermer | NEEDED ↓ | non |
| **P3-10** | hash-style / RELRO | `linker.rs:313-343` | tradeoff, décision sécurité | ambigu | non |

**Lecture d'ensemble.** Les deux P1 partagent **un seul prérequis
codegen** — émettre l'objet en function-/data-sections via la
`TargetMachine` (`object.rs:211-220`). C'est le déblocage à plus fort
levier : sans lui, `--gc-sections` (déjà présent) et `--icf=all` (à
ajouter) restent largement décoratifs sur l'objet Axle. Les P2 restants
(`-O2`, RELR) sont des ajouts de flags purs sur `configure_unix_linker`
(`linker.rs:303-343`), sans dépendance codegen. À confirmer par mesure :
`build --emit=asm` (grain des sections / sections mergeables) et
`build --timings` (coût link, P3-8). Aucun de ces changements ne doit
introduire de littéral linker hors d'une source unique (esprit SSOT
CONV-005/007 : les flags sont des `const` nommées dans
`binary/linker/flags.rs`).
