# Bugs — Éval int & const-fold

**Date:** 2026-06-29
**Lens:** BUG HUNT — évaluation entière à la compilation & constant-folding. Soundness : une valeur constante fausse miscompile en silence. On traque l'overflow en const-eval (doit matcher le wraparound / trap du runtime), la div/mod par zéro, le shift au-delà de la largeur, l'éval des discriminants d'enum, le const-fold global (`preregister_ids`), la soundness du peephole, et le sign handling.

Périmètre lu : `hir_builder/int_eval/{mod,limits}.rs`, `hir_passes/{peephole,const_fold}.rs`, `hir_builder/passes/preregister_ids.rs`, `hir_builder/type_def/enum_.rs`, `hir_builder/stmt/var_decl.rs` (appelant de `try_eval`), plus la sémantique runtime confirmée dans `axle_codegen/.../ops/arith.rs` et les prédicats `axle_hir/.../expr/predicates.rs`.

**Fait runtime établi (socle de l'analyse) :** `axle_codegen/src/hir_codegen/ops/arith.rs:102-104` émet `build_int_add/sub/mul` **sans `nsw`/`nuw`**. L'overflow entier au runtime **wrappe** (complément à deux, mod 2^largeur) ; il ne trappe pas. En revanche `/` et `%` **trappent** (abort diagnostiqué) sur diviseur zéro et `INT_MIN / -1` (`arith.rs:254-299`, `emit_signed_div_guard`). Toute la soundness de l'éval constante se juge contre ces deux faits.

---

## Résumé

| Sév. | # | Titre court |
|------|---|-------------|
| S1 | 0 | — |
| S2 | 3 | (1) const-fold ignore la largeur des opérandes pour `/` `%` `<<` `>>` → valeur divergente du runtime wrappant ; (2) peephole considère `Div`/`Mod` « pures » → élide un abort div-by-zero garanti ; (3) initialiseurs de globals non range-checkés → `i8 g = 1000;` tronque en silence |
| S3 | 2 | (1) `substitute_const_local` substitue un `Local` const en position non-rvalue (opérande de `AddrOf`) ; (2) discriminant d'enum const-évalué en i64, pas à la largeur du backing |
| S4 | 1 | garde de shift de `try_eval` bornée à 64 (largeur i64) et non à la largeur du type — sous-cas de S2-1 |

Verdict : **BLOCKED** (3 findings S2, dont 2 miscompilations silencieuses et 1 perte de trap défini).

---

## Findings

### [S2] — **crates/axle_sema/src/hir_builder/int_eval/mod.rs:32-97** (+ `const_fold.rs:115-132`, `var_decl.rs:201-210`)

**Problème.** `try_eval` évalue **tout l'arbre en `i64`** avec de l'arithmétique `checked_*`, sans jamais connaître la largeur réelle des opérandes. La seule validation de largeur est `limits::fits(value, &expr.ty)` appliquée **à la valeur finale** (`const_fold.rs:125`, `var_decl.rs:205`). Pour `+`, `-`, `*`, `neg` c'est sain (ce sont des homomorphismes d'anneau mod 2^N : si le résultat mathématique tient dans le type, il égale le résultat wrappé du runtime). **Mais `/`, `%`, `<<`, `>>`, `>>>` ne sont pas des homomorphismes d'anneau** : un overflow intermédiaire à la largeur étroite, suivi d'une de ces opérations, donne un résultat différent du runtime wrappant.

Exemple (tout typé `i32`) :
```
let x : i32 = (100000 * 100000) / 100000;
```
- `try_eval` : `100000*100000 = 10^10` (tient en i64), `/100000 = 100000`, `fits(100000, i32)` → **fold vers `IntLiteral(100000)`**.
- Runtime (i32 wrappant, pas de `nsw`) : `100000*100000` wrappe à `1410065408` (mod 2^32), puis `sdiv 100000 = 14100`. **Valeur réelle = 14100 ≠ 100000.**

