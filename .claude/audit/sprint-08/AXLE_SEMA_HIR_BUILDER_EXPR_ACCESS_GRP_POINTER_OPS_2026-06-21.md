# Audit sprint-08 — access_grp : lvalue.rs + pointer_ops.rs

**Périmètre.** `crates/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs`
et `crates/axle_sema/src/hir_builder/expr/access_grp/pointer_ops.rs`.
Modules satellites lus pour la traçabilité des invariants :
`access_grp/access.rs`, `expr/assignment.rs`,
`expr/mem/collections.rs` (chemin rvalue `index_access`),
`bounds/mod.rs`, `assignability/{mod,rules}.rs`,
`axle_hir/src/ty/peel.rs` + `classify.rs`,
`axle_codegen/src/hir_codegen/assignment/lvalue.rs`.

**Thématique.** Sûreté mémoire du chemin lvalue : deref de `ptr<T>` et
accès champ/index sur la gauche d'une affectation ; garde E0707 hors
`unsafe` ; résolution lvalue → pointeur LLVM côté codegen. Question
directrice : un deref non gardé ou un accès non pointeur peut-il franchir
sema et atteindre `lvalue_ptr` → `into_pointer_value()` (panique inkwell
sur valeur non pointeur) ?

**Sévérité dominante.** S1 (une fuite vers `into_pointer_value()` sur un
opérande non pointeur via le chemin `*<non-pointeur> = …`).

**Risque de régression des corrections proposées.** Faible. La
correction centrale ajoute une garde manquante qui rejette des programmes
aujourd'hui **mal acceptés** (puis crash codegen) ; elle ne change aucun
programme valide, donc samples `compile_pass` et invariants restent
verts, et le `compile_fail` correspondant gagne enfin son diagnostic
attendu.

---

## Finding 1 — `*<non-pointeur> = …` n'émet AUCUN diagnostic et atteint `into_pointer_value()` (panique codegen)

### Le fait

`deref_lvalue` (lvalue.rs:133-146) ne gère QUE le cas `ptr<T>` brut hors
`unsafe`. Il n'y a aucune vérification que l'opérande est réellement un
pointeur, contrairement au chemin rvalue `pointer_ops::dereference`
(pointer_ops.rs:41-50) qui émet `deref_non_pointer` (E0001) quand
`peel_pointer()` renvoie `None`.

```rust
// lvalue.rs:133
fn deref_lvalue(ctx: &mut LowerCtx, inner: &AstExpression, span: Span) -> HirLValue {
    let inner_hir = convert_expression(ctx, inner);
    if matches!(inner_hir.ty, axle_hir::HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "writing through a `ptr<T>`",
            span,
        ));
    }
    check_const_root(ctx, &inner_hir, span);
    HirLValue::Deref(Box::new(inner_hir))   // <-- renvoyé même si inner_hir n'est PAS un pointeur
}
```

Côté codegen, `lvalue_ptr` traite `HirLValue::Deref` sans aucune garde de
forme (assignment/lvalue.rs:31-34) :

```rust
HirLValue::Deref(expr) => {
    let v = cg.lower_expr(expr)?;
    Ok(v.into_pointer_value())   // panique inkwell si v n'est pas un pointeur
}
```

Le filet censé attraper le cas est l'unique passe d'assignabilité de
`assign` (assignment.rs:47-52). Or `lvalue_type` (assignment.rs:343) fait
`inner.ty.peel_pointer().cloned().unwrap_or(HirType::Unit)`. Pour un
opérande non pointeur (`i32`, instance de classe `User(..)`, …),
`peel_pointer()` renvoie `None` → type de cible **`Unit`**. La passe
appelle ensuite `is_assignable_in(rhs.ty, Unit, VariableInit)`.

Dans `assignability/rules.rs`, le tout premier garde est
`if from == to { return true; }` (rules.rs:22-24). Donc **dès que le RHS
est lui aussi `Unit`** (appel de fonction `void`) ou `Error`, la passe
**accepte** l'affectation : aucun diagnostic n'est émis et le nœud
`HirLValue::Deref(<i32/User>)` part en codegen.

Reproductions (toutes franchissent sema sans erreur) :

