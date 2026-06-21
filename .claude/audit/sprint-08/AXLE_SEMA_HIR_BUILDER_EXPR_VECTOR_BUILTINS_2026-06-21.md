# Audit — `axle_sema::hir_builder::expr::dispatch::calls::vector_builtins`

**Thématique** : lowering des builtins SIMD (splat / fma / sum / max / min /
select / shuffle / eq / movemask / load / store / lane / withLane /
literal-construct), validation lanes/élément, mapping vers
`HirCallTarget::VectorBuiltin { shape, op }`.

**Périmètre lu intégralement** :
`vector_builtins/{mod.rs, splat.rs, shape.rs, lane.rs, mask.rs, memory.rs,
blend.rs}` + dépendances croisées lues pour contexte :
`return_ty.rs`, `axle_hir/src/expr/vector_op.rs`,
`error/msg/simd.rs`, `tests/core/simd.rs`,
`int_eval/mod.rs` (signature `try_eval`),
`axle_codegen/.../vector_builtins/reduce.rs` (pour vérifier qu'aucun trou
sema ne devient un miscompile codegen).

**Sévérité dominante** : S3 (dette/convention/diagnostic). Aucun S1.
**Risque de régression des corrections proposées** : faible — toutes
iso-sémantiques (renommage d'argument de diagnostic, factorisation, doc,
tests additionnels). Les seules qui touchent un message visible (F-2)
n'altèrent pas le code d'erreur ni l'acceptation/rejet d'un programme.

---

## Verdict de sûreté mémoire

Le périmètre est **entièrement L2 / sema** : aucun `unsafe`, aucun
deref, aucun cast de pointeur, aucun GEP, aucune alloc/free, aucun
refcount. La seule production est un nœud `HirExpr::Call(VectorBuiltin)`
typé. **Aucune faille de sûreté mémoire possible dans ce périmètre.**
Les invariants de bas niveau (largeur d'intrinsic, `zext` du movemask,
alloca de spill) vivent côté codegen et sont, eux, correctement
gardés en amont par ce module (voir « Ce qui est sain », point 4).

---

## Findings

### F-1 — `Sum` / `Max` / `Min` / `Eq` ne stampent pas leur résultat *exact* mais le contrat est tenu : RAS — calibration

**Le fait.** `vector_builtin_return_type` (`return_ty.rs:73-89`) est
l'unique source du type de retour, consommée à la fois par
`make_vec_call` (stamp du nœud, `mod.rs:191`) et par
`resolve_return_type` (`return_ty.rs:50`). Les recovery-nodes d'erreur
(`rec_err`, `mod.rs:404-409`) passent par la même fonction. Codegen lit
ce même `op`/`shape` (cf. `vector_op.rs` partagé L1).

**Pourquoi ce n'est PAS un risque.** C'est exactement le contrat
CONV-001 : sema décide la forme (via `vector_builtin_return_type`),
codegen transcrit. Pas de re-dérivation côté codegen. Je le note pour
éviter une « correction » destructrice qui dupliquerait ce mapping.

**Sévérité** : S4 (info — sain).

---

### F-2 — `validate_lane_index` rapporte toujours la méthode `"lane"` même pour `withLane`

**Le fait.** `lane.rs:22-48` :

```rust
fn validate_lane_index(ctx: &mut LowerCtx, shape: VectorShape, idx: &HirExpr, span: Span) {
    if !idx.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            VectorOp::Extract.method_name(),   // <-- toujours "lane"
            "i32",
            &ctx.pretty_type(&idx.ty),
            span,
        ));
        return;
    }
    ...
}
```

`validate_lane_index` est appelé par **deux** producteurs :
`build_lane_extract` (op `Extract`, méthode `"lane"`) ET
`build_lane_insert` (op `Insert`, méthode `"withLane"`,
`lane.rs:74`). Sur un index non-entier passé à `v.withLane(idx, x)`,
le diagnostic E0716 affichera `` `f32x8.lane` expects i32, got … ``
alors que l'utilisateur a écrit `withLane`. Idem pour les diagnostics
`vector_lane_index_not_const` / `vector_lane_index_out_of_range` —
ceux-ci ne nomment pas la méthode (ils prennent `vec_type` seul), donc
seul le bras "not integer" est trompeur.

