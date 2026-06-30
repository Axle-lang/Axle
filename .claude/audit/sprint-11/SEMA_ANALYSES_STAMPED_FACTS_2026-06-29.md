# Sema — Stamped-Fact Analyses Audit

**Date:** 2026-06-29

**Scope.** The stamped-fact producers under `crates/axle_sema/src/hir_analyses/`,
i.e. the sema passes whose only job is to write a field codegen reads off the HIR
(CONV-001 "sema decides, codegen reads"). Files audited in full:

- `ffi_string_ownership.rs` (757 lignes, dont ~393 production) — stamps `HirLocal::owns_ffi_string`
- `may_throw.rs` (528 lignes, ~316 production) — stamps `HirProgram::may_throw` + mirror `HirFunction::may_throw`
- `index_signedness/{mod,nonneg,stamp}.rs` — stamps `idx_signedness` / `RangeSignedness`
- `loop_unroll/{mod,nested,random_access,small_unroll,strided}.rs` — stamps `unroll_directive`
- (cross-ref) `hir_analyses/mod.rs` `run_all` scheduler + `lowering-stamps.md` / `effects.md`

`alloc_routing/` is **out of scope** (covered by another agent). The test contract
(`#[cfg(test)]` modules, samples, invariants) was preserved — no edits made; this is
a read-only consolidation audit.

---

## Résumé

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** crash / mémoire / miscompile | **0** (1 S2 escalade potentielle vers S1) |
| **S2** logique / archi | **5** |
| **S3** convention / dette / oversized | **4** |
| **S4** naming / idiome | **2** |

**Verdict global.** Les deux analyses à incidence correctness — `index_signedness`
(soundness OOB) et `may_throw` (cleanup / exceptions avalées) — sont globalement
**saines dans leur direction conservatrice**, MAIS deux trous de couverture méritent
confirmation urgente :

1. **`ffi_string_ownership` — détection d'échappement value-flow-incomplète** : un
   candidat retourné/aliasé via une expression non-`Local` nue (ternaire,
   null-coalesce, match-valeur, rebind `let o = s`) **n'est PAS disqualifié** → le flag
   reste posé → `axle_string_free` au scope-exit **+** transfert au caller =
   **double-free / use-after-free** (S2, escalade S1 si atteignable).
2. **`may_throw` — `Import` / `Lambda` traités comme non-throwing** → sous-taint
   possible → poll d'exception sauté → exception avalée / cleanup non exécuté (S2).