```
fn sink() { }            // retourne Unit
*42 = sink();            // inner_hir.ty = I32  → Deref(i32)  → into_pointer_value() panique
*obj = sink();           // obj : une classe par valeur (User) → Deref(struct) → panique
```

Même sans appel `void` : `*42 = autreUnit` ou tout RHS de type `Error`
(produit dès qu'une sous-expression a déjà erroré) ouvre la même brèche
via le garde `Error absorbs` (rules.rs:28-30).

### Pourquoi c'est un risque ou un bug

C'est exactement le scénario "sema décide, codegen transcrit" pris en
défaut : codegen suppose l'invariant « un `HirLValue::Deref` porte un
opérande pointeur » mais sema ne le garantit pas sur ce chemin.
`into_pointer_value()` d'inkwell n'est pas une erreur typée — c'est une
**panique** (assertion C++ côté LLVM via le wrapper Rust), donc un crash
du compilateur sans diagnostic, et la panique peut traverser la frontière
FFI inkwell (CONV-023). Le chemin rvalue se protège déjà
(`deref_non_pointer`) ; le chemin lvalue a oublié la même garde. C'est une
divergence read/write classique — le commentaire de `deref_lvalue` parle
même de « mirror of the read gate » mais ne reflète QUE la garde E0707,
pas la garde non-pointeur.

### Correction / durcissement proposé (iso-sémantique)

Refléter complètement le chemin rvalue : si l'opérande n'est pas
déréférençable, émettre `deref_non_pointer` et renvoyer `HirLValue::Error`
(qui est court-circuité proprement par `assign`/`compound`/`inc_dec` —
ils testent déjà `HirLValue::Error`). Iso-sémantique : on ne fait que
rejeter des programmes qui aujourd'hui ou bien crashent codegen, ou bien
reçoivent un message « expected `()` » incompréhensible.

```rust
fn deref_lvalue(ctx: &mut LowerCtx, inner: &AstExpression, span: Span) -> HirLValue {
    let inner_hir = convert_expression(ctx, inner);
    if matches!(inner_hir.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "writing through a `ptr<T>`", span,
        ));
    }
    // Symétrie avec pointer_ops::dereference : un opérande non
    // déréférençable doit diagnostiquer, jamais produire un Deref que
    // codegen passera à into_pointer_value().
    if inner_hir.ty.peel_pointer().is_none()
        && !matches!(inner_hir.ty, HirType::Unit | HirType::Error)
    {
        let p = ctx.pretty_type(&inner_hir.ty);
        ctx.err(SemanticError::deref_non_pointer(&p, span));
        return HirLValue::Error;
    }
    check_const_root(ctx, &inner_hir, span);
    HirLValue::Deref(Box::new(inner_hir))
}
```

(Le `Unit | Error` est exempté pour ne pas empiler un second diagnostic
quand l'opérande a déjà erroré upstream — même discipline qu'en
pointer_ops.rs:44.) Ajouter le test
`test_deref_lvalue_non_pointer_emits_error_and_error_lvalue`.

### Sévérité
**S1** (panique codegen / sûreté de la frontière FFI, invariant
sema→codegen non garanti).

---

## Finding 2 — Le chemin lvalue d'indexation ne vérifie pas que l'index est entier (asymétrie read/write)

### Le fait

`index_access_lvalue` (lvalue.rs:106-131) appelle directement
`bounds::check_index_access` et construit le `HirLValue::Index`, **sans
jamais vérifier le type de l'index**. Or `bounds::check_index_access`
(bounds/mod.rs:48-92) ne valide pas non plus que l'index est entier — il
ne raisonne que sur la *plage* numérique pour un récepteur `Array`.

Le chemin rvalue, lui, garde explicitement (mem/collections.rs:200-208) :

```rust
if !matches!(idx.ty, HirType::I8 | HirType::I16 | HirType::I32
    | HirType::I64 | HirType::Unit | HirType::Error) {
    ctx.err(SemanticError::array_index_not_integer(&idx_p, span));
}
```

`index_access_lvalue` n'a pas cet équivalent. Conséquence : `arr[true] = …`
ou `arr[obj] = …` franchit le chemin write sans diagnostic d'index. La
passe d'assignabilité de `assign` ne rattrape pas : elle compare le RHS au
*type d'élément*, jamais le type de l'index. Le nœud part en codegen avec
un index non entier (`compute_index_gep`).

### Pourquoi c'est un risque ou un bug

Le commentaire de `index_access_lvalue` (lvalue.rs:114-116) affirme
« Mirror the rvalue bounds check on the write path so `arr[i] = …` is
rejected for the same provable cases » — mais le miroir est partiel : il
copie le bounds check et oublie la garde de type d'index. C'est une
divergence read/write : la même syntaxe est rejetée en lecture et
acceptée en écriture. L'impact mémoire dépend de ce que LLVM fait d'un
index non entier dans le GEP (au mieux un cast implicite douteux, au pire
une IR invalide attrapée seulement par `module.verify()`), mais quoi
qu'il en soit l'invariant « l'index d'un GEP est entier » n'est plus
stampé par sema.

### Correction / durcissement proposé (iso-sémantique)

Factoriser la garde d'intégrité d'index du chemin rvalue dans un helper
partagé (p.ex. `bounds::require_integer_index(ctx, &idx, span)` ou une
fonction libre dans `access_grp`) et l'appeler depuis les **deux** sites
(`index_access` rvalue et `index_access_lvalue`). Iso-sémantique : le
chemin rvalue est inchangé ; le chemin write gagne le diagnostic qui lui
manque pour des programmes aujourd'hui mal acceptés.

```rust
// dans index_access_lvalue, avant check_index_access :
require_integer_index(ctx, &idx, span);
```

Ajouter `test_index_lvalue_non_integer_index_emits_error`.

### Sévérité
**S2** (bug logique / divergence read-write d'un fait que sema doit
stamper ; impact mémoire conditionnel à la tolérance du GEP).

---

## Finding 3 — Indexation/accès champ d'un `ptr<T>` brut : diagnostic trompeur, pas de garde E0707

### Le fait

`peel_class_id` (peel.rs:15-) ne traverse pas `HirType::Ptr`, et
`peel_indexable` (peel.rs:230-287) renvoie `None` pour `Ptr(_)`. Donc :

- `p.field` avec `p : ptr<Point>` → `field_access_lvalue` :
  `receiver.ty.is_pointer_like()` est **false** pour `Ptr` (classify.rs:210
  n'inclut pas `Ptr`), mais `has_addressable_root` est **true** si `p` est
  un `Local`. On passe donc le garde temporaire, puis `peel_class_id()`
  renvoie `None` → `field_not_found("(non-object type)", …)`.
- `p[i]` avec `p : ptr<T>` → `index_access_lvalue` construit un
  `HirLValue::Index` dont le récepteur `ptr<T>` n'est pas indexable ; le
  type d'élément côté `lvalue_type` retombe sur `Unit`.

Dans aucun de ces deux cas l'opération brute sur `ptr<T>` n'est gardée par
E0707 (alors que `deref_lvalue` et `pointer_ops::dereference` le sont, et
que le cast `ptr` l'est aussi — coerce/type_ops.rs:106). L'accès
champ/index d'un pointeur brut est pourtant une arithmétique de pointeur
non vérifiée du même ordre qu'un deref.

### Pourquoi c'est un risque ou un bug

Deux symptômes : (1) le diagnostic est trompeur — `p.field` sur
`p : ptr<Point>` rapporte « non-object type » / « field not found » alors
que la vraie raison est « opération de pointeur brut hors `unsafe` » ;
(2) la discipline `unsafe` n'est pas cohérente sur toute la surface
`ptr<T>` (deref gardé, cast gardé, mais accès champ/index non gardés).
Ce n'est pas une faille mémoire immédiate (les deux retombent sur
`field_not_found`/`Unit` puis sont attrapés ailleurs), mais c'est un trou
de cohérence de la politique E0707 et une mauvaise expérience de
diagnostic. À surveiller : si un jour `peel_class_id`/`peel_indexable`
traversent `Ptr` (pour supporter `p->field` à la C), ce chemin
deviendrait un accès mémoire non gardé.

### Correction / durcissement proposé (iso-sémantique)

Avant les appels à `peel_class_id`/`check_index_access`, ajouter dans
`field_access_lvalue` et `index_access_lvalue` la même garde que
`deref_lvalue` :

```rust
if matches!(receiver.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
    ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
        "accessing a field through a `ptr<T>`",   // resp. "indexing a `ptr<T>`"
        span,
    ));
    return HirLValue::Error;
}
```

Iso-sémantique en pratique : hors `unsafe` on remplace un `field_not_found`
par le E0707 correct (même verdict « rejeté », meilleur message) ; à
l'intérieur d'`unsafe` le comportement actuel (`field_not_found`/`Unit`)
est conservé tant que les peelers ne traversent pas `Ptr`. Le libellé
exact à factoriser dans `error::msg::memory` à côté de
`raw_ptr_op_outside_unsafe` (déjà paramétré par `op: &str`, donc aucun
nouveau code d'erreur).

### Sévérité
**S3** (cohérence de politique + qualité de diagnostic ; latence mémoire
si les peelers évoluent).

---

## Finding 4 — `address_of` n'a pas de garde de cas d'erreur et n'est pas testé pour un opérande déjà erroré

### Le fait

`address_of` (pointer_ops.rs:20-24) enveloppe inconditionnellement
l'opérande :

```rust
pub(crate) fn address_of(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::AddrOf(Box::new(inner)))
}
```

Si `operand` est une expression sans stockage adressable (`&42`,
`&(a + b)`, `&f()`), le type produit est `HeapOwned<i32>` etc. et le nœud
`AddrOf` part en codegen. La question de sûreté est : codegen sait-il
prendre l'adresse d'un temporaire ? La symétrie attendue est celle de
`field_access_lvalue`, qui rejette explicitement les temporaires via
`has_addressable_root` (lvalue.rs:76-79, commentaire « Codegen would spill
the value into a fresh alloca and the write would be discarded »).
`address_of` n'a aucun garde équivalent, et aucun test ne couvre
`&<temporaire>`.

### Pourquoi c'est un risque ou un bug

Prendre l'adresse d'un rvalue temporaire produit un pointeur vers un
alloca jetable (dangling dès la fin d'instruction), ou une IR invalide.
Que codegen matérialise un alloca de spill (pointeur dangling silencieux)
ou panique sur `into_pointer_value`/GEP, l'invariant « `AddrOf` porte une
place adressable » n'est garanti nulle part dans ce périmètre. Le
finding 1 est le cas confirmé ; celui-ci en est le pendant côté `&` et
mérite au minimum une vérification : soit codegen le gère (alors le
documenter), soit il faut le même garde `has_addressable_root` qu'au
finding 1. Il manque par ailleurs le test du cas d'erreur (CONV-033 :
chaque unité doit couvrir au moins un cas d'erreur — `address_of` n'a que
le happy path).

### Correction / durcissement proposé (iso-sémantique)

À confirmer par lecture de `hir_codegen/.../addr_of` (hors périmètre) :
si codegen ne sait pas adresser un temporaire, ajouter dans `address_of`
le garde `has_addressable_root`/`is_pointer_like` (réutiliser exactement
le prédicat de lvalue.rs:153) et émettre un diagnostic typé +
`HirExpr::Error`. Si codegen matérialise un alloca volontairement (sémantique
de `&temporaire` voulue), documenter cet invariant dans le `//!` du
module pour lever l'ambiguïté. Dans les deux cas, ajouter un test du cas
limite. Strictement iso-sémantique tant qu'on ne fait que documenter ou
rejeter un cas déjà cassé.

### Sévérité
**S2** (sûreté mémoire potentielle — pointeur vers temporaire — à
confirmer côté codegen ; lacune de test CONV-033).

---

## Axes audités SAINS (pour calibrer et éviter une « correction » destructrice)

- **Garde E0707 du deref `ptr<T>` (rvalue + lvalue).** Correcte et
  symétrique : `pointer_ops::dereference` (pointer_ops.rs:32) et
  `deref_lvalue` (lvalue.rs:138) gardent toutes deux `Ptr(_)` hors
  `unsafe`, testées des deux côtés (pointer_ops.rs:157-186). Le compteur
  `unsafe_depth` est équilibré par RAII (`with_unsafe`,
  lower_ctx.rs:251-256). Ne pas toucher.
- **`check_const_root` / `const_root_name`** (lvalue.rs:177-205) : récursion
  exhaustive sur Field/SafeField/Index/Deref, bras `_ => None` justifié
  (temporaires/appels filtrés ailleurs), pas de panique, noms résolus en
  best-effort sur le chemin d'erreur uniquement. Couvert par deux tests
  de régression (arr[0] et *p à travers une racine const). Sain.
- **`enforce_field_writable` / readonly** (lvalue.rs:222-236) : la règle
  « readonly assignable seulement sur `this` dans le ctor de la classe
  propriétaire » est correctement formulée (`receiver_is_this &&
  current_ctor_class == Some(origin)`), pas de faille.
- **`has_addressable_root`** (lvalue.rs:153-165) : exhaustif, bras `_ =>
  false` conservateur (rejette par défaut — le bon sens pour un garde de
  sûreté). Le `cannot_mutate_temporary_field` qu'il protège évite bien la
  perte de données silencieuse décrite dans son commentaire.
- **`check_heap_shared`** (pointer_ops.rs:86-92) pour refcount inc/dec :
  exige `HeapShared` (le header de refcount n'existe que là), exempte
  `Unit|Error` pour ne pas cascader, testé (`refcount_on_int_errors`).
  C'est précisément la garde qui empêche un `RefcountInc/Dec` sur une
  valeur sans header (corruption mémoire) — saine et essentielle.
- **Pas d'`unwrap`/`panic!`/`unreachable!` en prod** dans les deux
  fichiers (les `.unwrap()` sont confinés aux `#[cfg(test)]`). Les
  fallback `unwrap_or_else(|| "<local>".into())` sont sur le chemin
  d'erreur et cosmétiques. Conforme CONV-021/023.
- **SSOT diagnostics** : tous les messages passent par des factories
  (`SemanticError::*`), aucun `format!` multi-ligne au site, aucun
  `{:?}` de type. Conforme CONV-008/009. Spans réels partout
  (CONV-024). Docs `//!` de module présentes et justes.
- **Taille fichiers** : lvalue.rs 387 l. (≈140 prod hors tests),
  pointer_ops.rs 188 l. — sous le cap 450 (CONV-017).

---

## Tableau de synthèse priorisé

| # | Sévérité | Fichier:ligne | Problème | Correction (iso-sémantique) |
|---|----------|---------------|----------|------------------------------|
| 1 | **S1** | lvalue.rs:133-146 → codegen assignment/lvalue.rs:31-34 | `*<non-pointeur> = …` n'émet aucun diagnostic ; quand le RHS est `Unit`/`Error` le `HirLValue::Deref` atteint `into_pointer_value()` → panique inkwell | Ajouter la garde `deref_non_pointer` + retour `HirLValue::Error`, miroir complet de `pointer_ops::dereference` |
| 2 | **S2** | lvalue.rs:106-131 (vs mem/collections.rs:200-208) | Le chemin write d'indexation ne vérifie pas que l'index est entier (le chemin read le fait) | Factoriser `require_integer_index` partagé, appeler dans les deux chemins |
| 3 | **S3** | lvalue.rs:63-104 / 106-131 | Accès champ/index d'un `ptr<T>` brut hors `unsafe` rapporte un diagnostic trompeur, pas E0707 | Ajouter le garde `Ptr(_) && !in_unsafe → raw_ptr_op_outside_unsafe + Error`, comme `deref_lvalue` |
| 4 | **S2** | pointer_ops.rs:20-24 | `address_of` n'a aucun garde pour un opérande temporaire (pas de stockage adressable) ; pas de test de cas d'erreur | Confirmer le comportement codegen ; si non géré, ajouter le garde `has_addressable_root` + diagnostic, sinon documenter l'invariant. Ajouter le test du cas limite |

**Priorité d'action :** Finding 1 d'abord (sûreté mémoire confirmée,
panique compilateur), puis Finding 4 (à confirmer côté codegen mais même
classe de risque), puis Findings 2 et 3 (divergences read/write et
cohérence de la politique `unsafe`). Aucun de ces correctifs ne change un
programme valide — ils ne font que rejeter, avec le bon diagnostic, des
formes aujourd'hui mal acceptées qui cassent en aval.
