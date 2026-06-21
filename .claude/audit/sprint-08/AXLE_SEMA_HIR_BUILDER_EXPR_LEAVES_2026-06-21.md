# Audit sprint-08 — `axle_sema::hir_builder::expr::leaves`

**Périmètre.** `crates/axle_sema/src/hir_builder/expr/leaves/` :
`mod.rs`, `literals.rs`, `identifier.rs`, `scoped_path.rs`, `this_expr.rs`.
Feuilles d'expression : littéraux, identifiants, `this`/`self`, chemins
scopés (`Namespace::name`). Lecture intégrale des cinq fichiers + traçage
croisé des appelants (`expr/mod.rs`, `stmt/var_decl.rs`,
`expr/mem/collections.rs`), du modèle de types (`axle_hir::ty::classify`,
`ty::peel`), du parseur de littéraux (`axle_lexer::literals`), et des
helpers de contexte (`LowerCtx`, `TypeScope`, `int_eval::limits`).

**Thématique.** Littéral mal typé / overflow de littéral non gardé ;
sûreté des feuilles d'expression.
**Sévérité dominante.** S3 (dette/perf) — aucun défaut de sûreté mémoire
ni de miscompile trouvé dans ce périmètre.
**Risque de régression.** Très faible : les corrections proposées sont
iso-sémantiques (substitution d'un accès indexé borné à un balayage
linéaire, dé-duplication d'un scan, ajout de tests). Aucun changement de
comportement observable.

---

## Calibrage : ce qui est SAIN (à ne pas « corriger »)

Pour éviter toute correction destructrice, ces points ont été vérifiés et
sont corrects tels quels :

- **Overflow de littéral entier amont gardé.** Le lexer
  (`axle_lexer/src/literals.rs:15-43`) parse `dec`/`hex`/`bin`/`oct` via
  `parse::<i64>()` / `from_str_radix(..,N)` et renvoie `Err(())`
  (erreur de lex) sur dépassement, plutôt que de substituer `0`. La
  `value: i64` qui atteint `int_literal_with_target` est donc toujours un
  i64 valide. Pas de débordement silencieux à l'entrée des feuilles.
- **Pas de type entier non signé.** `HirType` n'a aucun variant
  `U8/U16/U32/U64` (vérifié dans `ty/classify.rs` et `ty/peel.rs`). Donc
  `HirType::is_integer()` (I8..I64) et `limits::signed_range_of`
  (I8..I64) couvrent exactement le même ensemble : quand
  `target.is_integer()` est vrai dans `int_literal_with_target`,
  `signed_range_of(&ty)` renvoie toujours `Some`, et la garde de plage
  s'applique. Aucun trou « unsigned non vérifié ».
- **Promotion I32→I64 sur littéral large.** La règle 2
  (`literals.rs:29`) évite le wrap silencieux d'un `600851475143` typé
  I32. Couverte par un test dédié.
- **Smart-cast de lecture (`narrowed_read_type`)** : le filtre
  `n != d && is_subclass_or_same(n, d)` (`identifier.rs:87`) ne narrowe
  que vers une **sous-classe stricte**, jamais vers une super-classe ni
  une classe non liée. Le wrapper d'ownership est préservé (cf.
  `type_propagate.rs::narrowed_type_keeps_the_declared_wrapper`). Sain.
- **Identifiants `__`-préfixés** gardés exactement une fois
  (`identifier.rs:29`), avec exception `is_stdlib_module`, testée des deux
  côtés.
- **`scoped_path`** : sur namespace non résolu, renvoie `HirExpr::Error`
  au lieu d'un sentinelle `TypeId(0)` (respecte CONV-025) ; variante
  d'enum inconnue → `unknown_enum_variant` + `Error`. Pas de HIR
  bien-typé-mais-faux qui filerait à codegen.
- **`make_error` / `make_expr`** n'ont pas de `unwrap`/`panic` ; aucun
  `.unwrap()` / `panic!` / `Span::dummy()` dans le périmètre.
- **Tests** : chaque fichier porte happy-path + au moins un cas d'erreur
  (CONV-032/033). Couverture honnête, à deux trous près (findings 4 et 5).

---

## Findings

### Finding 1 — Balayage linéaire `types.iter().find(id == ns_id)` au lieu de l'accès indexé O(1)

**Le fait.** `scoped_path.rs` résout la définition de type par un scan
linéaire, deux fois de suite par appel à `check` :

```rust
// scoped_path.rs:104-117  enum_name_if_missing_variant
ctx.program
    .types
    .iter()
    .find(|(id, _)| *id == ns_id)
    .and_then(|(_, def)| match def { … })

// scoped_path.rs:128-144  payload_enum_variant — même scan
ctx.program
    .types
    .iter()
    .find(|(id, _)| *id == ns_id)
    .and_then(|(_, def)| match def { … })
```