**Pourquoi c'est un risque.** Diagnostic incorrect : il pointe vers une
méthode que l'utilisateur n'a pas appelée, ce qui nuit à la qualité du
message (CONV-008 / esprit @diagnostics). Pas de bug de compilation, le
programme est rejeté correctement, seul le texte ment.

**Correction proposée (iso-sémantique).** Passer l'`op` réel en
paramètre :

```rust
fn validate_lane_index(
    ctx: &mut LowerCtx, shape: VectorShape, op: VectorOp, idx: &HirExpr, span: Span,
) {
    if !idx.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(), op.method_name(), "i32",
            &ctx.pretty_type(&idx.ty), span,
        ));
        return;
    }
    ...
}
```

et appeler `validate_lane_index(ctx, shape, VectorOp::Extract, &idx, span)`
depuis `build_lane_extract`, `VectorOp::Insert` depuis
`build_lane_insert`. Le code d'erreur (E0716) et la décision
d'acceptation/rejet ne changent pas.

**Sévérité** : S3 (diagnostic imprécis).

---

### F-3 — Index de lane hardcodé `"i32"` dans le message, alors que tout entier est accepté

**Le fait.** `lane.rs:27` passe le littéral `"i32"` comme type attendu
de l'index, et `validate_lane_index` accepte ensuite **n'importe quel
entier** (`idx.ty.is_integer()`, `lane.rs:23`). Le message dit donc
« expects i32 » mais un `i64` aurait été accepté. C'est exactement la
situation que `shape.rs:55` a déjà traitée proprement pour l'index
load/store via une constante nommée :

```rust
// shape.rs
const INDEX_ARG_EXPECTED_TY: &str = "i64"; // « Any integer width is accepted at sema »
```

**Pourquoi c'est un risque.** Incohérence de surface : load/store
annoncent `i64`, lane/withLane annoncent `i32`, alors que les deux
acceptent tout entier. Un littéral de message dispersé (CONV-008 esprit
SSOT) qui peut diverger. Mineur — aucun impact sur l'acceptation.

**Correction proposée (iso-sémantique).** Réutiliser une constante
nommée partagée (p.ex. exposer `INDEX_ARG_EXPECTED_TY` depuis `shape.rs`
ou créer `LANE_INDEX_EXPECTED_TY` dans `lane.rs`) plutôt que le littéral
`"i32"`, et aligner le texte sur la réalité (« integer »). Conserver le
code E0716 et le comportement d'acceptation.

**Sévérité** : S3 (constante dispersée / message légèrement faux).

---

### F-4 — Le bras `match op { … }` final de `dispatch_vec_instance` est mort mais coûte un `unreachable_internal` mal nommé

**Le fait.** `mod.rs:343-354` :

```rust
VectorOp::Extract
| VectorOp::Insert
| VectorOp::Select
| VectorOp::Splat
| VectorOp::Load
| VectorOp::LiteralConstruct => {
    unreachable_internal(ctx, span);
    return ctx.make_error(span, HirType::Unit);
}
```

Ces six variantes sont déjà toutes traitées avant d'atteindre ce bras :
`Splat | Load | LiteralConstruct | Select` sont rejetés par le
`matches!` de garde (`mod.rs:242-253`, `return` early), et
`Extract | Insert` reviennent tôt (`mod.rs:256-271`, `return`). Le bras
est donc **structurellement inatteignable**. `unreachable_internal`
(`mod.rs:423-429`) émet un `vector_method_unknown("vector", "<internal>")`
— un faux diagnostic « method unknown » pour ce qui serait en réalité un
bug interne de routage.

