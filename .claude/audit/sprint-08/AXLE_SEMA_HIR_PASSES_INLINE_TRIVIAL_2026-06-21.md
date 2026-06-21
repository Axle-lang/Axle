# Audit — `axle_sema::hir_passes::inline_trivial`

**Thématique** : inlining trivial au niveau HIR (substitution de corps de fonctions « return <leaf-arith> » sur les sites d'appel à -O0), toggle `for_lsp` (off en LSP, load-bearing pour le hover), invariant « tout HirNodeId est unique » via le `NodeIdAllocator`, anti-explosion combinatoire.

**Périmètre lu intégralement** :
- `crates/axle_sema/src/hir_passes/inline_trivial/mod.rs` (417 l.)
- `crates/axle_sema/src/hir_passes/inline_trivial/substitute.rs` (133 l.)

**Dépendances croisées lues** :
- `crates/axle_hir/src/expr/predicates.rs` (`is_pure_arith_leaf`, `trivial_leaf_children[_mut]`, `is_read_only_expr`)
- `crates/axle_hir/src/program/queries.rs` (`NodeIdAllocator`, `take/restore_node_id_allocator`)
- `crates/axle_hir/src/visitor/visit_mut.rs` (`walk_hir_expr_mut`, descente par défaut)
- `crates/axle_sema/src/hir_passes/pipeline.rs` (séquencement `run_post_check`, presets `for_opt_level` / `for_lsp`)
- `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs` (gate `inline_trivial`, choix `for_lsp`)
- `crates/axle_sema/src/hir_builder/expr/dispatch/calls/signature.rs` (coercion d'arguments → `Cast`)

**Sévérité dominante** : S3 (dette/convention + précision documentaire). **Aucun S1 trouvé.** **Aucun S2 réel.**

**Risque de régression d'une correction** : FAIBLE. Tous les findings sont iso-sémantiques (un `debug_assert`, des corrections de doc, un renommage local, le retrait d'un panic de test). Le cœur de la passe est sûr.

---

## Note de calibration (ce qui est SAIN — à ne pas « corriger »)

Avant les findings, je liste explicitement les axes audités et trouvés corrects, pour éviter une « correction » destructrice :

1. **Sûreté mémoire / pointeurs** : la passe est 100 % en Rust safe. **Aucun `unsafe`, aucun cast de pointeur, aucun deref brut, aucun GEP, aucune alloc/free, aucun refcount.** Elle manipule des arbres `HirExpr` possédés (`clone`/`Box`). Il n'y a strictement rien à reprocher côté mémoire — c'est de la transformation d'AST en propriété exclusive.

2. **L'explosion combinatoire annoncée par le sujet n'est pas atteignable.** Un corps trivial est, par construction (`is_pure_arith_leaf`), un arbre arith/leaf **sans aucun `Call`** (`HirExprKind::Call` n'est pas dans la whitelist `trivial_leaf_children`, donc tout corps contenant un appel est rejeté comme candidat). Conséquence : aucun corps inliné ne peut référencer une autre fonction, donc :
   - pas d'inlining récursif,
   - pas de chaîne `a→b→c` réelle (le corps de `a` serait `return b(x)`, un `Call`, donc `a` n'est jamais candidat),
   - la boucle de point-fixe converge en **une** itération effective.
   Le `MAX_ITERATIONS = 3` est donc une ceinture-et-bretelles sur un cas qui ne peut pas se produire — inoffensif (voir Finding 3 pour la doc trompeuse).

3. **La duplication d'arguments est bornée.** `f(x) = x*x` duplique l'arg deux fois ; mais l'arg est `is_pure_arg` (donc lui-même un arbre arith/leaf borné par la source) et le corps est borné (single arith tree). Le produit `taille_corps × taille_arg` reste borné par la source — pas de blow-up super-linéaire.

4. **La coercition de type est correctement gardée par omission.** Sema enrobe tout argument numériquement non concordant dans un `HirExprKind::Cast` *avant* cette passe (`calls/signature.rs`). Or `Cast` **n'est pas** un `is_pure_arith_leaf` → `is_pure_arg` renvoie `false` → l'inlining est **refusé** dès qu'un argument est coercé. La substitution ne peut donc jamais perdre une conversion implicite. C'est le bon comportement conservateur (au pire : optimisation manquée, jamais une IR fausse).

5. **L'invariant d'unicité des `HirNodeId` est rigoureusement tenu.** Le double passage `rewrite_params_in_place` (substitution) puis `renumber_in_place` (renumérotation intégrale via `NodeIdAllocator::fresh`) ré-attribue un id frais à **chaque** nœud du sous-arbre substitué (nœuds d'origine du corps + nœuds clonés des args), et `try_inline_call` réutilise `inlined.id` pour la racine au lieu d'en minter un second — évitant le gaspillage et le nœud non-assigné. Le `take`/`restore` du compteur est cohérent avec le borrow checker (la marque haute est ré-écrite après la marche). Le test `substitutes_param_with_arg` vérifie le compte exact (`next_node_id == 103`).

6. **Le toggle `for_lsp` est correctement câblé et non-cassable trivialement.** `orchestrate.rs` choisit `PipelineConfig::for_lsp()` quand `ctx.inline_trivial == false`, et `for_lsp()` force `transforms.inline_trivial = false` ; `run_post_check` ne lance la passe que sous `if t.inline_trivial`. Le test `lsp_preset_disables_inline_trivial` verrouille ce fait. Le hover survit donc bien aux `Call`.

7. **Le séquencement est correct** : la passe tourne après les checks bloquants et les walkers de sûreté (`orchestrate.rs` l.377+ documente que l'inlining ne doit pas exposer des patterns consume/borrow que le `Call` masquait), et `dce` tourne après pour nettoyer.

8. **Le cas `Spawn`** est correctement traité : `spawn fn(args)` doit garder un `Call` immédiat (codegen pattern-matche dessus pour la voie spawn-avec-args) ; la passe descend dans les args du `Call` interne mais laisse le `Call` intact. Correct (voir tout de même Finding 4 pour la robustesse).

---

## Findings

### Finding 1 — Aucune vérification que l'arité de l'appel couvre les params référencés (bug latent silencieux, non-représentabilité d'état illégal)

**Le fait.** `try_inline_call` (mod.rs:142-167) ne compare jamais `call.args.len()` à l'arité de la fonction inlinée. La substitution s'appuie uniquement sur `arg_for_param` :

```rust
// substitute.rs:74-76
fn arg_for_param(id: ParamId, args: &[HirExpr]) -> Option<&HirExpr> {
    args.get(id.0 as usize)
}
```

```rust
// substitute.rs:34-40
fn rewrite_params_in_place(expr: &mut HirExpr, args: &[HirExpr]) {
    if let HirExprKind::Param(id) = expr.kind {
        if let Some(arg) = arg_for_param(id, args) {
            *expr = arg.clone();
            return;
        }
    }
    // ... sinon : no-op défensif, on laisse le Param(idx) tel quel
```

Si `args.get(idx)` renvoie `None` (arité d'appel < index de param référencé dans le corps), le `Param(idx)` **reste tel quel** dans le sous-arbre substitué, qui est ensuite hissé à la place de l'appel dans le corps de l'appelant. On obtient un `HirExprKind::Param(idx)` orphelin dans une fonction où ce `ParamId` peut ne pas exister → codegen lit un paramètre hors-borne.

**Pourquoi c'est un risque.** Le commentaire qualifie ce cas de « defensive `None` keeps the inlining safe by not substituting » — mais ce n'est *pas* sûr : ne pas substituer un `Param` qui sera déplacé dans un autre contexte de fonction produit une référence de paramètre invalide, pas un no-op neutre. En pratique l'arité concorde toujours (sema vérifie le nombre d'arguments avant cette passe), donc le cas est **inatteignable aujourd'hui** — c'est un bug *latent*, armé pour le jour où une passe amont (ex. un futur variadic, un default-arg, une réécriture d'appel) laisserait passer un appel sous-fourni. L'état « corps substitué contenant un `Param` non résolu » est un état illégal actuellement représentable.

**Correction/durcissement proposé (iso-sémantique).** Garder l'inlining seulement quand tous les params référencés sont couverts. Le plus simple et sans changement de comportement observable : refuser l'inlining si l'appel ne fournit pas assez d'arguments, en amont de la substitution. Comme l'arité réelle de l'appelé n'est pas passée à `try_inline_call`, deux options ISO-sémantiques :
- (a) Passer l'arité de la fonction (ou la stocker dans la `HashMap` à côté du corps : `HashMap<u32, (usize /*arity*/, HirExpr)>`) et `if call.args.len() < arity { return false; }`.
- (b) A minima, transformer le no-op silencieux en invariant explicite côté debug : dans `rewrite_params_in_place`, `debug_assert!(arg_for_param(id, args).is_some(), "callee body references Param({}) beyond call arity {}", id.0, args.len())`. Ceci ne change rien en release (l'arité concorde) mais fait échouer les tests/le harnais d'invariants si un jour le cas survient, au lieu d'émettre une IR corrompue silencieusement.

Recommandation : (a) si on veut une vraie garde, sinon (b) au strict minimum. **Sévérité : S2** (bug logique latent qui produirait une IR fausse sans diagnostic — le pire selon CONV-001 ; non déclenchable aujourd'hui, d'où pas S1).

---

### Finding 2 — `Span::dummy()` dans le code de test est acceptable, mais les `panic!()` des tests masquent une assertion (CONV-033 OK, lisibilité S4)

**Le fait.** Les tests utilisent `panic!()` nu comme branche `else` de let-else (mod.rs:352, 357-360, 363, 365, 404, 407-410 ; substitute.rs:125) :

```rust
// mod.rs:351-353
let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
    panic!();
};
```

**Pourquoi c'est un risque.** `panic!()` nu (sans message) en branche else d'un let-else de test rend l'échec illisible : le rapport de test ne dira pas *quel* invariant a cassé. CONV-033 tolère `unwrap`/`panic` en test (« in a test a panic IS the assertion »), donc ce n'est pas une violation — mais la qualité du message est faible. Le `panic!()` de mod.rs:352/404 n'a aucun message alors que celui de mod.rs:357-360 en a un (incohérence interne).

**Correction/durcissement proposé (iso-sémantique).** Remplacer les `panic!()` nus par un message décrivant l'attendu, à l'image de ceux déjà présents : `panic!("main body should be a single `return <expr>` after inlining")`. Strictement cosmétique côté comportement. **Sévérité : S4.**

---

### Finding 3 — La doc de la boucle de point-fixe décrit un scénario inatteignable (commentaire trompeur, CONV-029)

**Le fait.** mod.rs:59-63 :

```rust
// Fixpoint loop: a substituted body may itself contain a
// trivial call (`fn a(x) = b(x); fn b(x) = x + 1`). A single
// pass replaces `a(3)` with `b(3)` but leaves the inner call
// un-inlined. Cap at 3 — chains deeper than that are
// pathological and outside this pass's perf budget.
```

**Pourquoi c'est un risque.** L'exemple `fn a(x) = b(x)` est **impossible** : le corps de `a` est `return b(x)`, c'est-à-dire un `HirExprKind::Call`, qui n'est pas `is_pure_arith_leaf`, donc `a` n'est **jamais** retenu comme candidat par `trivial_return_expr`. Aucun corps trivial ne contient d'appel (Finding/Calibration §2). Donc « a substituted body may itself contain a trivial call » est faux : un corps substitué est toujours un arbre arith pur sans appel, et la passe converge en une itération. Le commentaire justifie la boucle par un mécanisme qui ne peut pas exister, ce qui induit en erreur le prochain lecteur (humain ou LLM) sur les invariants réels de la passe. CONV-029 (intent/why, pas une fiction).

Le seul effet d'inlining qui *pourrait* exposer un nouveau site est : un arg lui-même `Call`-vers-trivial — mais un arg `Call` n'est pas `is_pure_arg`, donc l'appel englobant est refusé. Donc, là encore, rien à découvrir en seconde passe.

**Correction/durcissement proposé (iso-sémantique).** Soit (a) documenter honnêtement que la boucle est une marge de sûreté défensive et que, le corps trivial étant call-free par construction, la convergence est atteinte en une itération (le `walk_hir_expr_mut` bottom-up suffit déjà) ; soit (b) supprimer la boucle et ne garder qu'une passe, le `substituted` n'étant alors plus nécessaire. (b) est iso-sémantique (la 2ᵉ/3ᵉ itération ne substitue jamais rien → `substituted == false` → break immédiat) et **simplifie** la structure (suppression du champ `substituted`, du flag, et de `MAX_ITERATIONS`). Vu le contrat de non-feature, je recommande (a) en priorité (changement purement documentaire, zéro risque) ; (b) si l'on veut consolider la structure et que l'on accepte de toucher le code. **Sévérité : S3** (dette : commentaire faux + machinerie potentiellement inutile).

---

### Finding 4 — Le garde `Spawn` ne descend pas dans les args d'un `Spawn` dont l'inner n'est pas un `Call` (incohérence de couverture mineure)

**Le fait.** mod.rs:121-128 :

```rust
if let HirExprKind::Spawn(inner) = &mut expr.kind {
    if let HirExprKind::Call(call) = &mut inner.kind {
        for arg in &mut call.args {
            self.visit_expr(arg);
        }
        return;
    }
}
```

Le `return` n'est exécuté que dans la branche `Spawn(Call(...))`. Si `Spawn` enveloppe autre chose qu'un `Call` (selon ce que sema autorise comme cible de spawn), on tombe dans le `walk_hir_expr_mut(self, expr)` général juste en dessous, ce qui est correct. Le code est donc fonctionnellement OK. Le point faible est la lisibilité : la logique « cas spécial spawn-avec-call » et « cas général » s'imbriquent par chute implicite, et le `for arg ... self.visit_expr(arg)` ré-implémente à la main ce que `walk` ferait pour un `Call` — sauf qu'ici on veut justement *ne pas* tenter `try_inline_call` sur le `Call` interne. C'est subtil et non testé : **aucun test de la passe ne couvre `Spawn`** (ni `Spawn(Call)` ni `Spawn(autre)`).

**Pourquoi c'est un risque.** Un futur changement du shape exigé par codegen pour spawn (ou l'ajout d'un variant que `Spawn` peut envelopper) pourrait silencieusement (a) re-inliner le `Call` immédiat du spawn et casser la voie spawn-avec-args en codegen, ou (b) cesser de descendre dans les args. Sans test, la régression passerait inaperçue. C'est exactement le « toggle/garde cassable » que le sujet demande de traquer.

**Correction/durcissement proposé (iso-sémantique).** Ajouter deux tests unitaires : (1) `run_does_not_inline_spawn_immediate_call` — un `Spawn(Call(trivial, [pure_arg_qui_serait_inlinable]))` reste un `Spawn(Call(...))` après `run` ; (2) `run_inlines_inside_spawn_call_args` — un arg du `Call` spawné qui est lui-même `Call(trivial)` (donc non pur → en réalité non inlinable…) — préférer : un arg contenant un sous-`Call` trivial inlinable n'existe pas car non-pur ; donc se limiter au test (1), qui verrouille le contrat load-bearing avec codegen. Aucun changement de code de prod. **Sévérité : S3** (lacune de test sur un invariant inter-couches load-bearing).

---

### Finding 5 — `HashMap<u32, HirExpr>` clé brute `u32` au lieu de `FunctionId` (CONV-016)

**Le fait.** mod.rs:53-54, 67, 106, 143-153 : les corps triviaux sont indexés par `u32` (`bodies.get(&fid.0)`), pas par `FunctionId` :

```rust
let trivial_bodies: std::collections::HashMap<u32, HirExpr> =
    candidates.into_iter().map(|(id, e)| (id.0, e)).collect();
...
let Some(body) = bodies.get(&fid.0) else { ... };
```

**Pourquoi c'est un risque.** CONV-016 : « every identifier (`FunctionId`, …) is a newtype, never a bare `u32` in signatures ». Ici la `HashMap` et `try_inline_call`/`TrivialInliner.bodies` exposent un `u32` nu comme clé d'identité de fonction. Le risque concret est faible (la passe est petite et locale), mais c'est précisément le genre de fuite de newtype qui permet, à terme, d'indexer par le mauvais id (`LocalId.0` vs `FunctionId.0`). `FunctionId` est `Hash + Eq` (il sert déjà de clé ailleurs, ex. `HashSet<FunctionId>` pour `may_throw`), donc le passage est gratuit.

**Correction/durcissement proposé (iso-sémantique).** Typer la map `HashMap<FunctionId, HirExpr>` et indexer par `fid` (plus de `.0` à la collecte ni à la lecture). Mécaniquement identique, mais referme le canal de drift d'id. **Sévérité : S3.**

---

### Finding 6 — `//!` du module : précis, mais une phrase ambiguë sur « LLVM removes the unused body via DCE » (doc, S4)

**Le fait.** mod.rs:20-23 :

```
//! The pass leaves the original `HirFunction` slot in place.
//! Codegen still emits the body (with `alwaysinline`) so any
//! call site we missed (recursion, dynamic dispatch, …) still
//! compiles. LLVM removes the unused body via DCE at -O1+.
```

**Pourquoi c'est un risque.** À -O0 (le seul niveau où cette passe agit, cf. `for_opt_level(0)`), LLVM ne tourne **pas** la DCE, donc le corps reste émis et présent dans le binaire -O0. La phrase « LLVM removes the unused body via DCE at -O1+ » est exacte mais peut laisser croire que l'inlining HIR + DCE LLVM se composent, alors que la passe ne s'exécute justement *pas* à -O1+ (à -O1+, `alwaysinline` LLVM suffit et la passe HIR est inutile). Il y a donc une légère dissonance : on inline au HIR uniquement à -O0, niveau où le corps mort n'est *pas* supprimé. Ce n'est pas un bug (le corps mort à -O0 est attendu), mais la doc gagnerait à dire que le corps dupliqué subsiste à -O0 par dessein et n'est nettoyé qu'aux niveaux où la passe ne tourne de toute façon pas.

**Correction/durcissement proposé (iso-sémantique).** Reformuler en : « À -O0 le corps original subsiste (la passe HIR n'agit qu'à -O0) ; aux niveaux ≥ -O1, où cette passe ne tourne pas, `alwaysinline` + DCE LLVM s'en chargent. » Purement documentaire. **Sévérité : S4.**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité | Risque régression du fix |
|---|---------|---------------|-----|----------|--------------------------|
| 1 | Arité non vérifiée → `Param` orphelin possible (IR fausse silencieuse, latent) | `substitute.rs:34-40,74-76` ; `mod.rs:142-167` | Bug logique latent / état illégal | **S2** | Faible (ajout d'une garde / `debug_assert`) |
| 3 | Doc de la boucle point-fixe décrit un scénario inatteignable ; boucle peut-être superflue | `mod.rs:59-80` | Convention/dette (CONV-029) | **S3** | Très faible (doc) à faible (si on supprime la boucle) |
| 4 | Garde `Spawn` non testée (contrat inter-couches load-bearing) | `mod.rs:121-128` | Lacune de test (CONV-033) | **S3** | Nul (ajout de test) |
| 5 | Clé `HashMap` `u32` au lieu de `FunctionId` (newtype) | `mod.rs:53-54,143-153` | Convention (CONV-016) | **S3** | Nul (typage) |
| 2 | `panic!()` nus sans message dans les tests | `mod.rs:352,363,404,407` ; `substitute.rs:125` | Lisibilité tests | **S4** | Nul |
| 6 | Phrase `//!` ambiguë sur DCE LLVM vs niveau d'exécution de la passe | `mod.rs:20-23` | Doc | **S4** | Nul (doc) |

**Aucun finding S1.** La passe est sûre en mémoire (zéro `unsafe`/ptr/alloc). L'explosion combinatoire et la cassure du toggle `for_lsp` recherchées par le sujet **ne sont pas réalisables** : un corps trivial est call-free par construction (convergence en une passe), et le toggle est verrouillé par `for_lsp()` + le gate `if t.inline_trivial` + le test `lsp_preset_disables_inline_trivial`. Le seul vrai durcissement à valeur est le Finding 1 (garde d'arité), aujourd'hui inatteignable mais armé.
