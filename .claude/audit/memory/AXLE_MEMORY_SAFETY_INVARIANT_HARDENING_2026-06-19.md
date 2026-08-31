# Sûreté mémoire & durcissement d'invariants — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction — priorité du mandat d'origine.
> **Aucun bug actif n'était ni n'est identifié** : ce rapport ne liste pas des défauts,
> il liste des **invariants porteurs qui ne sont pas rendus exécutables**.

Deux des quatre sont fermés.

Le premier : la table des bornes entières énumère toutes les variantes de
`HirType` sans bras `_`. La garde ne vit plus dans
`int_eval::limits::signed_range_of` (`crates/2-sema/axle_sema/src/hir_builder/int_eval/limits.rs:15`,
devenu un `ty.int_kind().map(…)`) mais dans `HirType::int_kind`
(`crates/0-base/axle_hir/src/ty/classify.rs:67-99`) — un nouveau type entier y
casse la table à la compilation au lieu de retomber silencieusement sur
« aucune contrainte ». Attention : les scalaires **non signés existent**
désormais de bout en bout (`u8`…`u64`, `classify.rs:73-76`), donc `signed_range_of`
est un nom trompeur — il rend la plage *non signée* d'un type `U*`.

Le second est le §2 ci-dessous, fermé par construction plutôt que par assertion.

Les deux autres tiennent toujours par discipline seule.

---

## 1. La promotion stack consomme un contrat qu'elle ne revérifie pas

`escape::collector` décide qu'un `HeapAlloc` passé en argument n'échappe pas quand le
paramètre callee est `Borrowed`/`Mutable` — seuls les `own` retiennent l'argument. La
passe est conservatrice là où il faut (cible inconnue ⇒ tous les args marqués), mais
sa correction repose entièrement sur une propriété qu'**une autre passe** garantit :
un paramètre `Borrowed` ne laisse pas son référent survivre à l'appel.

Si l'ownership-check laissait passer un callee `Borrowed` qui stocke son paramètre
dans un champ survivant, `escape` stack-promouvrait l'allocation du caller et le
callee lirait de la pile réutilisée. Ce n'est pas un défaut observé ; c'est une
dépendance inter-passe à fort enjeu, **non écrite** dans `escape/mod.rs` et **non
testée** du point de vue d'escape.

La fixture demandée existe :
`tests/samples/compile_fail/ownership/store_borrow_in_field.axle` épingle **E0513**
sur exactement cette forme — un paramètre de constructeur emprunté stocké dans un
champ — et verrouille le contrat *pour* escape depuis le côté ownership.

À faire : l'écrire dans le `//!` d'`escape`
(`crates/2-sema/axle_sema/src/hir_passes/escape/mod.rs:1-42`, qui énumère les
positions forçant l'échappement mais ne dit rien de cette dépendance
inter-passe) — tout assouplissement de l'ownership-check sur les params borrow
doit être confronté à cette passe.

Note : `OwnershipKind::Borrowed` est déjà connu pour ne **pas** être read-only en
pratique (le ledger `.claude/roadmap/reference.md` porte le landmine : `self` et les
params de classe sont écrits à travers). La propriété dont escape dépend est la
survie, pas la mutation — mais les deux se lisent sur le même enum, donc la note
doit dire laquelle.

## 2. « Exactement un free par backing single-owner » — fermé par construction

L'invariant est désormais porté par une structure de données plutôt que par une
convention : `ReleaseLedger`
(`crates/2-sema/axle_sema_kernel/src/ownership/ledger.rs`, en-tête `:1-24` —
« One backing, one release »). Son `claim` (`:232-244`) rend
`Claim::Granted` / `Held` / `Withheld`, donc un second release sur le même
backing est **irreprésentable** au lieu d'être détecté après coup ; l'aliasing
rabat les noms sur un seul backing (`ReleaseLedger::alias`). Câblé dans
`drop_insertion` en `withheld_ledger`
(`crates/2-sema/axle_sema/src/hir_passes/drop_insertion/mod.rs:503-508`),
consommé par le walker (`:601`).

Côté corpus, la forme aliasée est épinglée :
`tests/samples/compile_pass/memory/array_local_aliased_one_free.axle`, plus
`array_field_projection_alias_one_free.axle`, `array_realias_no_double_free.axle`
et `enum_field_projection_alias_no_double_free.axle`.

L'assertion `#[cfg(debug_assertions)]` que ce rapport demandait n'a pas lieu
d'être : elle détecterait ce que le type rend impossible à écrire.

## 3. Les piles LIFO de `EmitState` : l'équilibre inter-fonction est gardé, pas l'underflow

`ScopeStacks::assert_clean`
(`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/emit_state.rs:298-318`)
`debug_assert!` que `loop_stack`, `try_catch_stack`, `finally_stack` et
`cleanup_stack` sont vides entre deux corps de fonction, chacun avec son message
compté. Deux piles en sont **délibérément exclues**, motif écrit sur place
(`:319-326`) : `owned_ffi_strings` (`:282`) et `lifetime_slots` (`:289`).

Reste ouvert : aucune pile n'a de diagnostic d'**underflow**. Un `pop` sur pile
vide rend toujours `None` en silence là où une erreur interne parlante dirait
laquelle et où. Il n'y a pas d'`unwrap` de production à corriger — la question
est de savoir si chaque chemin d'erreur *dit* quelque chose.