Or `HirProgram.types` maintient l'invariant `id == index`
(`axle_hir/src/program/mod.rs:58-60` : « id == index invariant ») et
expose un accès direct `HirProgram::type_def(id)`
(`program/queries.rs:91`) ainsi qu'une forme bornée
`self.types.get(id.0 as usize)` (`queries.rs:160`).

**Pourquoi c'est un risque ou un bug.** Coût `O(n)` par lookup, `n` =
nombre total de types du programme, multiplié par 2 (deux scans pour le
même `ns_id`) et par le nombre d'accès `Namespace::name` dans le code
source. Sur un programme avec beaucoup de classes/enums, chaque
`Color::Red` re-parcourt toute la table. C'est exactement la
recomputation évitable que l'invariant `id == index` est censé supprimer.
Aucun bug de correction (le `.find` est borné, renvoie `None` sur miss),
purement de la dette algorithmique.

**Correction/durcissement proposé (iso-sémantique).** Remplacer le scan
par l'accès indexé borné, qui préserve la sémantique « None sur id
invalide » du `.find` actuel :

```rust
ctx.program
    .types
    .get(ns_id.0 as usize)
    .and_then(|(_, def)| match def { … })
```

`get(..)` reste panic-safe (contrairement à `type_def` qui indexe
directement et paniquerait sur un id hors borne) ; il dégrade en `None`
exactement comme le `.find` actuel, donc strictement iso-sémantique même
si un `ns_id` corrompu arrivait. Passe O(n)→O(1).

**Sévérité.** S3.

---

### Finding 2 — Double balayage de `types` pour un même `ns_id` (état dispersé sur deux helpers)

**Le fait.** `check` interroge la définition d'enum via `ns_id` à deux
endroits du même chemin : d'abord `payload_enum_variant` (scoped_path.rs:29),
puis, en cas de `None`, `enum_name_if_missing_variant` (scoped_path.rs:56).
Chacun refait son propre `types.iter().find(|(id,_)| *id == ns_id)` et son
propre `match def { HirTypeDef::Enum { … } => … }`.

```rust
if let Some((variant_index, discriminant, arity, enum_name)) =
    payload_enum_variant(ctx, ns_id, name) { … }          // scan #1

if let Some(enum_name) = enum_name_if_missing_variant(ctx, ns_id, name) { … } // scan #2
```

**Pourquoi c'est un risque ou un bug.** La définition du type pour un
`ns_id` donné est résolue puis re-matchée deux fois. Au-delà du coût
(amplifie le finding 1), c'est une responsabilité dupliquée : la logique
« est-ce un enum ? quelle variante porte ce nom ? a-t-elle un payload ? »
est éclatée sur deux fonctions qui repartent du même `ns_id`. Une
évolution de la forme `HirTypeDef::Enum` doit toucher deux `match`
parallèles — canal de drift.

**Correction/durcissement proposé (iso-sémantique).** Résoudre la
définition une seule fois et router :

```rust
let def = ctx.program.types.get(ns_id.0 as usize).map(|(_, d)| d);
match def {
    Some(HirTypeDef::Enum { name: enum_name, variants, .. }) => {
        match variants.iter().enumerate().find(|(_, v)| v.name == name) {
            Some((i, v)) if !v.fields.is_empty() => /* arité>0 → erreur */,
            Some((i, v)) /* payload-bearing enum, nullary variant */
              if variants.iter().any(|x| !x.fields.is_empty())
                => /* EnumCtor */,
            Some(_) => /* payload-free → ScopedPath */,
            None    => /* unknown_enum_variant */,
        }
    }
    _ => /* genuine non-enum namespace → ScopedPath (assoc-const) */,
}
```

Un seul lookup, un seul `match` exhaustif sur la forme d'enum. Les
helpers `payload_enum_variant` / `enum_name_if_missing_variant` peuvent
rester comme fonctions privées mais doivent partager le `def` déjà
résolu (passer `&HirTypeDef` plutôt que `ns_id`), supprimant le double
scan. Comportement strictement préservé : chaque branche actuelle a son
équivalent. À faire avec une vigilance test (le fichier a déjà 4 tests
couvrant les branches payload-free/known, payload-free/unknown,
undefined-namespace, known-namespace — les garder verts est le critère).

**Sévérité.** S3.

---

### Finding 3 — Wrapper de prudence non documenté : `int_literal` / `float_literal` se disent « backward-compatible »

**Le fait.** `literals.rs:45-50` :

```rust
/// Backward-compatible wrapper that propagates no target context.
/// Call sites that know the target should invoke
/// [`int_literal_with_target`] directly.
pub(crate) fn int_literal(ctx: &mut LowerCtx, value: i64, span: Span) -> HirExpr {
    int_literal_with_target(ctx, value, None, span)
}
```