Le `fits` sur le nœud externe ne protège pas : même si le sous-nœud `100000*100000` (i32) est laissé non-foldé par le walk bottom-up (car `10^10` ne `fits` pas i32), `try_eval` appelé sur le nœud externe **ré-évalue tout le sous-arbre en i64 from scratch** (`mod.rs:38-47`, récursion sur `ab.lhs`/`ab.rhs`) en ignorant ce verdict. Idem pour `<<`/`>>` : `((1<<20)<<20)>>20` typé i32 → `try_eval` = `1048576`, runtime i32 (le `<<20` perd les bits hauts) = `0`. Le chemin `var_decl::check_const_overflow` souffre du même trou : il ne vérifie que la valeur finale, jamais qu'aucun sous-terme n'a débordé sa propre largeur, donc aucun E0001 ne se déclenche.

**Pourquoi.** C'est la dérive la plus coûteuse d'un compilateur : une valeur constante fausse gravée dans l'IR, sans aucun diagnostic. Le binaire cesse d'honorer la sémantique wrappante que le reste du pipeline (codegen sans `nsw`) garantit. Déclenchable dès qu'un `*`/`+` déborde la largeur d'un opérande en amont d'un `/`, `%` ou `<<`/`>>`, avec un résultat final dans la plage.

**Correction proposée.** Rendre `try_eval` *width-aware* : propager le `HirType` de chaque sous-expression et réduire (wrap) chaque résultat intermédiaire `mod 2^largeur` du type de l'opérande **avant** de l'utiliser, exactement comme le runtime. Pour `/`, `%`, `<<`, `>>` cela rend le fold sain ; pour `+`,`-`,`*` cela ne change rien (la réduction finale est idempotente). Alternative plus conservatrice : refuser de folder (`None`) tout sous-arbre dont une valeur intermédiaire ne `fits` pas sa largeur d'opérande — c.-à-d. faire échouer `try_eval` dès qu'un intermédiaire déborde, pas seulement sur overflow i64. La 2e option est la moins risquée et referme aussi le trou de `check_const_overflow`.

**ref.** CONV-001 (sema décide, codegen lit la valeur — ici sema grave une valeur fausse) ; `docs/sema/lowering/int-eval.md` §"Each arm uses checked arithmetic".

---

### [S2] — **crates/axle_sema/src/hir_passes/peephole.rs:251-253** (+ `predicates.rs:85-90,203,205` ; réécritures `peephole.rs:118-128,148-153,64-69`)

**Problème.** La garde de pureté du peephole, `is_side_effect_free` → `HirExpr::is_pure_arith_leaf` (`predicates.rs:85`), accepte **récursivement `ArithBinary`** (`trivial_leaf_children`, `predicates.rs:203`), donc considère un sous-arbre contenant `Div` ou `Mod` comme « sans effet de bord ». Or en Axle `/` et `%` **trappent** (abort diagnostiqué : `arith.rs:254-299`, garde `r == 0 || INT_MIN/-1`). Les réécritures qui **droppent** un opérande sont donc déclenchées sur une division potentiellement trappante :

- `x * 0 → 0` quand `is_side_effect_free(autre)` (`peephole.rs:123-128`) — `(a / b) * 0 → 0` **supprime la division**.
- `x % 1 → 0` quand `lhs` pur (`peephole.rs:118-120`) — `(a / b) % 1 → 0`.
- `x & 0 → 0` quand l'autre côté pur (`peephole.rs:148-153`) — `(a / b) & 0 → 0`.
- `c ? x : x → x` quand `c` pur (`peephole.rs:64-69`) — `(a / b) ? x : x → x`.

Dans chaque cas, si `b == 0` (ou `a == INT_MIN && b == -1`) au runtime, le programme original **abort avec un message précis** ; après réécriture il produit `0`/`x` et continue. **Comportement défini observable perdu.**

**Pourquoi.** Le `//!` du module dit explicitement refuser `Field`/`Index`/`Call`/`Unary` car les dropper « erase a possibly-side-effecting evaluation (a Call, a bound check, …) ». Mais `Div`/`Mod` portent exactement un tel check (l'abort div-zéro) et passent la garde : le prédicat `is_pure_arith_leaf` ne modélise pas le trap-on-divide. Le prédicat est partagé avec `inline_trivial`/`inline_hint` où *déplacer* une division est sain (elle s'exécute quand même) ; c'est l'usage *drop* du peephole qui est non-sound.

