# Audit — `axle_sema::hir_passes::auto_vectorize`

**Thématique :** auto-vectorisation des boucles affines élément-par-élément (légalité de la transformation, dépendances portées par la boucle, garde de bornes, hints `@vectorize`, faits stampés vs re-dérivés).

**Sévérité dominante :** S1 (une régression de sûreté mémoire : la garde de bornes runtime du store scalaire est supprimée par le store vectoriel).

**Risque de régression des corrections proposées :** faible à modéré. Le finding S1 demande une condition de légalité supplémentaire (ne pas tirer si le store original était `Checked` contre une borne plus petite que le trip count) — purement restrictif, il *réduit* le périmètre de la passe sans changer la sémantique des boucles déjà vectorisées dont le buffer est prouvé assez grand. Les autres findings sont des durcissements iso-sémantiques (tests, doc, lisibilité).

Périmètre lu intégralement :
- `crates/axle_sema/src/hir_passes/auto_vectorize/mod.rs` (classification + légalité)
- `crates/axle_sema/src/hir_passes/auto_vectorize/emit.rs` (construction HIR du rewrite)

Contexte croisé vérifié : `pipeline.rs` (placement de passe), `hir_builder/pipeline/orchestrate.rs` (ordre `run_post_check` → `run_analyses`), `hir_analyses/mod.rs` (re-stamp post-rewrite), `hir_builder/bounds/mod.rs` (politique `Checked`/`Elided`), `hir_builder/stmt/var_decl.rs` (`static_buf_count`, `promote_array_size`), `codegen/.../mem/index/gep.rs` (émission de la garde), `codegen/.../vector_builtins/memory.rs` (load/store vectoriel `Elided`).

---

## Findings

### 1. La garde de bornes runtime du store scalaire est supprimée par le store vectoriel — débordement de tas possible

**Le fait.**
La passe ne tire que sur un destinataire *pointer-like* (`mod.rs:183`) :

```rust
// mod.rs:182-186
let dst = receiver.as_ref();
if !dst.ty.is_pointer_like() {
    return None;
}
```

`is_pointer_like()` (`axle_hir/src/ty/classify.rs:210`) vaut `true` pour `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>`. Or `let d : i32[] = malloc<i32>(N)` avec N littéral devient, après `promote_array_size` (`var_decl.rs:238-239`), un local de type **`HeapOwned<i32>` portant `static_buf_count = N`**. Pour un tel local, le store scalaire `d[i] = …` reçoit la politique de bornes par défaut `Checked` et, côté codegen, émet bien une garde runtime contre `N` :

```rust
// codegen .../mem/index/gep.rs:156-166
if matches!(check, axle_hir::BoundsCheckPolicy::Checked) {
    let const_len = direct_array.and_then(...).or(static_buf_count);
    if let Some(n) = const_len {
        emit_bounds_trap(cg, idx_val, cg.context.i64_type().const_int(n, false))?;
    } else if receiver.ty.is_dynamic_array() { ... }
}
```

La passe remplace ce store scalaire par un `VectorBuiltin::Store` (`emit.rs:180-185`). Côté codegen, `lower_store` (`vector_builtins/memory.rs:71-79`) appelle `compute_index_gep` avec **`BoundsCheckPolicy::Elided`** codé en dur — aucune garde n'est émise.

Le docstring du module (`mod.rs:18-23`) justifie la sûreté uniquement par :

> « The vector loads never read past the scalar loop's own range (`[lo, n_vec) ⊆ [lo, hi)`), so a buffer large enough for the scalar loop is large enough here. »

Cet argument prouve que le rewrite n'accède pas à des index *que la boucle scalaire n'aurait pas touchés*. Il ne prouve **pas** que `hi ≤ len(d)` : c'est précisément l'hypothèse que la garde de bornes runtime existe pour défendre.

Scénario reproductible :

```
let d = malloc<i32>(8);          // HeapOwned<i32>, static_buf_count = 8
for (i of 0..m) { d[i] = d[i] + 1; }   // m runtime, pure-bound
```

`m` est une borne pure (`Local`/`Param`) → trip count runtime → `is_profitable_trip` renvoie `true` (`mod.rs:227-229`). Le corps `d[i] = d[i] + 1` est un même-index, RHS vectorisable → la passe tire. Comportements :
- **Scalaire (sans la passe) :** la garde `icmp uge i, 8 → axle_panic_oob` trappe proprement à `i = 8` si `m > 8`. Comportement défini : abort nommé.
- **Vectorisé :** le `VectorStore` à `iv` est `Elided` → écriture `<4 x i32>` non gardée au-delà du buffer de 8 éléments → corruption de tas silencieuse (UB).

