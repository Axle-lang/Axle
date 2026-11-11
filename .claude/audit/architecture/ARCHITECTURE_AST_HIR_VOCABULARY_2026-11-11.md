# Vocabulaire AST ↔ HIR : un construit, un nom

> Snapshot du 11 novembre 2026. Travail à prendre : ledger `§557`.

## Le constat

L'AST nomme ses nœuds en toutes lettres ; le HIR abrège, et pas toujours de la même
façon. Le lecteur qui suit un construit de `axle_ast` à `axle_hir` doit traduire.

| Construit | AST (`Expression`) | HIR (`HirExprKind`) | Écart |
|---|---|---|---|
| accès à un champ | `FieldAccess` | `Field` | suffixe |
| accès sûr | `SafeFieldAccess` | `SafeField` | suffixe |
| indexation | `IndexAccess` | `Index` | suffixe |
| appel | `FunctionCall`, `MethodCall`, `SafeMethodCall` | `Call` (cible dans `HirCallTarget`) | fusion voulue |
| adresse | `AddressOf` | `AddrOf` | abréviation |
| déréférencement | `Dereference` | `Deref` | abréviation |
| affectation | `Assignment` | `Assign` | abréviation |
| affectation composée | `CompoundAssignment` | `Compound` | le nom HIR ne dit plus « affectation » |
| `++` / `--` | `PostIncrement`, `PreIncrement`, `PostDecrement`, `PreDecrement` | `IncDec` | fusion voulue, nom opaque |
| partage | `Share` | `ShareOwned` | précision HIR |
| reprise | `Unshare` | `TryUnwrapShared` | deux verbes pour un mot-clé |
| montée d'un `Weak` | `Upgrade` | `UpgradeWeak` | précision HIR |
| compteur | `RefcountIncrement`, `RefcountDecrement` | `RefcountInc`, `RefcountDec` | abréviation |
| allocation | `New`, `ArenaAllocate` | `StackAlloc`, `ArenaAlloc`, `HeapAlloc`, `SharedAlloc` | le HIR porte le palier : voulu |
| taille / décalage | `SizeOf`, `OffsetOf` | `LayoutQuery` | fusion voulue |
| binaire | `Binary` | `ArithBinary`, `CmpBinary`, `LogicBinary`, `BitBinary`, `RangeBinary` | le HIR porte la famille : voulu |

Côté statements, `Drop` (AST) devient une famille (`Free`, `FreeArray`,
`DropOwnedObject`, `DropTraitObject`, `DropEnumPayload`, `DropArray`,
`DropClosureEnv`, `StringFree`, `ReclaimSlot`, `StackDtor`, `MutexDestroy`,
`CloseStdlibHandle`, `CancelFutureHandle`) où trois verbes — `Free`, `Drop`,
`Destroy` — et deux ordres de mots (`StringFree`, `FreeArray`) désignent la même
action : rendre ce qu'un propriétaire tenait.

## Ce qui est un vrai écart et ce qui ne l'est pas

Une **fusion** ou une **précision** est le travail du lowering : le HIR sait le
palier d'une allocation, la famille d'un opérateur, et que quatre formes de `++`
sont une seule opération. Ces lignes restent.

Une **abréviation** n'apporte rien et coûte une traduction (CONV-039). Ces lignes
partent : le HIR prend le mot de l'AST, sans le suffixe `Access` que le contexte
rend inutile des deux côtés.

| Aujourd'hui | Cible, des deux côtés |
|---|---|
| `FieldAccess` / `Field` | `Field` |
| `SafeFieldAccess` / `SafeField` | `SafeField` |
| `IndexAccess` / `Index` | `Index` |
| `AddressOf` / `AddrOf` | `AddressOf` |
| `Dereference` / `Deref` | `Dereference` |
| `Assignment` / `Assign` | `Assign` |
| `CompoundAssignment` / `Compound` | `CompoundAssign` |
| `RefcountIncrement` / `RefcountInc` | `RefcountIncrement` |
| `Unshare` / `TryUnwrapShared` | `Unshare` |
| `Upgrade` / `UpgradeWeak` | `UpgradeWeak` |
| `IncDec` | `Step` avec `StepDirection` et `StepPosition` |
| `StringFree`, `FreeArray`, `MutexDestroy`, … | un verbe (`Release…`) et un ordre (`Release` + objet) |

## Contraintes du renommage

- Les variantes HIR sont sérialisées dans le blob de la stdlib par **position**,
  pas par nom : un renommage pur ne change pas le schéma. Un réordonnancement ou
  une fusion, si.
- `axle_internal_lint` dérive plusieurs listes des noms de `axle_hir`
  (`kind-match-outside-dispatcher`, `hir-fact-call-in-codegen`) : elles suivent
  seules. `axle_doccheck` tient les noms cités dans les pages et les commentaires :
  elles cassent, ce qui est le filet voulu.
- Les sorties `--emit=hir` et l'outil MCP `axle_hir` affichent ces noms ; les
  attentes des tests qui les lisent bougent dans le même commit.
- Un renommage par commit, le dispatcher exhaustif faisant le reste.

## Informations que l'AST a et que le HIR ne garde pas

| Information | Devenir | Faut-il la garder ? |
|---|---|---|
| bloc `unsafe` | fondu dans un `Block` | non : seul sema s'en sert |
| arguments nommés | réordonnés en positionnels | non pour codegen ; le LSP relit l'AST |
| forme d'origine d'un nœud désucré (`for-of`, destructuration, interpolation, `?.`) | perdue | à garder le jour où une passe HIR ou un diagnostic en a besoin : une énumération `Origin` sur `HirStmt`, pas un commentaire |
| identité d'un statement | `HirStmt` n'a pas d'id | oui : c'est la cause des tables indexées par l'id d'une condition |