**Correction proposée.** Introduire un prédicat distinct « droppable / ne peut pas trapper » qui, au-dessus de `is_pure_arith_leaf`, exclut tout sous-arbre contenant `ArithBinary { op: Div | Mod, .. }` (et, par prudence, garde un œil sur les shifts → poison). Faire pointer `is_side_effect_free` du peephole sur ce nouveau prédicat pour les seules réécritures qui erasent un opérande (`x*0`, `x%1`, `x&0`, `c?x:x`). Les réécritures qui *préservent* `x` (`x+0`, `x*1`, `x/1`, `x<<0`, idempotents) n'ont pas besoin du durcissement.

**ref.** CONV-001 ; commentaire d'intention `peephole.rs:245-253` (la garde prétend protéger contre l'erasure d'effets) ; `docs/sema/transforms/arithmetic-folds.md` §"The purity gate".

---

### [S2] — **crates/axle_sema/src/hir_builder/passes/preregister_ids.rs:354-413** (`eval_const_expr`)

**Problème.** L'initialiseur entier d'un global n'est **jamais range-checké** contre son type déclaré. L'arm `IntLiteral` (`preregister_ids.rs:363-368`) fait :
```rust
None | Some(T::I32) => (T::I32, CV::Int(*i)),
Some(t @ (T::I8 | T::I16 | T::I64)) => (t.clone(), CV::Int(*i)),
```
La valeur brute `*i` (i64) est stockée telle quelle dans `HirConstValue::Int` sans aucun `limits::fits`. Donc :
```
i8 g = 1000;     // accepté → CV::Int(1000) typé i8, aucun diagnostic
i8 h = -1000;    // idem via l'arm Unary Negate (preregister_ids.rs:389-402)
```
Confirmé : `const_int_overflow` (E0001) n'est invoqué **que** dans `var_decl.rs:209` ; aucun équivalent pour les globals (grep sur tout `axle_sema` — un seul site). Le commentaire de `eval_global_const` (`:328-330`) affirme que « a genuine type/initialiser disagreement surfaces as global_type_mismatch » — mais `mismatch` ne traite que les désaccords de **catégorie** (bool vs int : `:363-388`), pas l'overflow de plage. Codegen recevra `CV::Int(1000)` typé i8 et tronquera en silence (1000 mod 256 = -24 en i8), ou lèvera un `CodegenError::Unsupported` qui aurait dû être un E0xxx amont.

**Pourquoi.** Incohérence directe avec le chemin local : `let x : i8 = 1000;` reçoit E0001, le global équivalent passe muet. La doc `int-eval.md:22-25` dit qu'« un littéral entier seul est range-checké en amont à `leaves::literals` » — mais ce chemin **ne s'applique pas aux globals**, qui ne passent jamais par le lowering d'expression : `eval_const_expr` fabrique le `HirConstValue` directement en passe 1. Trou silencieux → constante fausse.

**Correction proposée.** Dans l'arm `IntLiteral` de `eval_const_expr`, après avoir résolu `(ty, val)`, appeler `limits::fits(*i, &ty)` (et pour la négation, sur la valeur négée finale) ; sur échec, pousser `SemanticError::const_int_overflow(*i, &pretty, span)` (réutiliser la factory existante, ne pas en créer une nouvelle) et retourner un placeholder cohérent. Mutualiser idéalement avec le check local pour une seule source de vérité du range-check d'initialiseur constant.

**ref.** CONV-001/020 ; E0001 `error/msg/bounds.rs:20` ; cohérence avec `var_decl::check_const_overflow`.

---

### [S3] — **crates/axle_sema/src/hir_passes/const_fold.rs:95-109** (`substitute_const_local`)

**Problème.** `substitute_const_local` remplace tout `Local(id)` d'un `const` entier par son `IntLiteral`, gardé seulement par `expr.ty.is_integer()` et `fits`. Le `ConstFolder` (via `walk_hir_expr_mut`) descend dans l'opérande de `AddrOf` (`visit_mut.rs:318-325` : `HirExprKind::AddrOf(inner) => v.visit_expr(inner)`). Donc pour `&const_local` (où `x : i32 = 5`), le `Local(x)` interne — de type entier — est substitué en `IntLiteral(5)`, produisant `AddrOf(IntLiteral(5))`, c.-à-d. « adresse d'un littéral », non-lvalue. Codegen ne pourra pas en prendre l'adresse → crash/`Unsupported`. Même classe de risque pour toute autre position non-rvalue où un `Local` entier apparaît (cible composée, `out`-param).

