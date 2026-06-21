# Audit sûreté — `axle_sema::hir_passes::drop_insertion`

**Thématique :** insertion des cleanups de fin de portée (drops / decs / frees) ; anti-double-free et anti-fuite.
**Sévérité dominante :** S2 (un double-free latent S1 conditionné à une forme de programme non encore couverte par les samples ; plusieurs asymétries de garde S2/S3).
**Risque de régression des corrections proposées :** faible — chaque durcissement ne fait qu'ajouter une garde *manquante* sur un chemin déjà gardé ailleurs (collapse d'alias, skip `moved_out`/`explicit_freed`), strictement iso-sémantique sur le corpus actuel (tout `T[]` y est initialisé par `malloc`/`T[N]`, donc typé `HeapOwned` → chemin `DropArray` déjà correct).

Périmètre lu intégralement : `mod.rs`, `handle_stmt.rs`, `walker_ops.rs`, `emit_dec.rs`, `collectors.rs`, `returns_fresh.rs`, `terminates.rs`. Croisé avec `escape/origin.rs`, `refcount_balance.rs`, `hir_analyses/alloc_routing/strategy.rs`, `hir_builder/expr/mem/{allocation,collections}.rs`, `hir_builder/stmt/var_decl.rs` (`promote_array_size`), `ty/peel.rs`, `pipeline/checks_run.rs` (ordre des passes).

---

## Modèle de typage des tableaux (clé de lecture)

Trois types portent un buffer tableau, et **chacun emprunte un chemin de cleanup différent**, ce qui est la source des asymétries ci-dessous :

- `T[N]` constant petit/primitif/fill pur → `HirType::Array{Static}` + `ArrayInit` → pile, **pas de free**.
- `malloc<T>(n)` et `T[N](v)` non-promus → `HirType::HeapOwned<T>` (cf. `allocation.rs:332`, `collections.rs:140`) → chemin **`DropArray`** (`register_owned_object_cleanup`, `handle_stmt.rs:239`). C'est le chemin que tous les samples exercent.
- `let a : T[] = <init>` où `init` n'est **ni** `Array{Static}` **ni** `HeapOwned` → `promote_array_size` (`var_decl.rs:222`) **laisse `Array{Dynamic}`** → chemin **`FreeArray`** (`handle_stmt.rs:174`, `emit_dec.rs:89`). Atteignable quand l'init est un appel `f() : T[]` ou un alias d'un local déjà `T[]`.

Le chemin `FreeArray` est donc **réellement atteignable mais non couvert par le corpus** : c'est là que se concentrent les défauts.

---

## Findings

### 1. (S2→S1 latent) Le chemin `FreeArray` ne collapse pas l'alias de déclaration → double-free sur `let a : T[] = b`

**Le fait.** Dans `handle_variable_decl` (branche shared-like / heap-array), le collapse d'alias pour un `T[]` ne consulte **que** `OriginMap` :

```rust
// handle_stmt.rs:181-198
let collapse_eligible = is_heap_array(&decl.ty);
let origin = if collapse_eligible {
    decl.init.as_ref().and_then(|init| self.origins.resolve(init))
} else { None };
let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
if !is_alias {
    if let Some(o) = origin { self.owned_origins.insert(o); }
    if is_heap_array(&decl.ty) { self.owned_array_locals.insert(decl.local); }
    self.register_cleanup(decl.local);
}
```

Or `OriginMap` ne reconnaît comme origine que `HeapAlloc`/`StackAlloc`/`ArenaAlloc`/`SharedAlloc` (`escape/origin.rs:92-108`). Un local `Array{Dynamic}` provient d'un **appel** `f() : T[]` (un `Call`, jamais une origine) ou d'un alias. `origins.resolve(Local(b))` renvoie donc `None` pour `a` **et** pour `b` :

```
fn make() : i32[] { ... return malloc<i32>(n) widened ... }
let b : i32[] = make();   // Array{Dynamic} → FreeArray regist
let a : i32[] = b;        // Array{Dynamic}, origin = resolve(Local(b)) = None
                          // → is_alias = false → FreeArray registré AUSSI
```

