# Frontière sema ↔ codegen : ce que `hir_codegen` décide encore

> Snapshot du 11 novembre 2026. Périmètre : `axle_sema/src/hir_builder` et
> `axle_codegen/src/hir_codegen`, lus contre `.claude/docs/`. Aucun changement de
> comportement n'est proposé ici ; le travail à prendre est au ledger
> (`§551` à `§554`, `§559`).

## Ce qui tient

La frontière est globalement respectée, et il faut le dire avant la liste des écarts :

| Vérifié | Constat |
|---|---|
| Surface de lecture `hir_codegen/read/` | 740 lignes ; chaque porte lit un champ ou une table stampée. Les défauts sont nommés avec le sens de l'erreur (`keeps_rtti_header`, `needs_zero_init`). |
| Conversions | `HirCastExpr` porte un `CastKind` stampé ; le lowerer ne reclasse pas. |
| Idiomes de boucle | `loops/idiom.rs` n'émet que les `ArrayFill` / `ArrayCopy` / `ArrayMove` déjà stampés. |
| Diagnostics | Zéro `internal_err("…")` ou `unsupported(format!(…))` en ligne dans `hir_codegen` : tout passe par `error::msg`. |
| Variables d'environnement | Aucune lecture dans les deux régions. |
| `unsafe { … }` | Disparaît au lowering ; seul sema en tient compte. |

## Les cinq écarts

### 1. Le constructeur d'une classe qui n'en déclare pas (`§551`)

`HirAllocation::ctor_fid` est une `Option`. Quand elle est vide, codegen cherche
lui-même le constructeur à lancer, et les deux sites ne cherchent pas pareil :

```
alloc/heap.rs        resolve_ctor   site.ctor_fid  ou  le premier ancêtre qui déclare UN constructeur
concurrency/spawn.rs                alloc.ctor_fid ou  la classe elle-même si elle déclare UN constructeur
```

Le commentaire de `spawn.rs` annonce le repli sur l'ancêtre ; le code ne remonte pas
la chaîne. C'est le cas d'école « deux portes pour une frontière ». La règle
« quel constructeur initialise une sous-classe sans constructeur » est une règle
du langage : elle appartient à sema, dont `ctor_check` résout déjà les
constructeurs pour ses propres refus.

Cible : `ctor_fid` toujours renseigné par sema quand un constructeur doit tourner,
un variant explicite quand aucun ne tourne (`CtorToRun::{Declared(fid), Inherited(fid), None}`),
et codegen qui ne lit plus `read::class::constructor` depuis un site d'allocation.

### 2. Les builtins génériques se dispatchent sur le type dans codegen (`§552`)

`builtins/hash.rs`, `cmp3.rs`, `sortkey.rs` et `print/coerce.rs` choisissent leur
émission en inspectant `args[0].ty` : 133 tests de forme sur `HirType` à eux
quatre, 223 dans tout `builtins/`. Les en-têtes de module l'assument : le choix est
fait là pour que la monomorphisation n'ait rien à réécrire.

L'argument est réel (un corps cloné change de type sans changer de nœud) mais il
confond deux choses : *quand* la décision est prise et *qui* la prend. Une passe
sema qui tourne après la monomorphisation peut stamper la stratégie sur le nœud
(`HashStrategy::{Integer, Float, String, Fields(..)}`,
`OrderStrategy`, `PrintCoercion`), et codegen transcrit. Bénéfices attendus :

- les types sans stratégie deviennent un diagnostic sema avec un `Span`, plus une
  erreur interne de codegen ;