**Pourquoi.** La substitution suppose que tout `Local` entier visité est en position rvalue (lecture), ce que le walk générique ne garantit pas pour `AddrOf`. *(à confirmer : selon que la surface Axle autorise `&` / `borrow` sur un `const` entier local — si la prise d'adresse d'un const local est rejetée plus tôt en sema, le risque est théorique mais le code reste fragile face à une future autorisation.)*

**Correction proposée.** Ne pas substituer un `Local` qui n'est pas en position de valeur : soit gater `substitute_const_local` pour ignorer le cas où le parent est `AddrOf` (passer l'info via le visiteur), soit — plus robuste — n'autoriser la substitution que pour les `Local` qui ne sont pas pris en adresse, en s'appuyant sur un flag déjà calculé (les locals dont l'adresse est prise sont connus de l'escape/slot-class analysis). À défaut, documenter l'invariant « aucun const entier n'est jamais pris en adresse » et l'asserter.

**ref.** CONV-001 ; `visit_mut.rs:318` (descente dans `AddrOf`).

---

### [S3] — **crates/axle_sema/src/hir_builder/type_def/enum_.rs:176-213** (`eval_const_int` / `apply_bin`)

**Problème.** `eval_const_int` (miroir AST de `try_eval`) évalue les discriminants explicites **en i64**, puis `enum_def` valide le résultat final par `limits::fits(discriminant, &backing)` (`:67`). Comme pour S2-1, un overflow intermédiaire à la largeur du backing (ex. backing `i8`, `X = (100 * 100) / 100`) suivi d'un `/`/`%`/`<<` donne une valeur différente d'une évaluation wrappant au backing. `apply_bin` (`:209-210`) borne aussi le shift à la largeur i64 (`checked_shl`/`checked_shr`), pas à celle du backing. Impact moindre que S2-1 : le discriminant **est** la constante gravée dans le tag — il n'y a pas d'« exécution runtime » du calcul qui divergerait — donc pas de miscompile d'exécution. Mais la valeur retenue dépend d'un choix de largeur (i64) non documenté, incohérent avec une sémantique « wrap au backing », et `BitNot` (`:183`, `!v`) opère sur 64 bits avant le `fits`.

**Pourquoi.** Soundness de spec plutôt que d'exécution : la sémantique d'évaluation des discriminants n'est pas définie comme « calcul i64 puis fit ». Un discriminant explicite avec overflow intermédiaire est aujourd'hui silencieusement accepté avec sa valeur i64-tronquée-au-fit, là où une évaluation à la largeur du backing donnerait une autre valeur (ou une erreur). *(à confirmer : la sémantique voulue pour les discriminants d'enum — i64 puis fit, vs wrap au backing.)*

**Correction proposée.** Aligner `eval_const_int`/`apply_bin` sur la même politique que celle retenue pour S2-1 (width-aware ou refus sur overflow intermédiaire). Au minimum, documenter explicitement dans `enum_.rs` que les discriminants sont évalués en i64 puis bornés par `fits(backing)`, pour que la règle soit une décision consciente et non un effet de bord du portage de `try_eval`.

**ref.** CONV-001 ; `enum_.rs:67,135` (le seul garde-fou est le `fits` final).

---

### [S4] — **crates/axle_sema/src/hir_builder/int_eval/mod.rs:86-95** (`apply_bit`, shifts)

**Problème.** `BitOp::Shl`/`Shr` utilisent `checked_shl`/`checked_shr` sur `i64`, donc autorisent un décalage de `0..=63` ; `Ushr` filtre `s < 64`. Cette borne est la largeur d'`i64`, pas celle du type réel de l'opérande. Un `1_i32 << 40` est accepté par `apply_bit` (count 40 < 64) ; il n'est sauvé que parce que `2^40` ne `fits` pas i32 et le fold est annulé en aval. Mais un décalage ≥ largeur du type est **poison en LLVM** au runtime (codegen n'émet pas de garde de shift, contrairement à la div), et la combinaison `(1_i32 << 40) >> 40` retombe dans le cas S2-1 (fold vers `1`, runtime poison/`0`).