**Pourquoi c'est un risque (faible).** (a) Le bras existe par
exhaustivité CONV-003 (légitime : ajouter une variante `VectorOp`
cassera la compilation ici, c'est voulu). (b) Mais le diagnostic émis
(`vector_method_unknown` avec un faux nom de type `"vector"` et
`"<internal>"`) est trompeur si jamais il était atteint : il fait passer
un bug de compilateur pour une erreur utilisateur, ce qui complique le
triage. Conforme CONV-023 (pas de panic), mais le message n'est pas un
*internal error* clair.

**Correction proposée (iso-sémantique).** Garder l'exhaustivité, mais
faire émettre à ce bras un vrai diagnostic interne (catégorie « internal
/ ICE » du module sema) plutôt que `vector_method_unknown`. Si aucun
factory `SemanticError::internal_*` n'existe côté sema, au minimum
renommer le helper et son message pour qu'il soit explicitement
« internal dispatch invariant », et documenter dans le `//!` que ce bras
est l'ancre d'exhaustivité. Aucun changement de comportement observable
(le bras n'est jamais pris sur l'ensemble des entrées actuelles).

**Sévérité** : S3 (lisibilité / qualité du diagnostic interne).

---

### F-5 — `unreachable_internal` viole l'esprit de CONV-024 (span correct mais identifiants factices) + commentaire à durcir

**Le fait.** `mod.rs:423-429` construit le diagnostic avec les chaînes
`"vector"` et `"<internal>"`. Le `span` est réel (bon, CONV-024
respecté), mais les deux premiers arguments sont des placeholders qui
n'ont aucun sens utilisateur. Couplé à F-4, c'est le seul endroit du
module où l'on fabrique des identifiants factices.

**Pourquoi c'est un risque.** Si ce chemin devenait un jour atteignable
(régression de routage), l'utilisateur verrait
`` Vector type `vector` has no method `<internal>` `` — un message
inexploitable, et le développeur n'aurait aucune trace de l'invariant
brisé. Dette défensive.

**Correction proposée (iso-sémantique).** Fusionner avec F-4 : un seul
diagnostic interne nommé. Sinon, conserver, mais le contenu doit
identifier l'op réellement reçu (`op.method_name()` est disponible et
non factice) plutôt que `"<internal>"`.

**Sévérité** : S3 (dette défensive).

---

### F-6 — `check_array_buf_arg` et `check_shuffle_indices_arg` : `format!` inline dans une chaîne de diagnostic

**Le fait.** `shape.rs:40` :

```rust
let expected = format!("{}[]", shape.elem.name());
```

et `shape.rs:96` :

```rust
let expected = format!("i32[{}]", shape.lanes);
```

Ces `format!` composent le *type attendu* affiché, qui est ensuite passé
à `vector_method_arg_type`. Ce ne sont pas des `format!` multi-lignes au
site du diagnostic (donc `check_no_format_in_diag.sh` ne les attrape
pas, et CONV-008 vise littéralement le multi-ligne), mais ils
construisent une **portion de message** hors du factory `error::msg`.

