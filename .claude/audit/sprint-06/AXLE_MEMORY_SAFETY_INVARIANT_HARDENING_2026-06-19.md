# Sûreté mémoire & durcissement d'invariants — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : « aucune merde mémoire/pointeur » — passes de gestion mémoire, invariants implicites porteurs de sûreté.
> **Sévérité** : correction — **priorité explicite du mandat**.
> **Risque de régression des corrections** : faible (essentiellement des assertions de défense + tests ciblés ; aucune réécriture de logique de réécriture).

---

## 0. Résultat principal (rassurant)

> **Aucun bug mémoire actif n'a été identifié** dans le chemin de production de `escape`, `drop_insertion`, `refcount_balance`, `ffi_string_ownership`, ni dans le `const_fold`/`int_eval`.

Les passes de sûreté mémoire sont **soigneusement écrites**, abondamment commentées sur leurs invariants (`// SAFETY:` côté runtime, raisonnements d'aliasing côté sema), et conservatrices aux bonnes endroits. Le code de production sema+codegen ne contient **aucun** `.unwrap()` / `panic!` (vérifié avec le détecteur de frontière de test du projet).

Ce rapport ne signale donc **pas** des bugs, mais des **invariants load-bearing qui ne sont pas rendus explicites/vérifiés**. Pour un compilateur destiné à la prod, transformer chaque « invariant que tout le monde respecte par discipline » en « invariant dont la violation casse un test ou la compilation » est la meilleure assurance anti-régression. C'est cohérent avec la consigne « nos modifications doivent aider à prévenir/chasser plus facilement les bugs ».

---

## 1. `const_fold` / `int_eval` : sûreté conditionnée à un invariant non énoncé

### Le fait

`int_eval::try_eval` (utilisé par le check d'overflow de `var_decl` **et** par `const_fold`) évalue **tout en `i64` signé**, avec arithmétique `checked_*` :

```rust
ArithOp::Div if rhs != 0 => lhs.checked_div(rhs),     // division SIGNÉE
ArithOp::Mod if rhs != 0 => lhs.checked_rem(rhs),     // modulo  SIGNÉ
BitOp::Shr => … lhs.checked_shr(s),                   // décalage ARITHMÉTIQUE
```

Et `int_eval::limits::signed_range_of` ne couvre **que** `I8 | I16 | I32 | I64` ; pour tout autre type, `fits()` retourne `true` (aucune contrainte).

### Pourquoi c'est **sûr aujourd'hui**

`axle_hir::HirType` n'a **aucun scalaire entier non signé** : les seules primitives entières sont `I8, I16, I32, I64` (vérifié dans `ty/mod.rs`). La non-signature est une **propriété de flot** (analyse `index_signedness`, champ `known_nonneg`), pas un type. Donc :

- Tout `IntLiteral` est typé `iN` signé ⇒ la division/modulo/Shr signés de `try_eval` **sont** la sémantique correcte du type déclaré.
- `signed_range_of` couvrant exactement `I8..I64` est **complet** par construction.

→ **Pas de miscompile.** L'analyse initiale qui soupçonnait un fold `u64`/`u32` erroné a été **invalidée** : il n'existe pas de scalaire non signé à mal folder.

### Le risque latent

La sûreté repose entièrement sur l'invariant **« `HirType` n'a pas de scalaire non signé »**. Cet invariant est :
- **load-bearing** (toute la justification de `const_fold` en dépend),
- **non énoncé** dans `int_eval` (rien n'y mentionne « valable seulement parce que pas d'unsigned »),
- **non gardé** : le jour où quelqu'un ajoute `U32`/`U64` à `HirType` (feature plausible), `is_integer()` et `signed_range_of` ne se mettront pas à jour automatiquement, et `const_fold` deviendra **silencieusement faux** pour les unsigned à bit de poids fort set (Div/Mod/Shr signés ≠ non signés).

### Durcissement proposé (défensif, zéro changement de comportement)

1. **Énoncer l'invariant** en tête de `int_eval/mod.rs` et `limits.rs` :
   > « Valable tant que `HirType` n'a aucun scalaire entier non signé. La signature est une propriété de flot (`index_signedness`), pas un type ; tout `IntLiteral` est `iN` signé, donc `checked_div`/`checked_rem`/`checked_shr` signés sont la sémantique exacte. Si un scalaire non signé est ajouté, `apply_arith`/`apply_bit` doivent devenir signedness-aware. »

2. **Rendre l'invariant exécutable.** Remplacer le `_ => return None` de `signed_range_of` par un `match` **exhaustif** sur les primitives, de sorte qu'ajouter une variante entière à `HirType` casse la compilation de `signed_range_of` (et force le contributeur à décider de sa plage signée/non signée) au lieu de la laisser silencieusement retomber sur « aucune contrainte ». Idem pour `is_integer()` : matcher explicitement *toutes* les primitives (y compris non-entières → `false`) plutôt qu'un `matches!` sur la liste blanche, pour qu'une nouvelle primitive force une revue.

3. **Test de garde** : un test qui, pour chaque variante de `HirType::is_integer() == true`, vérifie que `signed_range_of` retourne `Some`. Si un jour `is_integer` inclut un type sans plage, le test pète.

> Effet : on ne change **rien** au comportement actuel, mais une future feature « unsigned » ne pourra plus introduire un miscompile silencieux dans le const-fold.

---

## 2. Promotion stack (`escape`) : sûreté couplée à la classification d'ownership

### Le fait

`escape::collector` décide qu'un `HeapAlloc` passé en argument **n'échappe pas** si le paramètre callee est `Borrowed`/`Mutable` (seuls les params `own` retiennent l'argument). Commentaire à l'appui (`collector.rs`) :

```rust
// Only mark args the callee keeps (an `own` param) — Borrowed / Mutable
// params can't outlive the call, so a `HeapAlloc` passed there is free to
// live on the caller's stack. An unknown target … conservatively keeps
// every arg.
```

C'est **correct et conservateur** : cibles inconnues (Constructor/Builtin/Vector/Lambda/Import) ⇒ tous les args marqués comme échappants ; lambdas non walkés ⇒ pire cas = arena au lieu de stack, « never a use-after-free ».

### Le risque latent

La sûreté de la promotion stack repose sur **la véracité de la classification `Borrowed`** : un param `Borrowed` ne doit **jamais** laisser le pointeur survivre à l'appel (ex. le stocker dans un champ persistant, le `spawn`, le retourner). C'est le **contrat de l'ownership-check**, qui tourne *avant* — mais `escape` *fait confiance* à ce contrat sans le revérifier.

Si l'ownership-check avait un trou laissant un callee `Borrowed` stocker son param dans un champ d'objet survivant à l'appel, alors `escape` stack-promouvrait à tort l'allocation du caller ⇒ **use-after-free**. Ce n'est pas un bug observé ; c'est une **dépendance inter-passe à fort enjeu**.

### Durcissement proposé

1. **Documenter la dépendance** explicitement dans `escape/mod.rs` :
   > « La sûreté de la promotion stack dépend de l'invariant garanti par `hir_checks::ownership` : un paramètre `Borrowed`/`Mutable` ne laisse pas son référent survivre à l'appel. `escape` ne revérifie pas cette propriété — elle la consomme. Tout assouplissement de l'ownership-check sur les params borrow doit être confronté à cette passe. »

2. **Test d'intégration croisé** (sans feature) : un fixture `.axle` où une fonction `Borrowed`-param tente de stocker son param dans un champ d'objet qui survit ⇒ doit être `result.is_failed` au niveau ownership (E05xx). Ce test verrouille le contrat *du point de vue d'escape*. (À ranger dans les tests de programmes défectueux attendus en échec — catégorie que le mandat demande explicitement de conserver/enrichir.)

3. **Assertion de débogage optionnelle** : en `#[cfg(debug_assertions)]`, après promotion, vérifier qu'aucun `StackAlloc` nouvellement promu n'apparaît dans une position d'échappement résiduelle (re-walk léger). Coût nul en release.

---

## 3. `drop_insertion` : l'aliasing conservateur mérite une assertion, pas seulement un commentaire

### Le fait

`drop_insertion` n'est **pas** une alias-analysis complète (le module-doc le dit). Pour les backings à propriétaire unique (`T[]`, buffers heap), un alias `let a = b` libérerait deux fois le même buffer ; c'est évité par `OriginMap` + `owned_origins` qui **réclame chaque allocation une seule fois** :

```text
OriginMap résout l'init de chaque binding vers son allocation d'origine ;
owned_origins.claim(origin) → exactement un free par backing ;
un alias ultérieur réutilise le cleanup existant.
```

`Shared<T>` est l'inverse : chaque alias est un slot de refcount distinct ⇒ chaque alias garde son `RefcountDec`.

### Le risque latent

Toute la correction « exactement un free par backing single-owner » repose sur la **complétude d'`OriginMap`** : si une nouvelle forme d'init (un nouvel `HirExprKind` produisant un backing) n'est pas reconnue par `OriginMap::build(.., OriginVariants::AllFour)`, alors :
- soit le binding n'est pas réclamé ⇒ **fuite** (moins grave),
- soit deux bindings pointant le même backing sont chacun réclamés ⇒ **double-free** (grave).

Aujourd'hui `OriginVariants::AllFour` couvre les 4 sortes d'alloc (Heap/Stack/Arena/Shared). Mais l'exhaustivité est portée par un enum `OriginVariants`, pas par le compilateur.

### Durcissement proposé

1. **Assertion debug d'unicité de free** : en `#[cfg(debug_assertions)]`, à la fin de `rewrite_function`, vérifier qu'aucun `origin` (HirNodeId d'allocation) n'apparaît dans **plus d'un** cleanup `DropArray`/`FreeArray`/`DropOwnedObject` émis pour la fonction. Un double-free deviendrait un panic de débogage **ici**, à l'endroit exact, au lieu d'un crash runtime opaque dans le binaire utilisateur.

2. **Exhaustivité d'`OriginMap`** : faire en sorte que le `match` interne d'`OriginMap::build` sur les kinds d'allocation soit exhaustif sans `_`, pour qu'un futur `HirExprKind::*Alloc` casse la compilation de la passe (et force une décision) plutôt que d'être silencieusement ignoré.

3. **Test de non-double-free** : fixture `.axle` avec aliasing single-owner (`let a = makeArray(); let b = a;`) vérifiant qu'un seul `free` est émis (snapshot `--emit=hir` ou compteur de cleanups). À ajouter à la suite de tests « code valide ».

---

## 4. `defer` / cleanup : le garde-fou « frame absente » est correct, le généraliser

### Le fait (bon exemple à imiter)

Le dispatcher de statements codegen, sur `HirStmtKind::Defer`, fait :

```rust
let Some(frame) = cg.state.scopes.defer_stack.last_mut() else {
    return Err(internal_err(msg::DEFER_WITHOUT_FRAME));   // échoue fort, jamais silencieux
};
```

C'est **exactement** la bonne défense : une discipline push/pop cassée ⇒ erreur explicite, pas un `defer` silencieusement perdu (= ressource fuitée / lock non relâché).

### Recommandation

Auditer les **autres** piles à discipline LIFO de `EmitState` (`cleanup_stack`, `finally_stack`, `owned_ffi_strings`, `loop_stack`) pour s'assurer qu'elles ont **toutes** un garde-fou équivalent en cas de `pop` sur pile vide / profondeur incohérente, plutôt qu'un `unwrap`/silence. Le `EmitState` étant l'épine dorsale de l'émission de cleanups mémoire, une incohérence de profondeur y est précisément le genre de bug qui produit un leak ou un double-unlock. (D'après le scan, il n'y a pas d'`unwrap` de production ; il s'agit de vérifier que les chemins d'erreur retournent un `internal_err` parlant et non un `Ok(())` silencieux.)

---

## 5. Synthèse & priorités

| # | Invariant load-bearing | Statut | Durcissement | Sévérité si violé |
|---|------------------------|--------|--------------|-------------------|
| 1 | pas de scalaire non signé ⇒ fold signé correct | sain, non gardé | `match` exhaustif `signed_range_of`/`is_integer` + test | miscompile |
| 2 | param `Borrowed` ne survit pas à l'appel | sain, non testé côté escape | doc + test croisé + assert debug | use-after-free |
| 3 | un free par backing single-owner | sain, conservateur | assert debug d'unicité + `OriginMap` exhaustif + test | double-free |
| 4 | discipline LIFO des piles de cleanup | partiellement gardé (`defer` ✅) | uniformiser les garde-fous | leak / double-unlock |

**Ordre conseillé** : 1 (isolé, pur défensif) → 3 (assert + test, fort enjeu) → 2 (test croisé) → 4 (revue ciblée d'`EmitState`).

**Aucune de ces actions ne change le comportement d'un programme valide.** Elles ajoutent des filets : un `match` qui force une décision à la compilation, des `debug_assert` qui transforment un crash runtime futur en panic de dev localisé, et des fixtures qui verrouillent les contrats inter-passes. C'est le sens littéral de « faire en sorte que les bugs ne surviennent pas » plutôt que de les corriger après coup.