**Pourquoi.** Sous-cas de S2-1 : la largeur ignorée. Listé séparément car ici le risque est aussi un *shift poison* non gardé côté codegen, là où S2-1 est une divergence de valeur. Faible isolément (souvent rattrapé par `fits`), mais réel en composition.

**Correction proposée.** Quand `try_eval` devient width-aware (S2-1), borner la garde de shift à la largeur du type de l'opérande (`s < bits(ty)`) plutôt qu'à 64, et wrapper le résultat à cette largeur. Sinon, refuser de folder tout shift dont le count ≥ largeur de l'opérande.

**ref.** S2-1 ; absence de garde de shift dans `arith.rs` (seules `/` et `%` sont gardées).

---

## Doublons

- **S4-1 ⊂ S2-1.** La garde de shift bornée à 64 (S4-1) est une manifestation de l'ignorance de largeur de `try_eval` (S2-1) ; le même fix (width-aware) les referme tous deux. Conservés séparés car S4-1 ajoute la nuance « shift poison non gardé côté codegen » absente du cœur de S2-1 (divergence de valeur sur `/`/`%`).
- **S3-2 (enum) ⊂ S2-1 (mécanique), disjoint en impact.** `eval_const_int` est un miroir AST de `try_eval` avec le même trou de largeur, mais l'impact diffère : pas de divergence runtime (le discriminant *est* la constante), seulement une question de sémantique de spec. Même fix de politique de largeur recommandé pour les deux.
- **S2-2 vs `is_pure_arith_leaf` partagé.** Le défaut est dans l'*usage drop* du peephole, pas dans le prédicat lui-même (sain pour `inline_trivial`/`inline_hint` qui *déplacent*). Ne pas « corriger » `is_pure_arith_leaf` globalement (régresserait l'inlining) ; introduire un prédicat droppable distinct.

---

## Synthèse priorisée

1. **S2-1 — const-fold ignore la largeur des opérandes (`int_eval/mod.rs`, `const_fold.rs`, `var_decl.rs`).** Miscompilation silencieuse : `(a*b)/c` et `(a<<k)>>k` typés étroits foldent vers une valeur ≠ runtime wrappant. Priorité #1 : c'est la dérive sema→binaire sans diagnostic. Fix : `try_eval` width-aware **ou** refus de fold sur overflow intermédiaire (option conservatrice recommandée, referme aussi `check_const_overflow`).

2. **S2-2 — peephole droppe une division trappante (`peephole.rs` + `predicates.rs`).** Perte d'un abort défini (div-by-zero / `INT_MIN/-1`) via `x*0→0`, `x%1→0`, `x&0→0`, `c?x:x→x`. Fix : prédicat « droppable » excluant `Div`/`Mod`, branché sur les seules réécritures qui erasent un opérande.

3. **S2-3 — globals entiers non range-checkés (`preregister_ids.rs`).** `i8 g = 1000;` tronque en silence, incohérent avec le chemin local (E0001). Fix : `limits::fits` + `const_int_overflow` dans `eval_const_expr`, mutualisé avec `var_decl`.

4. **S3-1 — substitution de const en position `AddrOf` (`const_fold.rs`).** `&const_local` → `AddrOf(IntLiteral)`, non-lvalue (à confirmer selon la surface). Fix : ne substituer qu'en position rvalue.

5. **S3-2 / S4-1 — largeur ignorée pour discriminants d'enum et garde de shift.** À traiter avec le fix de S2-1 (politique de largeur unique) ; impact propre faible.

**Note transversale :** S2-1, S3-2 et S4-1 partagent une racine unique — l'évaluation constante travaille en i64 et ne valide que la valeur finale, jamais les largeurs intermédiaires. Une décision de politique explicite (« évaluation width-aware mod 2^N par opérande » vs « refus sur tout overshoot intermédiaire ») devrait être prise une fois et appliquée à `try_eval`, `eval_const_int` (enum) et la garde de shift, puis documentée dans `int-eval.md`.

