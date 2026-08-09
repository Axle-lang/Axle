# Sprint-12 — campagne d'audit (2026-07-13)

> **État vérifié le 9 août 2026.** Cette campagne n'a **jamais été triée** : aucun de
> ses constats n'est monté dans `remaining.md` ni dans `optimisations.md`, et aucune
> passe de remédiation ne l'a suivie. Contrairement aux sprints 06 à 11, rien ne peut
> donc être élagué en bloc ici — supprimer une fiche perdrait son contenu.

53 fiches, ~210 constats, réparties en quatre familles. Prolonge sprint-11 avec des
**lentilles neuves** : chaque fiche prend un angle non couvert par son homologue
sprint-11 (à consulter avant de rouvrir un fait). Aucun code n'a été modifié pendant
l'audit — consolidation pure, citations `file:line`, claims incertains marqués
**(à confirmer)**.

## Organisation réelle

| Dossier | Portée | Fiches |
|---|---|---|
| `contract/` | contrats sema↔codegen (champs stampés / lus) | 10 |
| `bugs/` | correction front-end (sema, types, ownership, dispatch) | 10 |
| `codegen-bugs/` | correction codegen (HIR → LLVM IR) | 15 |
| `perf/{codegen,linker,runtime}/` | perf émission IR, édition de liens, runtime | 17 |

> Le plan d'origine annonçait 90 fiches sur quinze thématiques ; les huit familles
> supplémentaires (`diagnostics/`, `concurrency/`, `stdlib/`, `memory/`, `frontend/`,
> `lsp/`, `simd/`, `coherence/`) n'ont jamais été écrites. Le tableau ci-dessus est ce
> qui existe.

## Ce que la campagne a trouvé, et ce qui a bougé depuis

**Aucun S1 actif.** Les fiches concluent presque toutes par « Aucun S1/S2 ». Les deux
seules mentions de S1 sont un **latent** (`CONTRACT_CLOSURE_CAPTURE` F2 : la sûreté du
tier `Stack` repose entièrement sur la complétude de l'escape analysis, fail-safe = Heap)
et un marqueur de **priorité perf** (`PERF_CODEGEN_SWITCH_TABLE` : un `match` dense
abaissé en cascade `icmp`/`br` au lieu d'un `switch`). Une conditionnelle reste posée :
`CODEGEN_VTABLE_EMIT` S3-003 devient un S1 si le receveur d'un appel de trait n'est pas
prouvé non-null.

**Quatre constats fermés depuis, retirés des fiches** — chacun vérifié dans l'arbre :

- `PERF_LINKER_PIE_RELRO` S2 — `RelocMode::Static` / `-no-pie` était exposé mais câblé
  nulle part ; `LINKER_NO_PIE` est maintenant émis pour un exécutable ELF final sous
  `RelocMode::Static`, et `--pie` le supprime en ramenant la construction en `PIC`.

- `CODEGEN_PHI_SEAL` S4-001 — un `?` entre `phi_seal()` et `seal()` laissait un φ non
  scellé. `PhiSeal` est `#[must_use]` et `unused_must_use = "deny"` couvre le workspace.
- `SEMA_ID_TABLE_FREEZE` S2 — les deux compteurs de node-ids sont devenus un seul
  `NodeIdAllocator` partagé.
- `CODEGEN_HASH_SEED` S3-003 — **et la fiche avait raison.** Elle décrivait un lien non
  structurel entre les sites qui *lisent* le seed de hachage et le prologue qui
  l'*écrit* ; le drapeau HIR a ensuite répondu pour la mauvaise population, les globales
  ont été lues six fois et écrites nulle part, et tout hachage s'est fait contre la clé
  zéro — sans crash, sans diagnostic. C'est aujourd'hui gardé par
  `check_hash_seed_before_use.sh`, dont l'en-tête raconte l'accident.

Ce dernier point est l'argument pour trier le reste : une fiche de cette campagne a
prédit un défaut de sûreté quatre semaines avant qu'il ne morde, et personne ne l'a lue.

## Couverture de la re-vérification (2026-08-09)

Honnêteté sur ce qui a été contrôlé, pour que le prochain lecteur sache ce qu'il peut
tenir pour vrai :

| Portée | Contrôlé |
|---|---|
| `perf/linker/` (5 fiches) | **oui**, constat par constat contre `binary/linker/flags.rs` et `compiler/pipeline.rs` — `--gc-sections`, `--icf=safe`, `--build-id=none`, `-O2` et `-no-pie` sont tous en place ; le désalignement des gates (sections sur `is_linux` seul, `--gc-sections` sur tout ELF) tient toujours |
| Constats recoupant la campagne de responsabilité (août) | **oui** — `PhiSeal`, compteurs de node-ids, seed de hachage, garde d'entrée de programme, porte `read::program::*` |
| `contract/` (10 fiches) | **partiel** — recensement des constats fait ; vérifiés : RTTI F1 (ouvert, déjà au ledger §15.8), `push_type` append-only (ouvert), tier `Stack` latent (ouvert) |
| `codegen-bugs/` (15), `bugs/` (10), `perf/{codegen,runtime}/` (12) | **non** — recensés et classés par sévérité, pas re-vérifiés ligne à ligne |

Les citations `file:line` des fiches non contrôlées ont quatre semaines de glissement :
les traiter comme des indications de lieu, pas comme des adresses.

## Le travail qui reste

Le triage, avant toute autre chose. Tant que les constats ouverts ne sont pas dans
`remaining.md` (correction) et `optimisations.md` (perf), avec pour chacun ce qui le
bloque, cette campagne est un dossier que personne ne consulte — et sa valeur décroît à
mesure que ses `file:line` glissent.

L'ordre utile : `contract/` d'abord (le recouvrement avec la campagne de responsabilité
d'août est fort, donc plusieurs constats y sont probablement déjà clos), puis
`codegen-bugs/`, puis `bugs/`, puis `perf/` — dont les leviers rejoignent les sections
sprint-11 déjà en place dans `optimisations.md`.

## Sévérités

`S1` crash / UB / corruption mémoire / miscompile / faille — `S2` bug de logique ou
violation d'architecture — `S3` convention / dette — `S4` nit / cosmétique.

## Règle anti-duplication

Chaque fiche cite explicitement la fiche sprint-11 correspondante quand elle recoupe le
même sous-système, et n'y ajoute que du neuf. Les faits établis dans
[`../sprint-11/perf/sema-hir/README.md`](../sprint-11/perf/sema-hir/README.md) restent
valides et ne sont pas re-litigés.