Deux `HirStmtKind::FreeArray` sont émis sur le **même buffer** → double-free (SIGSEGV/abort). C'est exactement le bug que `array_local_aliased_one_free.axle` est censé prévenir — mais ce sample passe par `HeapOwned`/`DropArray` (où l'alias n'est pas reconnu par `classify_array_buffer_init`, qui renvoie `None`, donc `b` n'est jamais enregistré). Le chemin `FreeArray` n'a, lui, **aucun** sample, et l'auto-défense `owned_array_locals` n'est consultée que par la *réaffectation* (`drop_realiased_array_cleanup`), **pas** par la déclaration.

**Pourquoi c'est un risque.** Double-free = la pire corruption mémoire ; ici elle est silencieuse (aucun diagnostic), conditionnée à une fonction renvoyant `T[]`. Le commentaire de `handle_stmt.rs:78-88` reconnaît explicitement que `OriginMap` est aveugle aux buffers tableau et que « `owned_array_locals` is the registry to consult » — mais cette leçon n'a été appliquée qu'à la réaffectation, pas à l'alias de déclaration.

**Correction proposée (iso-sémantique).** Aligner l'alias de déclaration sur la réaffectation : pour un `T[]`, peeler la RHS vers un local (`peel_to_local`, déjà présent dans `handle_stmt.rs:408`) et, si ce local est dans `owned_array_locals`, ne pas réenregistrer :

```rust
let is_alias = if is_heap_array(&decl.ty) {
    decl.init.as_ref().and_then(peel_to_local)
        .is_some_and(|src| self.owned_array_locals.contains(&src))
} else {
    matches!(origin, Some(o) if self.owned_origins.contains(&o))
};
```

Sur le corpus actuel (tous `T[]` → `HeapOwned`), aucun local n'atteint cette branche en `Array{Dynamic}`, donc zéro changement observable ; le durcissement ne s'active que sur la forme aujourd'hui non testée. Ajouter un sample `compile_pass` `fn make() : i32[]` + `let a = make(); let b = a;` (exit prouvant un free unique) pour fermer le trou.