Aucun `.unwrap()`, `panic!`, `unreachable!`, `todo!` ni `Span::dummy()` en production
dans le périmètre. Le seul `.expect()` (loop_unroll/mod.rs:110) est conforme CONV-022
(le message EST l'invariant, gardé par un `const assert` dans `axle_common::limits`).

---

## Findings

### [S2-001] `ffi_string_ownership.rs` — disqualification d'échappement value-flow-incomplète (escalade S1 potentielle)

**Fichier:** `crates/axle_sema/src/hir_analyses/ffi_string_ownership.rs:283-393`
(`disqualified_locals` / `Disqualifier`).

Le `Disqualifier` ne reconnaît un candidat « qui s'échappe » que dans des formes **nues**:

- `return <bare Local>` — `visit_stmt`, ligne 311-318 (teste `e.kind == Local`).
- tail de bloc `{ … ; <bare Local> }` — `visit_block`, ligne 301-307 (teste `tail.kind == Local`).
- écriture lvalue (`as_local`) — ligne 323-326.
- argument **direct** `Local` passé à un paramètre `own` / callee non résolu — ligne 346-356.
- valeur d'un store-lvalue échappant + champs d'agrégat (`StructInit`/`ArrayInit`/`ArrayRepeat`/`EnumCtor`) — ligne 357-380.

**Trou.** Toute autre forme où la **valeur** du candidat quitte le scope sans être
un `Local` nu n'est pas captée, car `visit_expr` n'a pas d'arm pour ces variantes et
un read `Local` nu ne fait rien :

- `return cond ? s : t;` (`HirExprKind::Ternary`) — non capté.
- `return s ?? other;` (`HirExprKind::NullCoalesce`) — non capté.
- `return match … { … => s, … }` (`HirExprKind::Match` / `MatchType`) — non capté.
- tail de bloc qui est lui-même un ternaire/null-coalesce renvoyant `s` — non capté
  (`visit_block` ne teste que le `Local` nu).
- rebind local-à-local : `let s = native(); let o = s; return o;` — `o` n'est pas un
  candidat (son init `Local(s)` échoue à `produces_owned_string`, ligne 252-262), et la
  lecture de `s` dans `let o = s` n'est pas un échappement reconnu → `s` reste flaggé.

Conséquence : `owns_ffi_string` reste `true`, codegen émet `axle_string_free(s)` au
scope-exit, **et** le buffer est aussi transféré au caller (qui le libérera) → **double
-free** (si sémantique de move) ou **use-after-free** (si aliasing par copie de pointeur).
La direction « conservatrice = drop le flag = leak » revendiquée par le module (lignes
9-36, 117-122) est ici **inversée** : on garde le flag là où il faudrait le lâcher.

**Pourquoi ce n'est pas un faux positif.** Les passes de move/escape plus larges
(`hir_passes::escape`, `drop_insertion`) peuvent neutraliser certains cas, mais CETTE
passe stampe `owns_ffi_string=true` de façon indépendante et codegen agit dessus. Le
trou est dans la complétude de cette passe.

**Sévérité.** S2, **escalade S1** si l'un des shapes ci-dessus est atteignable de
bout en bout (à confirmer : (a) un retour indirect d'un local FFI flaggé typecheck-t-il,
(b) une autre passe annule-t-elle le free ?).

**FIX proposé.** Généraliser la détection de retour/tail : au lieu de tester `Local`
nu, appliquer `collect_candidate_reads(value, …)` sur la valeur de tout `Return(Some(v))`
et de tout tail de bloc (comme déjà fait pour les agrégats). Idem pour les inits de
`VariableDecl` liant un autre local (un rebind doit propager le candidat ou disqualifier
la source). Ajouter un sample compile-and-run : `let s = native(); return cond ? s : t;`.

---

### [S2-002] `ffi_string_ownership.rs` — dépendance d'ordre non gardée sur `returns_owned_string` + ownership des params

**Fichier:** `ffi_string_ownership.rs:142-174` (`compute`) ; ordonnancement
`hir_analyses/mod.rs:97-99` (commentaire : la passe tourne dans `orchestrate`, AVANT
le lowering async, hors de `run_all`).

`compute` lit deux faits stampés par d'autres passes :

- `f.returns_owned_string` → `owned_returning_fns` (ligne 158-161),
- `p.ownership` des callees → `OwnershipTables::build` (ligne 61-79).

Ces faits doivent être posés **avant** que `ffi_string_ownership` tourne. Or la passe
est déplacée hors de `run_all` (dans `orchestrate::run_ffi_string_ownership`), tandis que
`returns_owned_string` est déclaré dans `mod.rs` (ligne 41) **mais jamais appelé dans
`run_all`** — il doit aussi vivre dans `orchestrate`. L'ordre relatif des deux dans
`orchestrate` n'est **pas visible ici** et n'est gardé par aucun `assert_analyses_ran`
spécifique à cette dépendance.

**Conséquence si l'ordre est violé.** `owned_returning_fns` est vide → les `let s =
user_fn_owned()` ne sont jamais flaggés → **leak** (sûr mémoire, mais l'intégration
`returns_owned_string` est silencieusement morte). La direction est sûre (leak), donc
S2 et non S1, mais c'est un bug de complétude latent et invisible.

**FIX proposé.** Confirmer dans `orchestrate.rs` que `returns_owned_string` (et la passe
qui stampe `ownership` des params) précèdent `ffi_string_ownership` ; documenter la
dépendance dans le `//!` du module (comme `zero_init`→`ctor_init`, `tail_expr`→
`main_signature` le font) et idéalement la verrouiller par un bit `analyses_run`.
*(à confirmer — `orchestrate.rs` hors périmètre lu.)*

