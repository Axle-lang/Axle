# Sûreté mémoire & durcissement d'invariants — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction — priorité du mandat d'origine.
> **Aucun bug actif n'était ni n'est identifié** : ce rapport ne liste pas des défauts,
> il liste des **invariants porteurs qui ne sont pas rendus exécutables**.

Le premier des quatre est fermé : `int_eval::limits::signed_range_of` énumère
désormais toutes les variantes de `HirType` sans bras `_`, et dit en commentaire
pourquoi — un nouveau type entier casse la table à la compilation au lieu de retomber
silencieusement sur « aucune contrainte ». L'invariant « pas de scalaire non signé,
donc `checked_div`/`checked_rem`/`checked_shr` signés sont la sémantique exacte » est
maintenant gardé par le compilateur, pas par la discipline.

Les trois autres tiennent toujours par discipline seule.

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

À faire : l'écrire dans le `//!` d'`escape` (tout assouplissement de l'ownership-check
sur les params borrow doit être confronté à cette passe), et une fixture `compile_fail`
où un `Borrowed`-param tente de stocker son référent — verte aujourd'hui, elle
verrouille le contrat *pour* escape.

Note : `OwnershipKind::Borrowed` est déjà connu pour ne **pas** être read-only en
pratique (le ledger `roadmap/README.md` porte le landmine : `self` et les params de classe
sont écrits à travers). La propriété dont escape dépend est la survie, pas la
mutation — mais les deux se lisent sur le même enum, donc la note doit dire laquelle.

## 2. « Exactement un free par backing single-owner » n'a pas d'assertion

`drop_insertion` n'est pas une alias-analysis : l'unicité du free tient à `OriginMap`
+ `owned_origins.claim(origin)`, qui réclame chaque allocation une seule fois. Un
alias ultérieur réutilise le cleanup existant ; un `Shared<T>`, à l'inverse, garde son
`RefcountDec` par alias.

Le point de rupture est la **complétude d'`OriginMap`** : une forme d'init non
reconnue laisse soit le binding non réclamé (fuite), soit deux bindings réclamant le
même backing (double-free). L'exhaustivité est portée par un enum, pas par le
compilateur.

À faire : une assertion `#[cfg(debug_assertions)]` en fin de `rewrite_function`
vérifiant qu'aucun `origin` n'apparaît dans plus d'un cleanup émis. Un double-free
deviendrait un panic de développement à l'endroit exact, au lieu d'un exit code
aberrant dans le binaire de l'utilisateur.

## 3. Les piles LIFO de `EmitState` : une seule est gardée

Le dispatcher de statements fait le bon geste sur `Defer` — `defer_stack.last_mut()`
absent ⇒ `internal_err(msg::DEFER_WITHOUT_FRAME)`, jamais un `defer` silencieusement
perdu. Les autres piles à discipline push/pop de `EmitState` (cleanup, finally,
owned-ffi-strings, loop) méritent le même traitement : un `pop` sur pile vide ou une
profondeur incohérente doit produire une erreur interne parlante, pas un `Ok(())`.
Il n'y a pas d'`unwrap` de production à corriger — la question est de savoir si chaque
chemin d'erreur *dit* quelque chose.