**Pourquoi c'est un risque ou un bug.** « Backward-compatible » est une
narration de l'évolution du code (il y avait un avant sans target),
proscrite par CONV-031 (« no longer / used to / historic » → le
commentaire doit décrire l'état courant comme définitif et intemporel).
Le terme ne décrit pas une propriété du code mais son historique. Ce
n'est pas un bug fonctionnel mais une violation de convention de
commentaire. Même remarque, plus légère, pour `float_literal` qui n'a pas
de doc du tout (CONV-030 : doc sur surface `pub`).

**Correction/durcissement proposé (iso-sémantique).** Reformuler en
intemporel, p.ex. :

```rust
/// Lower an integer literal with no target context — the value-based
/// default applies (I64 above the i32 range, I32 otherwise). Call sites
/// that know the declared slot type call [`int_literal_with_target`].
```

et ajouter une ligne analogue sur `float_literal`. Aucun changement de
code exécutable.

**Sévérité.** S3 (CONV-031 a un watchdog `check_no_temporal_marker.sh` ;
« backward-compatible » peut passer entre les mailles du grep mais reste
une narration historique au sens de la règle).

---

### Finding 4 — `float_literal_with_target` : aucun test, aucun cas f32

**Le fait.** `float_literal_with_target` (literals.rs:59-70) porte la
logique « cible F32 → F32, sinon F64 ». Le seul test float du fichier est
`float_literal_is_f64` (literals.rs:172) qui n'exerce QUE le chemin sans
target. Le bras `Some(HirType::F32) => HirType::F32` n'est couvert par
aucun test unitaire dans ce fichier.

**Pourquoi c'est un risque ou un bug.** CONV-033 : chaque unité doit
couvrir le chemin nominal ET au moins une variation significative. La
re-typification f32, qui est la raison d'être de la fonction (éviter le
faux mismatch `f64 vs f32` documenté lignes 56-58), peut régresser
silencieusement — p.ex. si quelqu'un « simplifie » le `match` en
renvoyant toujours F64. La symétrie avec la batterie de tests entiers
(qui, eux, couvrent target/no-target/in-range/out-of-range) est rompue.

**Correction/durcissement proposé (iso-sémantique).** Ajouter deux tests
(pur ajout, pas de changement de prod) :

```rust
#[test]
fn float_literal_follows_f32_target() {
    let mut ctx = LowerCtx::new();
    let e = float_literal_with_target(&mut ctx, 1.5, Some(&HirType::F32), sp());
    assert_eq!(e.ty, HirType::F32);
}

#[test]
fn float_literal_defaults_f64_for_non_f32_target() {
    let mut ctx = LowerCtx::new();
    let e = float_literal_with_target(&mut ctx, 1.5, Some(&HirType::I32), sp());
    assert_eq!(e.ty, HirType::F64);
}
```

**Sévérité.** S3.

---

### Finding 5 — `scoped_path` : le chemin `EnumCtor` (variante à payload, arité>0 et nullaire) n'est pas testé

**Le fait.** Les tests de `scoped_path.rs` couvrent : namespace
indéfini, namespace connu non-enum, enum payload-free variante
connue/inconnue. Aucun test n'exerce `payload_enum_variant` ni les deux
branches qu'il pilote dans `check` :
- `arity > 0` → `enum_ctor_arity` + `Error` (scoped_path.rs:33-39) ;
- variante nullaire d'un enum **à payload** → `HirExprKind::EnumCtor`
  avec `payload: Vec::new()` (scoped_path.rs:40-49).

**Pourquoi c'est un risque ou un bug.** C'est la logique la plus subtile
du fichier (un enum « payload-bearing » force même ses variantes
nullaires à passer par `EnumCtor` parce que sa valeur est l'union
`{tag, storage}`). Non testée, elle peut régresser vers un `ScopedPath`
bare → HIR mal formé pour codegen (le constructeur de struct ne serait
pas émis). C'est précisément le genre de drift sema↔codegen que le
contrat fondateur veut empêcher, et il n'a pas de filet ici.

**Correction/durcissement proposé (iso-sémantique).** Ajouter un helper
de test déclarant un enum à payload (sur le modèle de
`declare_color_enum`) et deux tests : (a) variante nullaire d'un enum à
payload → `HirExprKind::EnumCtor { payload vide }` ; (b) variante à
payload référencée sans arguments → un seul diagnostic
(`enum_ctor_arity`) + `HirExpr::Error`. Pur ajout de tests.

**Sévérité.** S3.

---

### Finding 6 — `this_expr` : la doc //! dit « produce an HirType::Error placeholder », le code émet un nœud `This` (kind), pas un `make_error`

**Le fait.** Doc module (`this_expr.rs:9-11`) : « emit E0281 and produce
an `HirType::Error` placeholder ». Le code (this_expr.rs:18-26) émet
toujours `HirExprKind::This`, en mettant seulement le **type** à
`HirType::Error` sur le chemin d'erreur :