---

## Statut 2026-07-04

Passe de fix : **commit `08f5b1a7`** — « fix(sema): close three silent const-eval miscompiles ». Vérifié fichier par fichier.

- **S2-1 — const-fold ignore la largeur des opérandes → RÉSOLU** (`08f5b1a7`).
  `try_eval` est désormais width-aware : chaque opérande *imbriqué* passe par le nouveau `eval_operand`
  (`crates/axle_sema/src/hir_builder/int_eval/mod.rs:80-101`) qui `fits`-vérifie chaque résultat
  intermédiaire contre sa largeur d'opération (`ab.unified_ty` pour l'arithmétique, `expr.ty` pour
  shift/bitwise/négation) et abandonne le fold (`None`) au premier débordement. Seul le nœud le plus
  externe reste non-checké — la décision appartient au caller (`const_fold.rs:105,125`, `var_decl` →
  E0001). L'exemple `(100000*100000)/100000 : i32` ne folde plus vers `100000`. Test de non-régression :
  `int_fold_wrap_runtime.axle`.

- **S2-2 — peephole droppe une division trappante → RÉSOLU** (`08f5b1a7`).
  Nouveau prédicat `is_droppable_arith` (`crates/axle_sema/src/hir_passes/peephole.rs:256-267`) qui
  refuse tout sous-arbre contenant `ArithOp::Div | Mod` (récursif, attrape un `Div`/`Mod` plus profond),
  câblé **uniquement** sur les réécritures qui erasent un opérande (`peephole.rs:65` `c?x:x`, `:118`
  `x%1`, `:123`/`:126` `x*0`, `:148`/`:151` `x&0`). `is_pure_arith_leaf` (partagé avec l'inlining)
  reste inchangé. Test : `int_fold_div_zero_traps.axle`.

- **S2-3 — globals entiers non range-checkés → RÉSOLU** (`08f5b1a7`).
  L'éval des globals a été extraite dans `crates/axle_sema/src/hir_builder/passes/global_const_eval.rs`
  (sous le cap de fichier) ; l'arm `IntLiteral` appelle maintenant `int_eval::limits::fits` et pousse
  `SemanticError::const_int_overflow` sur débordement (`global_const_eval.rs:167-168`, négation foldée
  d'abord donc `i8 g = -128;` reste dans la plage). `i8 g = 1000;` déclenche désormais E0001, cohérent
  avec le chemin local. Test : `int_global_i8_overflow.axle`.

- **S4-1 — garde de shift bornée à 64 → RÉSOLU (subsumé par S2-1)** (`08f5b1a7`).
  Le fit-check width-aware de `eval_operand` (`int_eval/mod.rs:97`) contrôle le résultat de shift contre
  la largeur du type du nœud, donc `1_i32 << 40` (dont le résultat ne `fits` pas i32) annule le fold
  au lieu de le laisser passer sur la borne i64. Le commit note « This also tightens the shift-width guard ».

- **S3-1 — substitution de const en position `AddrOf` → RÉSIDUEL-latent (surface-gated).**
  `substitute_const_local` (`crates/axle_sema/src/hir_passes/const_fold.rs:95`) n'a **pas** été gardé
  contre le parent `AddrOf` par cette passe ; le trou reste tel que décrit. Latent tant que la surface
  Axle rejette la prise d'adresse d'un `const` entier local en amont. Corps conservé.

- **S3-2 — discriminant d'enum const-évalué en i64 → RÉSIDUEL négligeable.**
  `crates/axle_sema/src/hir_builder/type_def/enum_.rs` n'a pas été touché par `08f5b1a7` (dernier commit
  sur ce fichier : `484296a9`, sans rapport). `eval_const_int`/`apply_bin` évaluent toujours en i64 puis
  `fits(backing)`. Impact d'exécution nul (le discriminant *est* la constante gravée) ; reste une question
  de sémantique de spec. Corps conservé.

**Verdict refresh :** 4 findings RÉSOLUS (S2-1, S2-2, S2-3, S4-1), 2 RÉSIDUELS (S3-1 latent, S3-2 négligeable).
Rapport conservé pour les résiduels.