**Pourquoi c'est un risque (mineur / limite).** L'esprit SSOT de
CONV-008 veut que la composition du message vive dans le factory. Ici la
forme « type attendu » (`elem[]`, `i32[lanes]`) est calculée au site
d'appel. C'est aujourd'hui anodin (un seul site chacun), mais si la
représentation source d'un type tableau changeait (`elem[]` → `[elem]`),
il faudrait chasser ces deux `format!` en plus du factory. À pondérer :
ces helpers SONT déjà la couche de validation centralisée du module
(c'est leur rôle), donc le `format!` y est tolérable.

**Correction proposée (iso-sémantique).** Option basse (recommandée) :
laisser tel quel — c'est dans `shape.rs`, la couche dédiée, et le coût
de centralisation dépasse le bénéfice. Option haute : exposer
`HirType::array_display(elem, size)` (ou un helper `pretty`) pour que la
forme `elem[N]` ait une seule source. Ne rien faire est défendable ;
documenter le choix.

**Sévérité** : S4 (info — limite de convention, défendable).

---

### F-7 — `check_shuffle_indices_arg` : la validation de plage des indices est différée, sans garde de repli au-delà du type

**Le fait.** `shape.rs:82-105` ne vérifie QUE la forme statique
`i32[lanes]`. Le doc-comment (`shape.rs:78-81`) reconnaît honnêtement
que la borne `chaque entrée ∈ [0, 2*lanes)` est différée (« gated on
int-eval being extended to array literals »). Côté codegen, `shuffle`
construit un masque LLVM `shufflevector` ; un indice hors borne dans le
masque produirait un comportement indéfini au niveau IR (poison /
résultat indéfini) — **mais** ce n'est pas dans ce périmètre, et l'IR
`shufflevector` avec masque constant out-of-range est rejeté/poison par
LLVM, pas un crash mémoire à l'exécution du compilateur.

**Pourquoi c'est un risque (latent).** Un programme avec
`v.shuffle([0, 99, 0, 0])` (i32[4], type correct, valeur hors borne) est
**accepté par sema** aujourd'hui. La sémantique du binaire dépend alors
de la legalisation LLVM du masque constant. Ce n'est pas une faille
mémoire du compilateur, mais un fait que sema *devrait* stamper/rejeter
et ne le fait pas encore. C'est un trou de validation connu et documenté,
pas une régression.

**Correction proposée (iso-sémantique vis-à-vis de l'existant —
attention : durcir = changer le comportement).** NE PAS durcir dans une
passe de consolidation : ajouter le rejet des indices hors borne
*changerait* l'ensemble des programmes acceptés (un `compile_pass`
hypothétique deviendrait `compile_fail`). C'est une **feature**
(extension d'`int_eval` aux littéraux tableau), hors mandat. Action
recommandée : tracer le trou dans `.claude/roadmap/remaining.md` (s'il
n'y est pas), et conserver le doc-comment qui l'explicite. Je le signale
pour visibilité, pas pour correction immédiate.

**Sévérité** : S2 (trou de validation pouvant mener à une sémantique IR
indéfinie en aval) — mais **hors mandat de consolidation** (le corriger
serait une feature).

---

### F-8 — Lacunes de couverture de tests unitaires (CONV-032/033)

**Le fait.** `tests/core/simd.rs` couvre bien splat/fma/sum/load/store/
max/min/select/shuffle/movemask + plusieurs cas d'erreur. **Manquent**,
pour des chemins réellement présents dans le code :

1. `Eq` (`a.eq(b)`) : **aucun** test (ni happy ni erreur). C'est
   pourtant un op câblé bout en bout (`mod.rs:295-303`, return_ty
   `integer_mask`, codegen `cmp.rs`). Manque : `a.eq(b)` typé `i32x4`
   (résultat masque entier) + `a.eq(b)` avec opérande de mauvais shape
   (E0716).
2. `Extract` / `lane` (`v.lane(k)` et `v[k]`) : pas de test du chemin
   sema. Manquent : `v.lane(2)` OK ; `v.lane(99)` →
   `vector_lane_index_out_of_range` (E0716) ; `v.lane(i)` non-const →
   `vector_lane_index_not_const` (E0716) ; index non-entier (E0716).
3. `Insert` / `withLane` (`v.withLane(k, x)`) : aucun test. Manquent :
   happy path ; index hors borne ; `x` de mauvais scalaire (E0716) — ce
   dernier exercerait précisément le bug de message F-2.
4. `LiteralConstruct` mauvais scalaire : `f64x4(1, 2, 3, 4)` (entiers
   pour lanes flottantes) → E0716 (le test `simd_literal_lane_mismatch`
   ne couvre que l'arité, pas le type d'élément).
5. `movemask` arité non nulle : `v.movemask(x)` → E0715 (arité). Le code
   `expect_arity(…, 0, …)` (`mod.rs:286`) n'est testé sur aucun cas
   d'échec d'arité pour movemask.

**Pourquoi c'est un risque.** `Eq`, `Extract`, `Insert` sont des
branches non testées : une régression silencieuse (mauvais type stampé,
garde d'index supprimée, mauvais code d'erreur) passerait verte.
CONV-033 exige happy path + ≥1 cas d'erreur par unité.

**Correction proposée (iso-sémantique : ajout de tests seulement).**
Ajouter dans `tests/core/simd.rs` les cas ci-dessus, nommés
`test_<unit>_<scenario>_<expected>` (CONV-032), p.ex.
`simd_eq_returns_integer_mask`, `simd_lane_out_of_range_is_e0716`,
`simd_lane_not_const_is_e0716`, `simd_withlane_wrong_scalar_is_e0716`,
`simd_literal_wrong_elem_type_is_e0716`, `simd_movemask_arity_is_e0715`.
Aucun changement de code de production.

**Sévérité** : S3 (dette de test sur branches actives).

---

### F-9 — Doc `//!` du module `mod.rs` : `Eq` absent de l'inventaire « Layout »

**Le fait.** Le `//!` de `mod.rs:13-26` énumère les familles d'ops
(`splat`, `memory`, `blend`, `lane`, `mask`, `shape`) mais ne mentionne
nulle part `Eq` (`a.eq(b)`), pourtant routé dans `dispatch_vec_instance`
(`mod.rs:295`) et n'ayant pas de sous-module dédié (il est traité inline
via `check_vec_operands`). Le lecteur cherchant « où est lowering de eq »
ne trouve aucune entrée. Idem, `Movemask` est listé comme « receiver-
shape validator » (mask.rs) mais sa validation d'arité+shape est inline.

**Pourquoi c'est un risque.** CONV-030 / CONV-036 : le `//!` doit
permettre à un agent de retrouver la vérité. L'omission d'`Eq` envoie le
lecteur nulle part.

**Correction proposée (iso-sémantique).** Ajouter une ligne au `//!`
indiquant que `Eq` (et les reductions `Sum`/`Max`/`Min`) sont validés
inline dans `dispatch_vec_instance` via `check_vec_operands` /
`expect_arity`, sans sous-module dédié. Pure doc.

**Sévérité** : S4 (doc incomplète).

---

### F-10 — `extra_into_2` : ordre de `remove` correct mais fragile, à blinder par un test ou un commentaire d'invariant

**Le fait.** `mod.rs:415-419` :

```rust
fn extra_into_2(mut v: Vec<HirExpr>) -> (HirExpr, HirExpr) {
    let b = v.remove(1);   // retire l'index 1 d'abord
    let a = v.remove(0);   // puis l'index 0
    (a, b)
}
```

L'ordre `remove(1)` puis `remove(0)` est **correct** (retirer l'index 0
d'abord décalerait l'ancien index 1 vers 0). Mais l'appelant
(`mod.rs:264-268`, `Insert`) a déjà garanti `extra.len() == 2` via
`expect_arity(…, 2, …)`. Si jamais cette garde sautait, `remove(1)`
paniquerait (`index out of bounds`) — un panic non couvert par CONV-023
puisqu'implicite dans `Vec::remove`.