**Pourquoi c'est un risque ou un bug.**
C'est une régression de sûreté mémoire **et** un changement de comportement observable : un programme dont la sémantique définie était « trap propre `axle_panic_oob` » devient « débordement de tas silencieux ». La contrainte d'audit (iso-sémantique, aucun changement observable) est violée par la passe elle-même. C'est la pire dérive possible dans un compilateur : une corruption mémoire sans diagnostic. Le cas dynamique `T[]` (runtime length) est, lui, hors périmètre de la passe (la garde `is_pointer_like` exclut `Array{Dynamic}`), mais le cas `static_buf_count` (`malloc<T>(N)` const) est en plein dedans et est gardé en scalaire.

**Correction/durcissement proposé (iso-sémantique).**
Ajouter une condition de légalité dans `analyze` : ne tirer que lorsque le rewrite ne supprime aucune garde de bornes que le store scalaire aurait émise contre une borne *plus petite que le trip count*. Concrètement, deux options iso-sémantiques :

1. **Conservatrice et simple** — n'autoriser la vectorisation du store que si le buffer destination est prouvé assez grand pour `hi`, c.-à-d. quand `dst` n'a pas de `static_buf_count` borné OU quand la borne `hi` est prouvée ≤ `static_buf_count` (réutiliser le verdict `bounds::run` déjà disponible : si la politique calculée pour `d[hi-1]`/`d[i]` est `Elided`, le store scalaire n'aurait posé aucune garde → vectoriser ne supprime rien). Si la politique est `Checked` et que `len` n'est pas prouvé ≥ `hi`, **laisser la boucle scalaire**.
2. **Préserver la garde** — émettre, en tête de boucle vectorielle, une garde unique `axle_panic_oob` sur `n_vec - 1` (et sur le dernier index du tail), de sorte que le rewrite trappe exactement quand le scalaire aurait trappé. Plus complexe, conserve le bénéfice perf sur les buffers gros.

La voie 1 est la plus sûre pour une consolidation : elle est purement restrictive et n'altère aucune boucle déjà légalement vectorisée. Le `static_buf_count` du local `dst` est lisible dès `analyze` (via `self.locals` ou le champ `HirLocal`), et le trip count constant est déjà calculé par `is_profitable_trip`. Pour le trip count *runtime* sur un buffer `static_buf_count`, voie 1 ⇒ laisser scalaire (on ne peut pas prouver `m ≤ N`).

Mettre à jour le docstring `mod.rs:18-23` : l'argument de sûreté doit explicitement énoncer la nouvelle précondition `hi ≤ len(dst)` (ou « politique de bornes scalaire prouvée `Elided` ») et non plus seulement `[lo, n_vec) ⊆ [lo, hi)`.

**Sévérité : S1.**

---

### 2. Le store vectoriel hérite d'une politique de bornes codée en dur côté codegen — le fait n'est pas stampé par sema (CONV-001)

**Le fait.**
La décision « ce store n'a pas de garde de bornes » est prise **dans codegen**, en dur :

```rust
// codegen .../vector_builtins/memory.rs:71-79
let gep = crate::hir_codegen::mem::compute_index_gep(
    cg, buf, idx,
    IndexSignedness::default(),
    axle_hir::BoundsCheckPolicy::Elided,   // ← décision de shape prise par codegen
    ...);
```

Le `VectorBuiltin::{Load,Store}` n'a pas de champ `idx_signedness` / `check` stampé, contrairement au `HirIndexExpr` scalaire (`payloads.rs:139-147`) qui porte `idx_signedness` *et* `check` décidés par `hir_analyses::index_signedness`. Le builtin vectoriel court-circuite ce contrat : codegen choisit `Elided` + `IndexSignedness::default()` sans qu'une passe sema l'ait stampé.

**Pourquoi c'est un risque ou un bug.**
C'est exactement le canal de dérive que CONV-001 interdit : codegen prend une décision de légalité (« pas de garde ») que sema seule devrait pouvoir prendre. Tant que la décision est « toujours `Elided` », c'est cohérent avec l'intention « le builtin SIMD est explicitement non gardé » — mais cela rend **impossible** la correction du finding 1 par la voie 2 (préserver la garde) sans toucher codegen, et masque le fait que la sûreté du store dépend d'un invariant (`[lo,n_vec) ⊆ [lo,hi)` *et* `hi ≤ len`) que sema n'a pas vérifié. Le `IndexSignedness::default()` (Signed → `sext`) est sans conséquence de correction ici (l'iv est non négatif, `sext`/`zext` coïncident), mais il signale que le builtin ne lit aucun fait stampé.

