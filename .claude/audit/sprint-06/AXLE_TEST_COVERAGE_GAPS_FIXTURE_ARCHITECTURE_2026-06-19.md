# Lacunes de couverture de tests & architecture des fixtures

> **Date** : 19 juin 2026
> **Thématique** : où les tests manquent, comment le corpus est organisé, comment verrouiller les passes critiques.
> **Sévérité** : assurance non-régression — **haute** (le mandat exige de conserver les tests valides ET défectueux).
> **Risque de régression** : nul (on ajoute des tests).

---

## 0. État des lieux (globalement bon)

| Couche | `#[test]` inline | Corpus `.axle` |
|--------|------------------|----------------|
| `axle_sema` | **852** | — |
| `axle_codegen` | **152** | — |
| `axle_hir` | **106** | — |
| `tests/` racine | — | **778** programmes |
| `tests/samples/compile_fail` | — | **177** (annotés `EXPECT_ERROR`) |

C'est un corpus **substantiel et bien structuré** (`compile_pass`, `compile_fail`, `pending_features`, `problems`, `bench`, `programs` jouables : snake/tetris/mario/donut). Ce rapport cible les **trous précis**.

---

## 1. Transforms HIR sans test unitaire inline

**Mesure** (modules de `hir_passes` sans `#[cfg(test)]`/`#[test]`) :

| Pass | Rôle | Criticité | Test inline ? |
|------|------|-----------|---------------|
| `return_widening.rs` | widen les `return` numériques | **dans le bloc de checks bloquants** ⟂ | ❌ **aucun** |
| `materialize_temps.rs` | hoist des temporaires owned-string | précède drop_insertion + ffi_string | ❌ **aucun** |
| `abs_idiom.rs` | reconnaît `abs` manuel | reconnaissance de motif | ❌ **aucun** |

Les autres passes (`const_fold`, `peephole`, `cse`, `dce`, `licm`, `strength_reduce`, `escape`, `drop_insertion`, `inline_trivial`, `monotonic_break`, `self_tail_call`, `uninit_alloc`, `slot_class`, `array_idioms`, `auto_vectorize`) **ont** des tests inline.

### Pourquoi les 3 manquants sont préoccupants

- **`return_widening`** mute la HIR **à l'intérieur du bloc de checks** (`⟂`). Une régression (widen vers le mauvais type, ou pas de widen) produit un mismatch `ret`/return-type que `module.verify()` peut attraper côté codegen, mais **tard** et avec un message LLVM opaque. Un test unitaire qui vérifie « `return i32_expr` dans une fn `i64` insère bien un `Cast` widening » le verrouille à la source.
- **`materialize_temps`** est **load-bearing pour la sûreté mémoire** : il hoiste les temporaires owned-string pour que `ffi_string_ownership` les libère (sinon **leak**, cf. commentaire dans `orchestrate.rs`). Un test « `concat(makeString(), x)` matérialise bien le temporaire en binding nommé » verrouille le contrat anti-leak.
- **`abs_idiom`** : si la reconnaissance régresse, pas de bug de correction (le code non reconnu reste correct), mais une **régression de perf silencieuse**. Test de moindre priorité.

### Recommandation

Ajouter au minimum **un** test unitaire par pass manquant, ciblant le cas nominal + 1 cas négatif (« ne réécrit pas quand … »). Priorité : `materialize_temps` (mémoire) > `return_widening` (correction) > `abs_idiom` (perf).

---

## 2. Codes d'erreur sans fixture défectueuse

Détaillé dans `AXLE_DIAGNOSTICS_QUALITY_ERRORCODE_COVERAGE` §3 : **24 codes** dont la famille borrow/move (`E0502/E0503/E0507/E0508/E0509`) et `E0511` n'ont **aucun** `.axle` `compile_fail`. C'est le trou de test le plus dangereux pour la sûreté mémoire. Rappelé ici car c'est avant tout un problème de **corpus de tests**.

---

## 3. Architecture des fixtures : points de friction

### 3.1 — Pas de capture du *code* exact côté inline ?

Les `compile_fail` annotent `// EXPECT_ERROR: Exxxx`. Vérifier que le harness qui les exécute (probablement dans `tests/` ou un test runner) :
- **échoue** si le code attendu n'est **pas** émis (le check a régressé → silence),
- **échoue** si un **autre** code est émis (mauvais diagnostic),
- gère les fichiers à **plusieurs** `EXPECT_ERROR` (cf. `array_cast_to_int_rejected.axle` qui en mentionne deux).

Si le harness se contente de vérifier `result.is_failed` (au moins une erreur), alors un fixture `E0501` qui se met à émettre `E0001` resterait **vert** — faux positif de couverture. C'est un point à **auditer dans le runner** (hors périmètre sema/codegen mais critique pour la valeur du corpus).

### 3.2 — `pending_features` vs `problems` : sémantique claire ?

Le dossier `tests/samples/pending_features` et `tests/samples/problems` doivent avoir une sémantique **non ambiguë** :
- `pending_features` = doit échouer **aujourd'hui** (feature pas encore là) mais réussira plus tard → ne doit pas être confondu avec `compile_fail` (qui doit échouer **pour toujours**).
- Un fixture mal classé (un vrai bug rangé dans `pending_features`) masque un défaut.

Recommandation : un `README.md` par sous-dossier de `tests/samples/` précisant le contrat exact (« tout `.axle` ici DOIT … »).

---

## 4. Tests d'invariants inter-passes manquants (cross-ref rapport 05)

Le rapport « Sûreté mémoire » recommande 3 tests croisés qui n'existent pas encore :
- **escape ↔ ownership** : un `Borrowed`-param qui stocke son référent → doit être `is_failed` (verrouille la confiance d'escape).
- **drop_insertion unicité-free** : aliasing single-owner → un seul `free` émis.
- **const_fold invariant** : `signed_range_of` exhaustif (test que tout type `is_integer` a une plage).

Ces tests *inter-passes* sont plus précieux que des tests unitaires isolés : ils verrouillent les **contrats** entre passes, là où les bugs mémoire naissent.

---

## 5. Synthèse & plan

| # | Trou | Action | Priorité |
|---|------|--------|----------|
| 1 | `materialize_temps` sans test | test hoist anti-leak | **haute** |
| 1 | `return_widening` sans test | test widen i32→i64 | haute |
| 1 | `abs_idiom` sans test | test reconnaissance | basse |
| 2 | 24 codes sans `compile_fail` (borrow/move) | fixtures défectueux | **haute** |
| 3.1 | harness `compile_fail` trop laxiste ? | auditer le runner (code exact, pas juste is_failed) | **haute** |
| 3.2 | sémantique `pending_features`/`problems` | README de contrat par dossier | moyenne |
| 4 | tests inter-passes mémoire | 3 tests croisés (rapport 05) | **haute** |

**Message clé** : le corpus est riche mais sa **valeur de non-régression dépend de la rigueur du harness** (point 3.1) et de la **couverture des garde-fous mémoire** (points 2 et 4). Combler ces trous est l'investissement de test le plus rentable avant l'ouverture publique.