- une passe HIR peut spécialiser ou plier `hash_key` / `cmp3` avant LLVM ;
- le tableau « quel type se hache comment » existe une fois (aujourd'hui il est
  réparti entre trois fichiers qui doivent rester d'accord).

### 3. `signature_return_type` : un repli de production pour des fixtures de test (`§553`)

`functions/return_policy.rs` recalcule le type de retour promu quand
`effective_return_type` vaut `Unit` et que le type déclaré ne l'est pas. Le cas
n'existe que pour un `HirFunction` construit à la main par un test. Le repli appelle
le promoteur canonique, donc il ne diverge pas ; mais c'est du code de production
dont le seul appelant est le harnais, et il masque un stamp oublié au lieu de le
signaler. Cible : les fixtures passent par un constructeur de test qui appelle
`main_signature`, et le lecteur devient une lecture nue.

### 4. L'atomicité des refcounts sans nœud (`§554`)

Trois émissions n'ont pas de nœud `RefcountInc` / `RefcountDec` où lire
`atomicity` : la capture d'une fermeture, la libération de son environnement,
`unshare`. Elles passent par `ProgramCodegen::refcount_atomicity(class_id)`, qui
rejoue la règle « partagé entre threads ou non » depuis une table de programme.
La table est stampée, donc la décision reste celle de sema ; ce qui manque est le
porteur. Le fait vit à deux endroits (le nœud, la table) et un site sans nœud ne
peut pas recevoir une réponse plus fine que sa classe.

Cible : `ClosureEnvLayout` porte l'atomicité de chaque capture, le nœud `unshare`
la sienne ; `refcount_atomicity` disparaît.

### 5. L'emballage `T | null` deviné d'après la forme LLVM (`§559`)

Sema stampe `CastKind::NullableWrap`, et `expr/casts.rs` le transcrit. Cinq autres
frontières n'attendent pas ce stamp :

```
exit/clean.rs            return            coerce_nullable_boundary(ret_ty, v)
expr/control.rs          if-expression     coerce_nullable_boundary(result_ty, v)
mem/field.rs             lecture de champ  coerce_nullable_boundary(result_ty, loaded)
stmt/var_decl.rs         let               coerce_nullable_boundary(ty, v)
assignment/assign.rs     store             reconcile_store_shape(addr, v)
```

`coerce_nullable_boundary` regarde le type LLVM de `v` : identique à la struct
cible, la valeur passe ; un pointeur, c'est le littéral `null` ; sinon on emballe
`{ true, v }`. Le commentaire de la fonction dit lui-même où le critère est
mince : un payload struct ne se distingue de son enveloppe que par égalité de
types. `reconcile_store_shape` fait le même geste pour une adresse rangée dans
un champ entier de frame async.

C'est la décision la plus proche d'une vraie re-dérivation dans tout
`hir_codegen` : codegen ne lit pas un fait, il le reconstruit depuis sa propre
sortie. Cible : `lower_into_slot` (sema) est la seule porte de toute frontière
typée, elle pose le `NullableWrap` ; les cinq appels deviennent une assertion.

Le site `stmt/drop_enum.rs` (`emit_shared_dec`) relève de l'écart 4 : il lit la
classe sur le type du champ parce qu'aucun nœud ne la porte.

### Déjà au ledger, à lire avec cette fiche

- `refactor.md` 15.8 : le saut du refcount sur un paramètre `Borrows`, décidé par
  un `if let HirExprKind::Param` que le lint ne voit pas ; un `TypeParam`
  résiduel émis en `i8` muet.
- `§286` : la liste des types affichables écrite deux fois (recoupe l'écart 2).
- `§288` : le `return` et `lower_into_slot` (recoupe l'écart 5).

## Ce que le HIR ne porte pas

| Manque | Conséquence | Statut |
|---|---|---|
| `HirStmt` n'a pas d'identité (`span`, `kind`) alors que `HirExpr` a un `HirNodeId` | un fait sur un `if` est indexé par l'id de sa **condition** (`cold_if_arms`, `unpredictable_branches`) ; une réécriture de la condition perd le fait sans bruit | tables à clé de nœud déjà listées au ledger (`reference.md`) ; l'identité de statement est la cause |
| Aucune marque d'origine sur un nœud désucré (`for-of`, destructuration, interpolation, `?.`, `try`-with-resources) | une passe ne peut pas distinguer ce que l'utilisateur a écrit de ce que le lowering a fabriqué ; le LSP et les diagnostics retombent sur le `Span` | fiche seulement — à ouvrir quand un consommateur en a besoin |
| Dix drapeaux `bool` sur les payloads (`nonnull`, `branchless`, `inclusive`, `value_owned`, `binding_owned`, `arena_per_iteration`, `arena_finalizers_per_iteration`, `has_outer_continue`, `refcount_on_capture`, `preserves_caller_locals`), 23 sur `HirFunction` / `HirLocal` / `HirParameter` | CONV-015 ; un `true` au site de construction ne dit pas ce qu'il affirme | `§557` |

## Ordre conseillé

1. `§551` et `§559` (les deux où une divergence est observable).
2. `§553` (suppression pure).
3. `§554` (un champ sur une structure existante).
4. `§552` (la plus grosse : une passe post-monomorphisation, trois lowerers à vider).