```rust
let ty = match ctx.fn_ctx.current_class {
    Some(class_id) => HirType::HeapOwned(Box::new(HirType::User(class_id))),
    None => { ctx.err(SemanticError::this_outside_class(span)); HirType::Error }
};
ctx.make_expr(span, ty, HirExprKind::This)
```

**Pourquoi c'est un risque ou un bug.** Pas un bug de sûreté : c'est
cohérent et testé (`this_outside_class_emits_diagnostic_and_error_type`
vérifie `kind == This`, `ty == Error`). Le risque est documentaire : la
doc parle de « placeholder » au sens `make_error` (un `HirExprKind::Error`),
alors que le nœud reste un `This` typé `Error`. Un lecteur (humain ou
agent) pourrait croire que les consommateurs en aval voient un
`HirExprKind::Error` et y appliquer leur garde « kind == Error », alors
que la garde correcte ici est `ty == HirType::Error`. Ambiguïté de
contrat, pas de défaut runtime.

**Correction/durcissement proposé (iso-sémantique).** Préciser le //!  :
« Hors d'un corps de classe : émet E0281 et type le nœud `This` en
`HirType::Error` (le `kind` reste `This`) ; les passes en aval
court-circuitent sur le **type** `Error`. » Aucun changement de code.

**Sévérité.** S4.

---

### Finding 7 — `null_literal` : `Nullable<Unit>` comme type du `null` nu, sans note d'invariant

**Le fait.** `null_literal` (literals.rs:89-95) type `null` comme
`HirType::Nullable(Box::new(HirType::Unit))`.

**Pourquoi c'est un risque ou un bug.** Choix volontaire (un `null` nu
sans contexte n'a pas de classe cible ; `Nullable<Unit>` est le « bottom
nullable » qui doit s'unifier vers n'importe quel `Nullable<T>` à
l'assignation). Mais l'invariant n'est écrit nulle part : si
l'assignabilité ne traite pas `Nullable<Unit>` comme assignable à tout
`Nullable<T>` / pointeur nullable, un `let p : Foo? = null;` pourrait
faussement échouer. Aucune anomalie trouvée (hors périmètre : c'est
l'affaire d'`assignability`), mais la feuille pose un invariant tacite
non documenté et non testé du point de vue « ce type s'unifie ».

**Correction/durcissement proposé (iso-sémantique).** (a) Étoffer le doc
de `null_literal` pour énoncer l'invariant : « `Nullable<Unit>` est le
type-plancher du littéral `null` nu ; l'unification le coerce vers le
`Nullable<T>` / pointeur nullable de la cible ». (b) Optionnellement, un
test de cohérence du seul littéral existe déjà
(`null_literal_is_nullable_unit`) — il vérifie la forme mais pas
l'invariant d'unification ; ce dernier relève d'un test d'intégration
hors périmètre (à signaler à `@tests`, ne pas l'ajouter ici). Aucun
changement de code de prod.

**Sévérité.** S4.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité |
|---|---------|---------------|-----|----------|
| 1 | Scan linéaire `types.iter().find` au lieu de `types.get(id.0)` O(1) | `scoped_path.rs:104-117`, `128-144` | Perf/algo, invariant id==index | S3 |
| 2 | Double scan + `match` dupliqué de `HirTypeDef::Enum` pour le même `ns_id` | `scoped_path.rs:29-59`, `104-144` | Recomputation + responsabilité dispersée | S3 |
| 3 | Commentaire « backward-compatible » (narration historique, CONV-031) | `literals.rs:45-47` | Convention commentaire | S3 |
| 4 | `float_literal_with_target` : bras F32 non testé (CONV-033) | `literals.rs:59-70`, tests | Lacune de test | S3 |
| 5 | Chemin `EnumCtor` / `enum_ctor_arity` non testé (drift sema↔codegen latent) | `scoped_path.rs:29-49`, tests | Lacune de test | S3 |
| 6 | Doc //! `this_expr` : « placeholder » ambigu vs `This` typé Error | `this_expr.rs:9-11` | Doc/contrat | S4 |
| 7 | `null_literal` : invariant `Nullable<Unit>` tacite, non documenté | `literals.rs:89-95` | Doc/invariant | S4 |

**Bilan sûreté mémoire (axe n°1).** RAS. Aucun `unsafe`, deref, cast
ptr, GEP, alloc/free, refcount ni aliasing dans ce périmètre ; les
feuilles ne produisent que des `HirExpr` valeurs. L'overflow de littéral
est gardé en amont (lexer) et au point de stamp (E0001). Aucun
double-free / leak / use-after-free possible ici. Les findings sont de la
dette (perf, dé-duplication, commentaires, couverture de tests), pas des
défauts de correction.