---

### [S2-003] `may_throw.rs` — `HirCallTarget::Import` traité comme non-throwing (sous-taint)

**Fichier:** `may_throw.rs:301-311` (arm `Builtin | VectorBuiltin | Lambda | Import => {}`).

Un appel `Import(_)` (fonction d'un autre module) est classé **ne throw jamais** : pas
d'arête de call, pas de taint. Le commentaire (ligne 304-311) justifie « go through paths
that aren't polling-instrumented ». Mais une fonction importée peut tout à fait throw.
Si le caller est marqué `!may_throw` et qu'un `Import` throwant propage, le caller a
**sauté son poll post-call** → exception avalée / cleanup (drops, refcount, arena reset)
non exécuté. C'est la direction **dangereuse** du sous-taint (contrairement à l'over-taint
qui ne coûte qu'un poll mort).

**À confirmer.** `axle_project` fusionne tous les fichiers en une unité avant sema
(import graph → merged unit), donc les appels cross-fichier deviennent probablement
`Function(fid)` et `Import` ne subsisterait que pour des symboles vraiment externes /
non résolus. Si c'est le cas, le risque est faible — mais alors un `Import` *non résolu*
devrait être traité comme **conservateur (taint)**, pas comme non-throwing, par symétrie
avec `TraitMethod`/`unresolvable` (ligne 294-300).

**FIX proposé.** Si un `Import` peut survivre à la fusion : le traiter comme
`unresolvable = true` (taint conservateur) plutôt que silencieux. Documenter l'invariant
« tout `Import` est résolu en `Function` post-merge » s'il tient, et ajouter une assertion.

---

### [S2-004] `may_throw.rs` — `HirCallTarget::Lambda` traité comme non-throwing (sous-taint)

**Fichier:** `may_throw.rs:301-311` (même arm).

Un corps de lambda peut throw. Le marquer non-throwing repose entièrement sur
l'hypothèse « les appels de lambda ne sont pas polling-instrumentés en codegen »
(commentaire ligne 307-311). Si codegen poll **toujours** après un call de lambda, OK ;
sinon, sous-taint → exception avalée. Le `//!` du module (ligne 30-33) range Lambda/Import
dans « conservative members (always added) » — mais le **code** les met dans l'arm
no-op, sans taint. Il y a donc une **incohérence doc ↔ code** (CONV-035) : la doc dit
« always added » (taint), le code ne taint pas.

**FIX proposé.** Aligner code et doc. Soit lambda est réellement toujours pollé en
codegen (alors corriger le `//!` ligne 30-33 pour dire « non-throwing, codegen poll
inconditionnel »), soit tainter (`unresolvable = true`). Ajouter un test
compile-and-run d'une lambda throwante appelée depuis une fn par ailleurs pure.

---

### [S2-005] `loop_unroll/random_access.rs` — `written_locals` est un calcul mort

**Fichier:** `loop_unroll/random_access.rs:24-29` + tout le threading de `written` à
travers `collect_block` / `collect_stmt` / `collect_lvalue_write` / `collect_expr`.

`has_non_affine_indexed_read` construit **deux** ensembles (`indexed_locals`,
`written_locals`), les remplit tous deux le long du walk (ligne 113-126 insère dans
`written`), puis ne consulte **que** `indexed_locals` dans le prédicat final :
`indexed_locals.iter().any(|id| *id != induction.0)` (ligne 28). `written_locals`
n'est **jamais lu**.

C'est du calcul mort (alloc + inserts inutiles à chaque store), et surtout le signe d'un
**raffinement manquant** : l'intention probable était d'exclure du boost les locaux
d'index qui sont aussi écrits dans la boucle (un index muté n'est pas un accès aléatoire
au sens visé), ou inversement. En l'état le détecteur boost dès qu'un index ≠ induction
existe, même si cet index est en réalité une variable affine mutée dans le corps.