**Pourquoi c'est un risque (faible/latent).** Dépendance d'un invariant
d'arité posé 4 lignes plus haut, sans assertion locale ni
documentation. Un refactor qui réordonnerait les gardes
réintroduirait un panic d'index. `extra_into_1` (`mod.rs:411-413`)
partage le même profil (`remove(0)` après `expect_arity(…, 1, …)`).

**Correction proposée (iso-sémantique).** Soit documenter l'invariant
en doc-comment (`/// PRÉCONDITION: v.len() == 2, garanti par
expect_arity en amont`), soit — plus robuste et toujours iso-sémantique
— consommer via un pattern non-paniquant :

```rust
fn extra_into_2(v: Vec<HirExpr>) -> Option<(HirExpr, HirExpr)> {
    let [a, b] = <[HirExpr; 2]>::try_from(v).ok()?;
    Some((a, b))
}
```

et router le `None` vers un recovery-node (déjà le pattern du module). En
pratique le chemin paniquant est inatteignable aujourd'hui ; la
documentation d'invariant suffit pour une consolidation.

**Sévérité** : S3 (panic implicite latent derrière un invariant non
documenté).

---

### F-11 — `dispatch_method` (forme statique) : `LiteralConstruct` traité comme « invariant brisé » mais le chemin est réellement mort — bien géré

**Le fait.** `mod.rs:143-147` : si `method_to_op` retournait
`LiteralConstruct` (impossible, aucune chaîne ne mappe vers lui dans
`method_to_op`, `mod.rs:154-171`), le code émet
`vector_literal_construct_as_method` et recover. Le commentaire
(`mod.rs:138-142`) explique correctement pourquoi c'est défensif.

**Pourquoi ce n'est PAS un risque.** Conforme CONV-023 (pas de panic,
recovery node). Le commentaire explique l'intent (WHY), pas le WHAT.
Sain. Noté pour calibration / éviter une suppression hâtive de ce bras
défensif.

**Sévérité** : S4 (sain).

---

## Ce qui est SAIN (ne pas « corriger »)

1. **Contrat CONV-001/002 respecté.** Aucune re-dérivation de fait
   depuis le shape HIR côté codegen : `vector_builtin_return_type`
   (`return_ty.rs`) est l'unique source, lue par sema (stamp) et codegen.
   Les `match op` du module sont des *dispatchers/unpackers* légitimes,
   pas des décisions d'émission.
2. **Exhaustivité (CONV-003).** `method_to_op`, `dispatch_method`,
   `dispatch_vec_instance` et `vector_builtin_return_type` énumèrent
   toutes les variantes `VectorOp` sans `_` masquant. Ajouter une op
   cassera la compilation à ces points — exactement voulu.