**Correction/durcissement proposé (iso-sémantique).**
À court terme (consolidation), documenter explicitement dans le `//!` de `vector_builtins/memory.rs` que l'absence de garde est un *invariant du contrat builtin garanti par la passe sema émettrice* (`auto_vectorize` ne tire que sur un accès prouvé in-bounds), et lier ce commentaire à la précondition durcie du finding 1. Aucune modification de comportement. À moyen terme (hors iso-sémantique strict, à noter pour la roadmap, pas à appliquer ici) : porter un `BoundsCheckPolicy` sur le payload `VectorBuiltin` stampé par sema, pour que codegen lise le champ au lieu de coder `Elided` en dur.

**Sévérité : S2** (violation du contrat de couche / canal de dérive ; pas de miscompile tant que le finding 1 n'est pas corrigé par la voie 2).

---

### 3. `emit.rs` n'a aucun test unitaire — toute la construction HIR du rewrite n'est couverte que par 2 samples end-to-end

**Le fait.**
`emit.rs` contient `build_vec`, `build_n_vec`, `emit_vector_main`, `emit_scalar_tail`, `fresh_local`, `splat`, `vector_call`, `arith`, `assign_local`, `local_ref`, `int_lit` — soit toute la moitié « constructeur » de la passe — et **zéro `#[test]`** (vérifié : `grep -c '#\[test\]' emit.rs == 0`). La couverture provient uniquement de `tests/samples/compile_pass/simd/auto_vectorize_elementwise.axle` et `control_flow/vectorize_for_of.axle`. Le module `mod.rs` est bien testé (classification : `is_profitable_trip`, `is_pure_bound`, `single_index_assign`…), mais la légalité fine de `build_vec` (rejet d'un index décalé `s[i-1]`, d'un index étranger `s[j]`, de l'induction utilisée comme valeur, d'un type d'élément source ≠ destination, exclusion de `Div`) n'a aucun test direct.

**Pourquoi c'est un risque ou un bug.**
CONV-032/033 exigent happy path + au moins un cas d'erreur par unité. Ici les *cas d'erreur* sont précisément les conditions de légalité dont dépend la sûreté de la vectorisation (rejet de la dépendance portée). Une régression silencieuse de `build_vec` — par ex. un futur `ArithOp::Div` ajouté au `matches!` de `emit.rs:75-76`, ou un relâchement de la vérification `src_elem != &ctx.elem_ty` (`emit.rs:40-43`) — ne casserait aucun test unitaire et ne serait attrapée que si un sample exerce pile ce shape. `fresh_local` (la logique « one past max », critique pour ne pas aliaser un `LocalId` existant, `emit.rs:273-287`) n'a aucun test alors que son commentaire la déclare safety-critical.

**Correction/durcissement proposé (iso-sémantique).**
Ajouter un module `#[cfg(test)]` à `emit.rs` couvrant au minimum :
- `build_vec` rejette : index décalé (`s[i-1]`), index étranger (`s[j]`), induction comme valeur (`d[i] = i`), élément source ≠ destination, `Div` ;
- `build_vec` accepte : same-index load, splat scalaire invariant, `Add`/`Sub`/`Mul` imbriqués ;
- `fresh_local` : renvoie `max(id)+1` sur un `locals` non trié et avec trous (le cœur du commentaire `emit.rs:264-272`), et `None` sur saturation `u32` (mockable en injectant un `HirLocal { id: LocalId::new(u32::MAX) }`) ;
- `build_n_vec` : forme attendue de l'expression pour inclusive vs exclusive.

Ces tests sont purement additifs.

**Sévérité : S3** (dette de test sur une zone de sûreté).

---

### 4. `is_profitable_trip` ne re-vérifie pas que `lo ≥ 0` alors que `build_n_vec` suppose un span non négatif

**Le fait.**
`is_profitable_trip` (`mod.rs:226-245`) calcule `count = hi - lo` (+1 si inclusive) et rejette un span négatif (`hi < lo`) ou un overflow. Mais pour un trip count **runtime** (au moins une borne non littérale), il renvoie inconditionnellement `true` (`mod.rs:227-229`). `build_n_vec` (`emit.rs:241-256`) calcule alors :

```
count  = hi - lo (+1 si inclusive)
chunks = count / width          // ArithOp::Div signé
n_vec  = lo + (chunks * width)
```

Si à l'exécution `hi < lo` (span négatif, boucle dégénérée vide), `count` est négatif, `chunks = count / width` est négatif (division signée, troncature vers zéro), et `n_vec = lo + négatif < lo`. La condition de boucle vectorielle `iv < n_vec` part de `iv = lo > n_vec` → la boucle vectorielle ne tourne pas (correct). Le tail `for i of n_vec..hi` a `n_vec < lo` et `hi < lo` ; selon le signe relatif `n_vec` vs `hi`, le range peut être vide ou non.

**Pourquoi c'est un risque ou un bug.**
Pour une boucle scalaire `for i of lo..hi` dégénérée (`hi < lo` à l'exécution), la sémantique d'origine est « 0 itération ». Il faut que le rewrite préserve « 0 itération ». La boucle vectorielle est bien neutralisée (`iv = lo`, `n_vec ≤ lo`). Le tail `n_vec..hi` : comme `n_vec = lo + (négatif)` et `count = hi - lo` (négatif), `n_vec = lo + ((hi-lo)/w)*w`. Pour `w > 0` et `hi-lo` négatif petit en magnitude (`|hi-lo| < w`), `(hi-lo)/w == 0` (troncature) ⇒ `n_vec = lo`, donc tail `= lo..hi` avec `hi < lo` ⇒ vide. **Iso-sémantique dans ce sous-cas.** Pour `|hi-lo| ≥ w`, `n_vec < lo` et le tail `n_vec..hi` reste un range `bas..plus_bas` ⇒ vide aussi. Donc le résultat *est* iso-sémantique, mais cette préservation repose sur une analyse de cas non triviale, **non documentée et non testée**, sur du code généré qui exécute une division signée sur un `count` potentiellement négatif. C'est un bug latent : un futur changement de `build_n_vec` (par ex. passer `count` en non signé pour une optimisation, ou changer l'ordre `lo + aligned`) casserait silencieusement le cas dégénéré runtime.

**Correction/durcissement proposé (iso-sémantique).**
Documenter explicitement, dans le `//!` de `mod.rs` ou au-dessus de `build_n_vec`, l'invariant « pour un span runtime négatif, la boucle vectorielle est neutralisée par `iv < n_vec` (faux dès la première itération) et le tail reste vide car `n_vec ≤ lo` quand `hi < lo` ». Ajouter un sample end-to-end `vectorize_degenerate_runtime_range.axle` exerçant `for (i of m..0)` avec `m` runtime positif sur un buffer vectorisable, `EXPECTED_EXIT` prouvant 0 itération. Aucune modification de la génération.

**Sévérité : S3** (bug latent / invariant non gardé non documenté).

---

### 5. `mod.rs` dépasse 450 lignes de production seulement grâce au bloc de tests — RAS, mais à surveiller

**Le fait.**
`mod.rs` fait 441 lignes au total, dont ~150 de tests (`mod tests` à partir de `mod.rs:290`). Le code de production (~150 lignes) reste largement sous le plafond CONV-017. `emit.rs` fait 358 lignes, sous le plafond. La séparation classifier (`mod.rs`) / constructeur (`emit.rs`) suit bien la taxonomie « légalité vs construction ».

**Pourquoi c'est un risque ou un bug.**
Aucun. C'est sain. Je le note pour calibrer : la structure du dossier est correcte, ne pas « splitter pour splitter ».

**Correction/durcissement proposé (iso-sémantique).**
Aucune. À conserver tel quel.

**Sévérité : S4** (info — point sain).

---

### 6. Le contrat de duplication des `HirNodeId` est correctement documenté et tenu — RAS

**Le fait.**
Le docstring `mod.rs:50-63` documente que le rewrite duplique les `HirNodeId` de `lo`/`hi`/corps, et prouve la sûreté pour les consommateurs actuels (`lo`/`hi` épinglés à `Local|Param|IntLiteral` par `is_pure_bound`, corps = un seul `Assign` par `single_index_assign`, donc aucun nœud dupliqué n'est un `Call` keyé par id dans `tail_call_sites`). J'ai vérifié `is_pure_bound` (`mod.rs:257-262`) et `single_index_assign` (`mod.rs:277-288`) : le contrat tient. Le placement de passe (`run_post_check` avant `run_analyses`, donc avant `loop_arena_scope`/`loop_unroll`/`loop_shape`/`index_signedness`) garantit que les facteurs droppés à l'émission (`vectorize_hint: None`, `arena_per_iteration: false`, `has_outer_continue: false`, `unroll_directive: default()`) sont **re-stampés** par les analyses sur le HIR réécrit — donc leur reset à l'émission est correct et non un drop de fait.

**Pourquoi c'est un risque ou un bug.**
Aucun, à condition que l'ordre `run_post_check → run_analyses` ne change jamais. Vérifié dans `orchestrate.rs:182-184`.

**Correction/durcissement proposé (iso-sémantique).**
Aucune. Renforcer éventuellement l'invariant d'ordre par un test de pipeline asséné dans `pipeline.rs` (« auto_vectorize précède strictement loop_arena_scope ») — mais le placement est déjà commenté. À conserver.

**Sévérité : S4** (info — point sain).

---

### 7. Exclusion de `Div` correcte et bien justifiée — RAS, mais l'invariant doit rester verrouillé par un test

**Le fait.**
`build_vec` (`emit.rs:75-76`) n'admet que `Add|Sub|Mul`, excluant délibérément `Div` car le path scalaire float trappe sur diviseur nul (`ops::arith::arith_float`) tandis que `arith_vector` émet un `fdiv` nu sans garde par lane (`emit.rs:68-74`). C'est une décision de légalité correcte (vectoriser `/` supprimerait silencieusement le trap — exactement la classe de bug du finding 1, mais ici correctement évitée).

**Pourquoi c'est un risque ou un bug.**
Aucun aujourd'hui. Risque latent : aucun test ne verrouille l'exclusion. Un futur élargissement du `matches!` à `Div` rouvrirait le drop-de-trap sans rien casser en CI tant qu'aucun sample n'exerce une boucle `d[i] = s[i] / k`.

**Correction/durcissement proposé (iso-sémantique).**
Couvrir l'exclusion de `Div` dans les tests unitaires de `build_vec` proposés au finding 3 (un test `test_build_vec_rejects_div_to_preserve_zero_divisor_trap`). Aucune modification de code de production.

**Sévérité : S4** (info — point sain à protéger par un test).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité | Action |
|---|---------|---------------|-----|----------|--------|
| 1 | Store vectoriel `Elided` supprime la garde de bornes runtime du store scalaire `Checked` → débordement de tas + changement de comportement | `mod.rs:182-186` / `vector_builtins/memory.rs:71-79` / `gep.rs:156-166` | Sûreté mémoire | **S1** | Ajouter précondition de légalité (`hi ≤ len(dst)` prouvé / politique scalaire `Elided`), sinon laisser scalaire ; corriger le docstring de sûreté |
| 2 | `BoundsCheckPolicy` du builtin vectoriel codée en dur dans codegen, non stampée par sema (CONV-001) | `vector_builtins/memory.rs:35,76` ; payload sans champ `check` | Couche / dérive | **S2** | Documenter l'invariant builtir↔passe ; (roadmap) stamper un `BoundsCheckPolicy` sur le payload `VectorBuiltin` |
| 3 | `emit.rs` sans aucun test unitaire (build_vec, build_n_vec, fresh_local) | `emit.rs` (0 `#[test]`) | Tests / sûreté | **S3** | Ajouter `mod tests` : légalité de `build_vec`, `fresh_local` (max+1, saturation), `build_n_vec` |
| 4 | `build_n_vec` suppose span ≥ 0 ; cas runtime dégénéré (`hi<lo`) iso-sémantique mais non documenté/testé | `mod.rs:227-229` / `emit.rs:241-256` | Bug latent | **S3** | Documenter l'invariant de neutralisation + sample `vectorize_degenerate_runtime_range` |
| 5 | Tailles de fichiers conformes, séparation classifier/constructeur saine | `mod.rs` (441 tot.), `emit.rs` (358) | Structure | **S4** | RAS — conserver |
| 6 | Contrat de duplication `HirNodeId` + reset des hints re-stampés : correct (ordre `run_post_check`→`run_analyses`) | `mod.rs:50-63` / `orchestrate.rs:182-184` | Pipeline | **S4** | RAS — conserver (option : test d'ordre de passe) |
| 7 | Exclusion de `Div` correcte et justifiée (préserve le trap diviseur nul) | `emit.rs:68-76` | Légalité | **S4** | Verrouiller par un test (cf. #3) |

**Conclusion.** La passe est globalement solide sur la dépendance portée par la boucle (le rejet de l'index décalé / étranger / induction-comme-valeur dans `build_vec` est correct et le docstring de soundness sur l'indépendance des lanes est juste). Le placement de passe et le contrat de duplication des id sont sains. Le point critique est unique mais grave : **la vectorisation supprime une garde de bornes runtime** qui protégeait un store scalaire sur un buffer de taille constante (`malloc<T>(N)`) parcouru par une borne non prouvée ≤ N — transformant un abort `axle_panic_oob` défini en débordement de tas silencieux. C'est le seul finding à corriger impérativement (S1) ; le reste est de la dette de test et de documentation d'invariant.