**Sévérité.** S2 (dette logique + perf-only : le directive est un hint sans portée
correctness, documenté ligne 9-16). FIX : soit supprimer `written_locals` et tout son
threading (simplification), soit l'utiliser pour le filtrage initialement prévu. Trancher
nécessite l'intention d'origine (à confirmer).

---

### [S3-001] Triplication de la construction des tables de lookup (méthode/ctor → FunctionId)

**Fichiers:**
- `may_throw.rs:67-107` (`fn_by_name`, `ctor_lookup`, `method_lookup`),
- `ffi_string_ownership.rs:55-114` (`OwnershipTables` : `callee_ownership`, `method_fids`),
- (référencé par les docstrings) `hir_passes::escape::build_lookup_tables`,
- (référencé) codegen `resolve_method_with_id`.

Trois passes (au moins) reconstruisent indépendamment la même cartographie « (class,
method) → FunctionId » et la résolution ctor. Les docstrings l'admettent explicitement
(« mirroring codegen's resolve_method_with_id », ffi:48-54 ; « mirroring
hir_passes::escape::build_lookup_tables »). C'est exactement le canal de drift que
CONV-001/SSOT cherchent à fermer : si l'indexation `MethodId → methods[i]` change, N sites
doivent être corrigés en lock-step, sans garde mécanique.

**FIX proposé.** Extraire un helper partagé (p.ex. `axle_hir` ou un module sema commun)
`MethodResolution { method_fids: Vec<Vec<FunctionId>>, ctor_by_type: HashMap<TypeId,
FunctionId> }` construit une fois, consommé par `may_throw`, `ffi_string_ownership`,
`escape`. Une seule définition de l'invariant d'indexation. S3 (dette/duplication).

---

### [S3-002] `index_signedness/stamp.rs` — le stamp `RangeBinary` ignore l'ensemble nonneg

**Fichier:** `index_signedness/stamp.rs:31-37` + `mod.rs:32-37`.

`HirRangeBinary.signedness` est mis à `BothNonNeg` **uniquement** quand `lo` ET `hi` sont
des littéraux ≥ 0 (`literal_nonneg`). L'ensemble `nonneg` des locaux prouvés ≥ 0 est
pourtant disponible dans `IndexStamper` (ligne 21-23) mais n'est **pas** consulté pour
les bornes. Donc `for i of 0..n` avec `n` un local prouvé ≥ 0 → stampé `MixedSigned` →
codegen choisit `SLT` au lieu de `ULT`.

**Soundness : OK** (MixedSigned/SLT est toujours correct ; c'est seulement une
opportunité ratée). Pas un bug correctness — d'où S3 et non S2. FIX : réutiliser
`idx_is_nonneg(lo, nonneg) && idx_is_nonneg(hi, nonneg)` au lieu de `literal_nonneg`
seul, pour aligner la preuve range sur la preuve index.

---

### [S3-003] `loop_unroll/mod.rs` — les `for` C-style sautent strided + random_access

**Fichier:** `loop_unroll/mod.rs:47-54`.

`HirStmtKind::ForLoop` ne reçoit que `fl.vectorize_hint` ; ni `strided::is_strided_scatter`
ni `random_access` ne tournent (commentaire ligne 48-49). Un `for(i=0;i<n;i+=s)` à scatter
strié ne reçoit donc jamais `Scatter`. `while`/`do-while` passent par `decide_no_induction`
qui, lui, fait tourner strided (ligne 81-83). Asymétrie → perf-miss sur les boucles C-style.