**Sévérité : S2** (S1 dès qu'une fonction renvoyant `T[]` est écrite).

---

### 2. (S2) Le chemin `FreeArray` ignore `moved_out` et `explicit_freed` → double-free sur `let a : T[] = make(); free(a)` ou passage `own`

**Le fait.** La branche shared-like/heap-array (`handle_stmt.rs:172-199`) enregistre **inconditionnellement** un `FreeArray` pour un `Array{Dynamic}`, sans consulter `self.moved_out` ni `self.explicit_freed`. Comparer avec le chemin `DropArray` jumeau, qui les vérifie tous deux (`handle_stmt.rs:245-247`) :

```rust
let skip = is_alias
    || self.moved_out.contains(&decl.local)
    || self.explicit_freed.contains(&decl.local);
```

Conséquence pour un `T[]` resté `Array{Dynamic}` :

```
let a : i32[] = make();
free(a);            // explicit_freed → mais FreeArray reste enregistré → double-free
// ou
consume(a);         // own param → moved_out → FreeArray reste → double-free
```

`collect_explicit_freed`/`collect_moved_out` calculent pourtant déjà ces ensembles ; ils sont simplement non consultés sur ce chemin.

**Pourquoi c'est un risque.** Même classe que le finding 1 (double-free silencieux). L'asymétrie entre les deux chemins tableau (`DropArray` gardé, `FreeArray` non) est précisément le genre de divergence qui survit aux samples parce que seul le chemin gardé est testé.

**Correction proposée (iso-sémantique).** Factoriser le skip commun aux deux chemins. Pour la branche `FreeArray`, appliquer le même garde avant `register_cleanup` :

```rust
let skip = is_alias
    || self.moved_out.contains(&decl.local)
    || self.explicit_freed.contains(&decl.local);
if !skip { ... self.register_cleanup(decl.local); }
```

(Note : pour `HeapShared`/`HeapWeak`/`Nullable<Shared>` le skip `moved_out`/`explicit_freed` ne doit **pas** s'appliquer — un `Shared` passé en `own` reçoit un inc à la frontière, son dec de portée est correct ; `free()` n'est pas légal sur un `Shared`. Ne garder le skip que pour `is_heap_array(&decl.ty)`.) Iso-sémantique sur le corpus (aucun `T[]` n'y reste `Array{Dynamic}`).

**Sévérité : S2.**

---

### 3. (S2) `register_owned_object_cleanup` (try_unwrap) skip `moved_out` mais pas `explicit_freed`

**Le fait.** La recovery `Shared::try_unwrap` (`Nullable<HeapOwned<T>>`) n'est skippée que sur `moved_out` :

```rust
// handle_stmt.rs:220-230
if recovered {
    if !self.moved_out.contains(&decl.local) {
        self.register_cleanup(decl.local);
    }
    ...
}
```

Le chemin buffer juste en dessous (`handle_stmt.rs:245`) skip pourtant `moved_out` **et** `explicit_freed`. Si `free(recovered)` est exprimable sur un `Nullable<HeapOwned>`, on obtient `DropOwnedObject` + `Free` sur le même pointeur → double-free.

**Pourquoi c'est un risque.** Dépend de la légalité de `free()` sur une recovery `try_unwrap`. Si sema l'autorise (ou l'autorisera), c'est un double-free ; sinon, c'est une garde manquante qui rend le chemin fragile à une évolution de sema.

**Correction proposée (iso-sémantique).** Ajouter le skip symétrique :

```rust
if recovered {
    if !self.moved_out.contains(&decl.local)
        && !self.explicit_freed.contains(&decl.local) {
        self.register_cleanup(decl.local);
    }
    ...
}
```

Si `free()` est illégal sur cette forme, `explicit_freed` ne contiendra jamais ce local et le changement est un no-op strict. À confirmer côté sema (un sample `compile_fail` figeant l'illégalité serait préférable au garde défensif).

**Sévérité : S2** (S3 si `free` est prouvé impossible sur cette forme).

---

### 4. (S3) Collapse d'alias par projection `Field`/`Index` → fuite (sur-collapse), pas double-free

**Le fait.** `OriginMap::resolve` peele `Field`/`SafeField`/`Index`/`Deref` (`origin.rs:104-106`). Pour le chemin `DropArray`, `let a = obj.buf` (un champ) voit `origins.resolve` remonter jusqu'à l'allocation **de `obj`**. Si l'allocation de `obj` est déjà dans `owned_origins`, `a` est marqué alias et **non enregistré** :

```rust
// handle_stmt.rs:243-244
let origin = decl.init.as_ref().and_then(|init| self.origins.resolve(init));
let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
```

`a` n'aliase pourtant pas tout `obj` mais un de ses champs. Résultat : `a` n'est pas libéré → fuite (memory-safe). Dans la pratique, `classify_array_buffer_init` exige que l'init soit `ArrayRepeat`/`MallocArray` (jamais un `Field`), donc cette branche n'est atteinte que si l'init *est* une alloc tableau directe — le sur-collapse par champ est donc largement inerte ici, mais le `resolve` permissif reste un piège pour une future extension.

**Pourquoi c'est un risque.** Pas une corruption — une fuite, et seulement si la garde `classify_array_buffer_init` cessait d'exiger une alloc directe. À documenter comme tel ; le `peel_to_local` (qui ne peele que `Cast`/`Local`) est l'outil correct pour reconnaître un alias *de buffer* sans confondre projection et identité.

**Correction proposée (iso-sémantique).** Remplacer, dans les deux chemins tableau, le test d'alias basé sur `OriginMap::resolve` par `peel_to_local` + `owned_array_locals` (cf. finding 1). Cela aligne l'aliasing tableau sur une seule notion (« même local backing »), supprime le sur-collapse par champ, et élimine simultanément le faux-négatif du finding 1. Le `owned_origins`/`OriginMap` ne sert alors plus que les vrais alloc-objets (`HeapShared`), ce qui clarifie l'invariant.

**Sévérité : S3.**

---

### 5. (S3) `drop_realiased_array_cleanup` / `drop_realiased_enum_cleanup` ne couvrent que l'assignation en position statement

**Le fait.** La défuse de réaffectation n'est appelée que pour `HirStmtKind::Expression(Assign)` (`handle_stmt.rs:388-391`). Une réaffectation `a = c` enfouie dans une expression composée (`(a = c) + …`, un `a = c` dans un argument, un bras de bloc-valeur) n'est pas vue : `a` et `c` restent tous deux enregistrés → double-free potentiel sur le buffer partagé.

**Pourquoi c'est un risque.** L'assignation-expression imbriquée sur des buffers `T[]`/enum-owning est rare mais exprimable ; le double-free serait silencieux. À noter aussi : `stamp_throwing_calls` et `drop_realiased_*` sont appelés sur le statement top-level, mais la descente dans les blocs-valeurs (`rewrite_value_blocks_in_stmt`, `mod.rs:381`) ne repasse pas par cette défuse.

**Correction proposée (iso-sémantique).** Soit déplacer la détection d'aliasing-réaffectation dans un mini-visiteur qui scanne toutes les `Assign` (pas seulement la racine) du statement, soit — plus simple et suffisant — documenter explicitement la restriction « assignation top-level uniquement » et ajouter un `compile_fail`/`pending_features` figeant qu'une réaffectation tableau en sous-expression n'est pas (encore) supportée, pour que la limite soit un contrat et non un trou. Aucun changement de comportement sur le corpus.

**Sévérité : S3.**

---

### 6. (S4) Logique `owned_origins`/`is_alias` morte dans `register_owned_object_cleanup`

**Le fait.** Dans le chemin `DropArray` (`handle_stmt.rs:239-255`), `classify_array_buffer_init(init)` renvoie `Some` **uniquement** pour un init `ArrayRepeat`/`MallocArray` (`strategy.rs:51-72`). Or pour ces inits, `origins.resolve(init)` renvoie toujours `None` (ce ne sont pas des nœuds d'alloc reconnus). Donc `origin` y est toujours `None`, `is_alias` toujours `false`, et `self.owned_origins.insert(o)` jamais exécuté. Tout le bloc origin/owned_origins de cette branche est inerte.

**Pourquoi c'est un risque.** Dette/confusion : un lecteur croit l'alias tableau couvert ici alors que la vraie défuse vit ailleurs (`peel_to_local`, finding 1/4). Du code mort « anti-double-free » donne une fausse assurance.

**Correction proposée (iso-sémantique).** Supprimer le calcul `origin`/`is_alias`/`owned_origins.insert` de cette branche (l'alias y est intrinsèquement impossible) et ne garder que `moved_out`/`explicit_freed` + l'enregistrement via `owned_array_locals`. Couplé au finding 1/4, cela unifie l'aliasing tableau sur `owned_array_locals` seul.

**Sévérité : S4.**

---

### 7. (S4) `register_cleanup` sur scope vide : diagnostic interne plutôt qu'erreur masquée — sain, mais perte de cleanup silencieuse

**Le fait.** `register_cleanup` (`handle_stmt.rs:23-30`) et le `pop` de `finalize_block_tail` (`walker_ops.rs:139-148`) poussent un `drop_insertion_scope_imbalance` quand la pile de scopes a dérivé. C'est conforme à CONV-021/023 (pas de panic, erreur en donnée). Bien. Mais sur ce chemin, le binding **n'est pas enregistré** → sa ressource fuit. Le diagnostic est interne (« unreachable in sema-clean compilation ») ; il signale le problème mais ne le récupère pas.

**Pourquoi c'est un risque.** Acceptable (defensive, jamais atteint sur entrée valide). Aucune action requise sinon confirmer par test que `register_cleanup` sur pile vide produit bien l'erreur et pas un panic d'index — voir lacune de tests ci-dessous.

**Sévérité : S4.**

---

## Axes audités jugés SAINS (à ne pas « corriger »)

- **`Shared` ↔ `drop_insertion` :** chaque alias `Shared` garde son dec (pas de collapse), équilibré par les inc de `refcount_balance` (ordre garanti : `RefcountBalance` requires `Ownership`, `DropInsertion` requires `RefcountBalance`, `checks_run.rs:104-119`). La réaffectation `q = p` émet `inc(p); dec(q_old)` au site, inc avant dec (self-assign sûr). Cohérent, pas de double-compte.
- **Hoist POD au `Return` et au tail de bloc :** le temp hoisté est `is_returnable_pod` (scalaire), ne possède jamais de mémoire, n'est inscrit dans aucun scope → jamais libéré deux fois ; les bindings owning sont libérés après matérialisation. Miroir `Return`/tail correct (`handle_stmt.rs:300-307`, `walker_ops.rs:177-206`).
- **`emit_loop_exit_decs` / `walk_loop_body` :** le `floor` est pris avant le push du scope du corps, donc `decs_to_emit(floor, …)` couvre exactement les scopes internes à la boucle ; `Break`/`Continue` comme dernier statement marquent `ends_on_terminator` (via `terminates::stmt_exits`) donc pas de dec fall-through redondant. Pas de double-dec sur sortie de boucle.
- **`stamp_throwing_calls` / unwind :** le timing hoist vs fall-through (`finalize_block_tail:123-151`) évite de re-libérer un local déjà dropé par le fall-through ; sur-collection de node-ids documentée comme fuite au pire, jamais double-free.
- **`mk_dec_stmt` :** dispatch exhaustif par type (`DropEnumPayload`/`DropArray`/`StackDtor`/`FreeArray`/`DropOwnedObject`/`WeakDec`/`RefcountDec`) ; `local_ty` manquant → diagnostic typé + `HirStmtKind::Error`, jamais panic. `debug_assert!` (CONV-023 compatible : harnais debug-only) pin l'invariant stack-dtor ≠ array.
- **Conventions :** docs `//!` présentes et précises sur tous les modules ; pas de `unwrap`/`panic`/`todo` en prod ; `..Default::default()` utilisé pour `HirLocal` (`walker_ops.rs:268-273`) et dans les tests pour `HirFunction` (CONV-026) ; `Span::dummy()` confiné aux tests. Tailles : `handle_stmt.rs` 414 l. et `mod.rs` ~400 l. prod (le reste = `#[cfg(test)]`) — sous le cap 450.

## Lacunes de tests (CONV-032/033)

- **Aucun test du chemin `FreeArray`** (`Array{Dynamic}`) : ni alias de déclaration, ni `moved_out`, ni `explicit_freed`. C'est précisément le chemin où vivent les findings 1–2. Ajouter `compile_pass` `fn make():T[]` + `let b=make(); let a=b;` (free unique) et `let a=make(); free(a);` (pas de double-free).
- Pas de test du double-free réaffectation `a=c` au **niveau drop_insertion** (le seul garde-fou est le sample e2e `array_realias_no_double_free.axle`). Un test unité comptant les `FreeArray`/`DropArray` après réaffectation manque.
- Pas de test du `drop_insertion_scope_imbalance` (finding 7) ni de `cleanup_local_type_missing` : les chemins d'erreur défensifs ne sont jamais exercés (CONV-033 exige ≥1 cas d'erreur par unité).
- Pas de test du skip `try_unwrap` + `explicit_freed` (finding 3).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Classe | Sévérité |
|---|---------|---------------|--------|----------|
| 1 | `FreeArray` : alias de déclaration `let a:T[]=b` non collapsé (OriginMap aveugle aux buffers) → double-free | `handle_stmt.rs:181-198` | sûreté mémoire | **S2** (S1 latent) |
| 2 | `FreeArray` : `moved_out`/`explicit_freed` non consultés → double-free sur `free(a)` / passage `own` | `handle_stmt.rs:172-199` | sûreté mémoire | **S2** |
| 3 | `try_unwrap` recovery : skip `moved_out` mais pas `explicit_freed` → double-free conditionnel | `handle_stmt.rs:220-230` | sûreté mémoire | **S2** |
| 4 | `OriginMap::resolve` peele `Field`/`Index` → sur-collapse → fuite (chemin tableau) | `handle_stmt.rs:243-244` + `origin.rs:104` | fuite | S3 |
| 5 | Défuse réaffectation limitée à l'`Assign` en position statement top-level | `handle_stmt.rs:388-391` | sûreté mémoire (rare) | S3 |
| 6 | Logique `owned_origins`/`is_alias` morte dans le chemin `DropArray` | `handle_stmt.rs:239-255` | dette/confusion | S4 |
| 7 | Perte de cleanup silencieuse sur scope-imbalance (diagnostic OK, pas de récup) | `handle_stmt.rs:23-30` | défensif | S4 |
| — | Chemin `FreeArray` + chemins d'erreur non testés | `tests` | couverture | S3 |

**Recommandation transverse.** Unifier l'aliasing tableau sur **une** notion — `peel_to_local` + `owned_array_locals` — partagée par la déclaration et la réaffectation, et y attacher le triplet de skips (`alias`, `moved_out`, `explicit_freed`) en un seul helper (`fn array_buffer_skip(&self, decl) -> bool`). Cela ferme findings 1, 2, 4, 6 d'un coup, supprime la dépendance fragile à `OriginMap` pour les buffers (qui ne les voit pas), et rend les deux chemins tableau symétriques par construction — strictement iso-sémantique sur le corpus actuel.