3. **Pas de panic-family (CONV-021/023).** Tous les chemins d'erreur
   passent par `ctx.err(...)` + recovery-node typé. Les `expect` dans le
   périmètre sont uniquement dans les tests. Pas d'`unwrap` de
   production. (Réserve : les `Vec::remove` de F-10, panic implicite
   latent mais inatteignable.)
4. **Gardes codegen posées en amont — pas de miscompile SIMD.** Le
   point critique vérifié : `movemask` sur lanes flottantes (E0718) et
   > 32 lanes (E0727) est rejeté en sema AVANT codegen (`mask.rs`),
   empêchant un `zext`/bitcast invalide ; `fma` sur lanes entières
   rejeté (E0718) ; `select` impose le shape de masque entier
   (`blend.rs`). Les reductions entières `Sum`/`Max`/`Min` ont bien un
   chemin codegen (`reduce.rs:62-77`, `122-144` : `iadd`/`smax`/`umax`),
   donc l'absence de garde `is_float` sur ces ops en sema n'est PAS un
   trou — c'est correct.
5. **SSOT du nom de méthode.** `method_to_op` (sema) et
   `VectorOp::method_name` (L1) sont les deux directions d'une seule
   table ; le doc le revendique et c'est tenu.
6. **`uses_simd` flippé une seule fois, au bon endroit.**
   `make_vec_call` (`mod.rs:190`) — point de passage unique de toute
   construction de `VectorBuiltin`, donc aucune branche ne peut oublier
   le flag. Testé (`uses_simd_flag_*`).
7. **Spans réels (CONV-024).** Tous les diagnostics propagent le `span`
   reçu. Aucun `Span::dummy()`.
8. **Tailles de fichiers.** Tous < 450 lignes (le plus gros, `mod.rs`,
   ~430). Découpage par taxonomie SIMD (splat/blend/lane/mask/memory/
   shape) conforme CONV-018.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action | Iso-sémantique |
|---|---------|---------------|----------|--------|----------------|
| F-7 | Indices de `shuffle` hors borne acceptés (sémantique IR indéfinie en aval) | shape.rs:82-105 | **S2** | Tracer dans roadmap — **NE PAS** durcir (= feature) | n/a (hors mandat) |
| F-2 | `validate_lane_index` rapporte `"lane"` même pour `withLane` | lane.rs:25 | S3 | Passer l'`op` en paramètre | Oui |
| F-8 | Tests manquants : `Eq`, `lane`, `withLane`, literal-elem, movemask-arity | tests/core/simd.rs | S3 | Ajouter ~6 tests | Oui (tests seuls) |
| F-3 | Index lane : message `"i32"` alors que tout entier est accepté | lane.rs:27 | S3 | Constante nommée + texte « integer » | Oui |
| F-4 | Bras `match` mort → faux `vector_method_unknown` | mod.rs:343-354 / 423-429 | S3 | Diagnostic interne nommé, garder l'exhaustivité | Oui |
| F-5 | `unreachable_internal` : identifiants factices `"vector"/"<internal>"` | mod.rs:423-429 | S3 | Fusionner avec F-4 | Oui |
| F-10 | `extra_into_1/2` : panic implicite `Vec::remove` derrière invariant non documenté | mod.rs:411-419 | S3 | Doc d'invariant ou `try_from` → `Option` | Oui |
| F-9 | `//!` de `mod.rs` n'inventorie pas `Eq` / reductions inline | mod.rs:13-26 | S4 | Compléter la doc | Oui |
| F-6 | `format!("{}[]")` / `format!("i32[{}]")` hors factory | shape.rs:40, 96 | S4 | Défendable — laisser ou helper `pretty` | Oui |
| F-1 | Type de retour SIMD via source unique | return_ty.rs:73 | S4 | RAS — sain | — |
| F-11 | Bras défensif `LiteralConstruct` statique | mod.rs:143-147 | S4 | RAS — sain | — |

**Priorité de traitement recommandée pour une passe de consolidation
pure** : F-2, F-3, F-4+F-5 (fusion), F-9, F-10 (doc d'invariant), puis
F-8 (tests). F-7 est à **documenter, pas corriger** (le corriger change
l'ensemble des programmes acceptés = feature). F-1, F-6, F-11 : ne rien
faire.