**Soundness : OK** (hint perf). S3. FIX : router `ForLoop` aussi via `decide_no_induction`
(le strided-scatter ne dépend pas d'une induction), ou documenter pourquoi les `for`
C-style sont exclus.

---

### [S3-004] `ffi_string_ownership.rs` — candidat FFI dans un corps de boucle = leak par itération

**Fichier:** `ffi_string_ownership.rs:204-239` (`collect_candidates`) — le collector
flagge un `let s = native()` peu importe sa position (boucle incluse).

Si `let s = native()` est dans un corps de boucle exécuté N fois, chaque itération
malloc un buffer neuf dans le même slot `LocalId`, mais codegen n'émet qu'un seul
`axle_string_free` au scope-exit de fonction → **N-1 buffers fuités**. Direction sûre
(leak), mais c'est une fuite réelle non documentée comme telle dans le module.

**Sévérité.** S3 (leak borné, sûr mémoire). FIX : documenter la limite, ou (mieux)
faire émettre le free en fin de scope du bloc englobant plutôt qu'en fin de fonction —
mais cela relève de codegen, pas de cette passe. À mentionner dans le `//!`.

---

### [S4-001] Prémisse « fichiers trop longs » à corriger — aucune violation CONV-017

Voir section *Fichiers trop longs / découpage* ci-dessous. Les compteurs bruts
(757 / 528 / 467) incluent les modules `#[cfg(test)]`, que CONV-017 et
`check_file_lengths.sh` **excluent explicitement**. Les lignes de production sont toutes
< 450. Aucun découpage n'est requis ni justifié. S4 (clarification, pas un défaut).

### [S4-002] Incohérence de nommage `compute` vs `run` entre passes

**Fichiers:** `may_throw::compute`, `ffi_string_ownership::compute`,
`index_signedness::run`, `loop_unroll::run`. Le scheduler (`mod.rs:60-181`) appelle
tantôt `::compute(program)` tantôt `::run(program)` sans règle. Cosmétique, mais une
convention unique (p.ex. `run` partout pour les passes stampantes) faciliterait la
lecture du scheduler. S4.

---

## Doublons

1. **Lookup (class,method)→FunctionId + ctor→FunctionId** — triplé entre `may_throw`
   (`may_throw.rs:67-107`), `ffi_string_ownership` (`OwnershipTables`, ffi:55-114) et
   `hir_passes::escape::build_lookup_tables` (référencé). → **[S3-001]**, extraire un
   helper partagé.

2. **`literal_nonneg` / `idx_is_nonneg` / `is_const_literal`** — trois prédicats
   « littéral ≥ 0 / littéral constant » proches :
   - `index_signedness/mod.rs:47-49` `literal_nonneg` (int ≥ 0),
   - `index_signedness/stamp.rs:66-72` `idx_is_nonneg` (int ≥ 0 OU local nonneg),
   - `loop_unroll/strided.rs:139-148` `is_const_literal` (tout littéral).
   Sémantiques distinctes → **pas** à fusionner aveuglément, mais `literal_nonneg` et la
   branche `IntLiteral(n) => n >= 0` de `idx_is_nonneg` sont identiques ; `idx_is_nonneg`
   pourrait appeler `literal_nonneg`. Mineur (S4-tier), à signaler sans urgence.

3. **Walk manuel de descente d'expression** — `index_signedness/nonneg.rs:152-314`
   (`collect_expr`) et `loop_unroll/random_access.rs:128-225` (`collect_expr` +
   `walk_expr_children`) ré-implémentent chacun une descente quasi exhaustive de
   `HirExprKind`. Tous deux corrects et exhaustifs (pas de wildcard prématuré côté
   nonneg ; `random_access` documente son `_ => {}` sous-détecteur). Ce sont des walks
   « collecteurs » qui ne peuvent pas trivialement rider `HirVisit` (ils portent un état
   typé spécifique), donc la duplication est partiellement justifiée. À surveiller :
   chaque nouvel `HirExprKind` doit être ajouté aux deux. `nonneg.rs` est protégé par
   l'exhaustivité (pas de `_`) ; `random_access.rs` ne l'est PAS (`_ => walk_expr_children`
   puis `_ => {}`), donc un nouveau variant porteur d'index échapperait silencieusement —
   acceptable car perf-only, mais à noter.

---

## Fichiers trop longs / découpage

**Aucune violation CONV-017.** CONV-017 plafonne les lignes de **production**
(modules `#[cfg(test)]` exclus, cf. `tools/lib/test_boundary.sh`). Décompte réel :

| Fichier | Lignes totales | Frontière test | Lignes production | Verdict |
|---|---|---|---|---|
| `ffi_string_ownership.rs` | 757 | `#[cfg(test)]` @395 | ~393 | ✅ < 450 |
| `may_throw.rs` | 528 | @318 | ~316 | ✅ < 450 |
| `index_signedness/nonneg.rs` | 467 | @317 | ~315 | ✅ < 450 |
| `index_signedness/stamp.rs` | 169 | @74 | ~73 | ✅ |
| `index_signedness/mod.rs` | 50 | — | 50 | ✅ |
| `loop_unroll/random_access.rs` | 278 | @227 | ~225 | ✅ < 450 |
| `loop_unroll/strided.rs` | 229 | @150 | ~149 | ✅ |
| `loop_unroll/mod.rs` | 208 | @117 | ~116 | ✅ |
| `loop_unroll/nested.rs` | 159 | @57 | ~56 | ✅ |
| `loop_unroll/small_unroll.rs` | 86 | @25 | ~24 | ✅ |

La suggestion de découpage de l'énoncé (basée sur les compteurs bruts) est donc
**sans objet** — découper ces fichiers fragmenterait artificiellement des passes
cohésives à un seul rôle (CONV-018/019) et ne ferait que déplacer des modules de test.
**Recommandation : ne rien découper.** La seule action « taille » utile serait, si un
jour les blocs `#[cfg(test)]` gonflaient au-delà du raisonnable, de les sortir en
`tests/` d'intégration — mais ce n'est pas requis aujourd'hui.

---

## Centralisation / SSOT

**Conforme dans l'ensemble.** Points vérifiés :

- **Seuils numériques** → `axle_common::limits`. `SMALL_TRIP_MAX`
  (`loop_unroll/small_unroll.rs:4`) et `RANDOM_ACCESS_UNROLL_FACTOR`
  (`loop_unroll/mod.rs:21`) sont importés, jamais redéfinis localement (CONV-007 ✅).
  Le `const assert` non-zéro sur `RANDOM_ACCESS_UNROLL_FACTOR` vit dans `limits` et
  garantit le `NonZeroU32::new(...).expect(...)` (mod.rs:108-111) — `.expect` conforme
  CONV-022 (message = invariant).
- **Résolution ctor** → `axle_hir::naming::ctor_of` (`may_throw.rs:47,77`) — pas de
  mangling ré-écrit à la main (✅).
- **IDs** → newtypes partout (`FunctionId`, `TypeId`, `MethodId`, `LocalId`) ; les `.0`
  ne sont déballés qu'au dernier moment pour indexer des `Vec`/`HashSet<u32>`
  (CONV-016 ✅). Note mineure : `OwnershipTables` et `random_access` indexent sur
  `u32` brut en interne (`HashSet<u32>`) — acceptable (état privé local), mais un
  `HashSet<LocalId>` serait plus typé (cf. `index_signedness/nonneg.rs` qui, lui,
  utilise `HashSet<LocalId>`). Incohérence de style mineure, S4-tier.

**Le seul vrai trou SSOT** est la triplication des tables de lookup — **[S3-001]** /
Doublon #1. Ce n'est pas un seuil ni un symbole ABI, mais c'est le même genre de
canal de drift : l'invariant « `MethodId.0` = index dans `methods` » est ré-encodé dans
3 passes sans source unique.

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Résumé | Action |
|---|---|---|---|---|
| S2-001 | **S2→S1?** | `ffi_string_ownership.rs:283-393` | Échappement non-`Local`-nu (ternaire/null-coalesce/match/rebind) non disqualifié → double-free/UAF | Généraliser `collect_candidate_reads` aux valeurs de `Return`/tail/rebind ; sample compile-and-run |
| S2-002 | S2 | `ffi_string_ownership.rs:142-174` | Dépend de `returns_owned_string` + ownership params ; ordre non gardé (orchestrate) | Confirmer/documenter l'ordre dans `orchestrate.rs`, verrouiller par `analyses_run` |
| S2-003 | S2 | `may_throw.rs:301-311` | `Import` = non-throwing → sous-taint → exception avalée | Tainter `Import` non résolu (comme `unresolvable`) ou prouver qu'il disparaît au merge |
| S2-004 | S2 | `may_throw.rs:301-311` + `//!`:30-33 | `Lambda` = non-throwing ; incohérence doc(« always added »)↔code | Aligner code/doc (CONV-035) ; test lambda throwante |
| S2-005 | S2 | `loop_unroll/random_access.rs:24-126` | `written_locals` calculé mais jamais lu (code mort / raffinement manquant) | Supprimer ou utiliser pour le filtrage prévu |
| S3-001 | S3 | `may_throw.rs:67-107` / `ffi:55-114` | Triplication lookup (class,method)→fid + ctor | Extraire un helper partagé (anti-drift) |
| S3-002 | S3 | `index_signedness/stamp.rs:31-37` | Stamp range ignore le set nonneg (perf, sound) | Utiliser `idx_is_nonneg` sur lo/hi |
| S3-003 | S3 | `loop_unroll/mod.rs:47-54` | `for` C-style sautent strided/random_access (perf) | Router via `decide_no_induction` |
| S3-004 | S3 | `ffi_string_ownership.rs:204-239` | Candidat FFI en boucle = leak/itération (sûr) | Documenter la limite dans `//!` |
| S4-001 | S4 | (tous) | Prémisse « fichiers trop longs » fausse — 0 violation CONV-017 | Ne rien découper |
| S4-002 | S4 | `hir_analyses/mod.rs` | `compute` vs `run` incohérent | Convention unique |

**Ce qui est sain et confirmé** (pour calibrer) :

- `index_signedness` est **sound** : seul `KnownNonNeg` autorise `zext` ; toute écriture
  (`Assign`/`Compound`/`IncDec`, y compris imbriquée dans un lvalue index `arr[i=-1]`,
  et `AddrOf`) démote ; défaut `Signed`/`sext` toujours correct. Les tests
  `test_compute_nonneg_assign_in_lvalue_index_demotes` / `_incdec_` verrouillent le fix
  de descente lvalue. La descente ride `HirVisitMut` (exhaustive) côté stamp, et
  `nonneg.rs` enumère tous les `HirStmtKind`/`HirExprKind` **sans wildcard prématuré**
  (CONV-003/028 respecté — un nouveau variant casse le build).
- `may_throw` est correct dans sa **direction conservatrice** (over-taint = poll mort,
  sûr) pour `TraitMethod`/méthode non résolue/ctor non résolu (tous → `unresolvable`),
  et l'arête `new Foo()` → ctor (`record_ctor_edge`) ferme bien le trou des exceptions
  de constructeur avalées (tests `function_allocating_throwing_ctor_is_in_set` /
  `_nonthrowing_`). Le fixpoint worklist sur graphe inverse est O(N+E), conforme au
  docstring. Les deux seuls maillons douteux sont `Import`/`Lambda` (S2-003/004).
- `loop_unroll` : purement perf (aucune portée correctness, documenté), donc tous ses
  trous sont S3/S4 ; les détecteurs `nested`/`random_access` enumèrent les `HirStmtKind`
  sans wildcard (un nouveau variant force une décision).
