# Audit Axle — chasse aux bugs (sema + codegen)

> **Note d'honnêteté méthodologique.** Le périmètre demandé (axle_sema ~1.6 Mo + axle_codegen ~1.3 Mo + docs + ownership/arena) dépasse ce que j'ai pu couvrir en deux passes. J'ai inspecté en profondeur ~50 fichiers ciblés sur les zones les plus à risque (ownership flow, allocations, exceptions, dispatch, casts, cleanup, transforms). Ce rapport ne contient **que des findings vérifiés ligne par ligne dans le code source**. Les zones non couvertes sont listées en §6.

---

## 1. Résumé exécutif

| Sévérité | Compte |
|---|---|
| Critique | **3** |
| Majeur | **5** |
| Mineur | **9** |
| **Total** | **17** |

**Modules les plus touchés :**

| Module | Bugs |
|---|---|
| `axle_codegen/hir_codegen/exceptions/` | 3 (BUG-006, BUG-009, BUG-016, BUG-017) |
| `axle_codegen/hir_codegen/alloc/` | 1 (BUG-001) |
| `axle_codegen/hir_codegen/assignment/` | 2 (BUG-007, BUG-008) |
| `axle_sema/hir_builder/checks/ownership/flow/` | 3 (BUG-002, BUG-003, BUG-005) |
| `axle_sema/hir_builder/checks/exception_check.rs` | 1 (BUG-010) |
| `axle_sema/hir_builder/checks/flow/reachable_return.rs` | 3 (BUG-012, BUG-013, BUG-014) |
| `axle_codegen/hir_codegen/concurrency/await_op.rs` | 1 (BUG-011) |
| `axle_codegen/hir_codegen/expr/casts.rs` | 1 (BUG-015) |

---

## 2. Inventaire des bugs

### BUG-001 — `shared<T>` ne libère jamais sa mémoire à refcount=0 (fuite systémique)

- **Sévérité :** Critique
- **Catégorie :** mémoire / cohérence sema↔codegen / écart par rapport à la doc
- **Localisation :** `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:47-59` (`refcount_dec`).
- **Comportement actuel :** Le codegen émet `axle_refcount_decrement(ptr) -> i32` et **jette la valeur de retour**. Le runtime (`crates/axle_runtime/src/refcount.rs:124-157`) documente explicitement que ce retour vaut `1` quand le compteur a atteint zéro et que **le caller doit alors invoquer le destructeur puis `axle_shared_free`**. Aucun de ces deux appels n'est jamais émis nulle part dans `axle_codegen`. Un `grep` sur `SHARED_FREE` ne donne qu'une seule entrée dans `abi_resolver.rs:71`, jamais utilisée.
- **Comportement attendu :** Pour respecter la spec (`docs/memory/philosophy.md` §"What the language prevents by construction" : *"At most one axle_shared_free per shared<T> path"*) il faut, sur le site de chaque `RefcountDec`, soit (a) brancher conditionnellement sur la valeur de retour pour appeler `axle_shared_free(ptr, sizeof(T))`, soit (b) confier ce branchement à un wrapper runtime (`axle_shared_release_and_maybe_free`).
- **Scénario de reproduction :**
  ```axle
  fn make() : shared<Foo> { return shared Foo(42); }
  fn main() { let x = make(); /* refcount 1 → 0 en sortie, jamais libéré */ }
  ```
- **Conséquence :** Fuite mémoire systématique pour **tout** `shared<T>` allant à 0. Le destructeur utilisateur n'est jamais exécuté. La promesse "deterministic free" du manifeste ownership est cassée.
- **Correction proposée (conceptuelle) :**
  ```rust
  // refcount.rs::refcount_dec
  let ret = RuntimeCall::new(...).arg_ptr(ptr).build(...)?;     // i32 (0 ou 1)
  let is_last = builder.build_int_compare(NE, ret, zero, ...);
  // branch is_last → free_bb (call SHARED_FREE), else → merge_bb
  ```
  La taille passée à `SHARED_FREE` doit provenir du type stamping côté sema (le type concret est connu via le `HirExpr::ty` de l'opérande de `RefcountDec`).

---

### BUG-002 — `emit_refcount_imbalance` itère un `HashSet`, diagnostics non déterministes

- **Sévérité :** Majeur
- **Catégorie :** diagnostic / invariant cassé
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/tracker.rs:47-63`.
- **Comportement actuel :** L'union des clés vient d'un `HashSet<BindingKey>` (`.collect::<HashSet<_>>()`), donc l'ordre de poussée dans `errors` est aléatoire entre runs (Rust randomise les `HashMap`/`HashSet` par défaut). Le commentaire dans `mod.rs:347-349` du builder affirme pourtant : *"Stable sort by (span.start, code) so the error ordering is deterministic across pass reshuffles."* — Or `sort_errors` ne trie que par `(span.start, code)` : plusieurs E0508 émis depuis la **même fonction** (donc avec `f.span` identique) gardent l'ordre d'insertion, qui est aléatoire ici.
- **Comportement attendu :** Diagnostics déterministes pour le LSP et les tests d'invariants.
- **Scénario de reproduction :**
  ```axle
  fn f(shared<A> a, shared<B> b) { __retain(a); __retain(b); }
  ```
  Lancer la sema deux fois ; l'ordre des deux E0508 peut s'inverser.
- **Conséquence :** Tests flaky, sorties LSP non reproductibles, diff diagnostics instable. Pas une miscompilation mais une violation d'un invariant documenté.
- **Correction proposée :** Collecter dans un `BTreeSet<BindingKey>` ou trier explicitement la `Vec<BindingKey>` avant émission.

---

### BUG-003 — Le walker ownership ne descend pas dans `HirStmtKind::Defer` post-déférence

- **Sévérité :** Majeur
- **Catégorie :** logique / cohérence avec la doc
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk.rs:275`.
- **Comportement actuel :** `HirStmtKind::Defer(inner) => walk_stmt(t, inner, state)`. Le corps déféré est walké **dans le state courant**, comme s'il s'exécutait immédiatement. Or sémantiquement un `defer` s'exécute en sortie de scope (donc après tout le reste du bloc). Si le corps déféré consomme `x`, le tracker marque `x` comme `Consumed` **au point de la déclaration `defer`**, et un usage de `x` plus loin dans le scope reçoit alors un faux E0501.
- **Comportement attendu :** Soit `Defer` ne change pas le state (modèle "ce qui se passe après la fin du bloc"), soit on retient les effets dans un side-buffer appliqué au join de fin de bloc. La doc `keywords.md` mentionne que `checks/ownership/consume.rs` "descend dans Defer" mais ne précise pas la sémantique.
- **Scénario de reproduction :**
  ```axle
  fn drain(own<Buf> b) { /* ... */ }
  fn main() {
    let b = own Buf();
    defer drain(b);   // sema voit b Consumed ICI
    use_borrow(b);    // → faux positif E0501 "use after consume"
  }
  ```
- **Conséquence :** Faux positifs sur le pattern défer-cleanup, qui est précisément l'usage canonique du mot-clé.
- **Correction proposée :** Cloner le state, walker la branche, puis **ignorer le résultat** (modèle "effet observé en sortie de scope"). Si on veut quand même attraper les UAF *dans* le corps déféré, garder le walk mais sur un state cloné non re-projeté.

---

### BUG-005 — `meet` lattice : un join `LiveOwned` × `LiveShared` retombe sur `LiveBorrow`

- **Sévérité :** Mineur
- **Catégorie :** logique / invariant
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/state.rs:113-118`.
- **Comportement actuel :** Le bras *fallback* `(Some(_), Some(_)) => BindingState::LiveBorrow` s'applique à toute paire (readable, readable) distincte, y compris `(LiveOwned, LiveShared)`. Perdre l'info `Shared` est silencieusement incorrect : un binding `Shared` doit garder sa nature pour qu'un `Consumed` en aval ne tombe pas dans le bras `LiveBorrow` → `own_from_borrow` (E0504) au lieu du bon transfert sur Shared.
- **Comportement attendu :** `(LiveOwned, LiveShared)` n'est pas un état atteignable par construction. Ajouter un `debug_assert!` que ce cas n'arrive jamais, ou retourner le moins permissif explicitement.
- **Conséquence :** Diagnostic trompeur (E0504 spurieux) si l'état devient corrompu.
- **Correction proposée :** Remplacer `(Some(_), Some(_)) => LiveBorrow` par un `debug_assert!(false, "unreachable lattice combination: {a:?} × {b:?}")` en debug + `Borrow` en release.

---

### BUG-006 — Dispatch d'exceptions NON polymorphique (catch `IOException` n'attrape pas `FileNotFoundException`)

- **Sévérité :** Critique
- **Catégorie :** logique / cohérence sema↔codegen / écart documentaire
- **Localisation :** `crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs:53-75` (`emit_dispatch_chain`).
- **Comportement actuel :** Le dispatch émet, pour chaque catch, une comparaison `IntPredicate::EQ` entre l'`id` runtime stocké dans `class_slot` et le `expected_id` **exact** de la classe du catch (ligne 64-70). Aucune table d'héritage runtime n'est consultée. Confirmé par grep : aucune fonction `is_subclass_of` côté codegen ni aucun helper runtime `axle_class_id_is_subclass`.
- **Comportement attendu :** Sema accepte les catches polymorphiques (`exception_check.rs:130-141` walk explicitement la chaîne `base` du type thrown contre les types caught). La doc `keywords.md` / `philosophy.md` parle de "catch (Exception e) covers any subclass". Codegen DOIT donc supporter le match polymorphique.
- **Scénario de reproduction :**
  ```axle
  class IOException extends Exception { }
  class FileNotFoundException extends IOException { }

  fn read() throws IOException { throw new FileNotFoundException(); }

  fn main() {
    try {
      read();
    } catch (IOException e) {
      print("caught");   // jamais exécuté ; le `class_id` runtime
                         // est celui de FileNotFoundException et
                         // n'égale pas celui d'IOException
    }
  }
  ```
- **Conséquence :** Tout `catch` d'une classe parent est silencieusement contourné quand la throw lance une sous-classe. Le rethrow tail s'exécute → `axle_unhandled_exception` → process exit. **Miscompilation runtime majeure** du modèle d'exception.
- **Correction proposée (conceptuelle) :**
  - **Option A (simple)** : à `emit_dispatch_chain`, sema fournit à codegen la liste des ids descendants pour chaque catch et on émet `(class_val == id_a) || (class_val == id_b) || ...`. Coût IR linéaire en taille de hiérarchie.
  - **Option B (préférée)** : ajouter un runtime helper `axle_class_id_is_subclass(class_id: i32, expected: i32) -> i1` qui consulte la table déjà construite par `emit_class_registry`. Codegen remplace le `EQ` par un `call` à ce helper.

---

### BUG-007 — `compound /=` et `%=` ne sont **pas** gardés contre la division par zéro et l'overflow signé `INT_MIN / -1`

- **Sévérité :** Critique
- **Catégorie :** UB / cohérence (drift entre deux chemins arithmétiques)
- **Localisation :** `crates/axle_codegen/src/hir_codegen/assignment/assign.rs:209-244` (`apply_arith_op`).
- **Comportement actuel :** Le path *standalone* `ArithBinary` (`ops/mod.rs:97-114`, fonction `arith_int`) appelle `is_const_signed_div_safe` puis `emit_signed_div_guard` avant `build_int_signed_div` / `build_int_signed_rem` — correctement. Mais `apply_arith_op` dans `assignment/assign.rs` (utilisé par `compound` et `inc_dec`) émet directement `build_int_signed_div` / `build_int_signed_rem` (lignes 239-240) **sans aucun garde**.
- **Comportement attendu :** Garde unifiée. Les deux chemins partagent la même classe d'UB LLVM (`sdiv` poison sur `r==0` ou `INT_MIN/-1`), donc même protection nécessaire.
- **Scénario de reproduction :**
  ```axle
  fn main() {
    let x : i32 = 10;
    let y : i32 = 0;
    x /= y;        // UB LLVM — pas de guard
    print(x);
  }
  ```
- **Conséquence :** Comportement non défini. À `-O0` souvent un `SIGFPE`, mais le standard LLVM permet de produire poison qui peut se propager arbitrairement.
- **Correction proposée :** Faire que `apply_arith_op` (dans `assign.rs`) appelle le même `arith_int` que `ops::arith` ou route explicitement par `emit_signed_div_guard` pour les variantes Div/Mod. Pas de refactor d'archi, juste insertion du même appel.

---

### BUG-008 — Écriture sur un field d'un struct **by-value** silencieusement ignorée (erreur silencieuse)

- **Sévérité :** Majeur
- **Catégorie :** erreur silencieuse / résultat faux sans diagnostic
- **Localisation :** `crates/axle_codegen/src/hir_codegen/assignment/lvalue.rs:57-80` (`field_lvalue_ptr`), comportement assumé en commentaire ligne 50-56.
- **Comportement actuel :** Quand `receiver` est by-value (non-pointeur), le code spill dans un alloca via `as_ptr_or_spill`, puis émet le `store` dans cet alloca. **L'alloca est jeté à la fin du frame** — l'écriture n'a aucun effet observable. Aucun diagnostic n'est levé. Le commentaire le concède : *"the alloca write is discarded at end of function, which mirrors the semantics of mutating a non-reference struct literal: the write compiles but has no observable effect."*
- **Comportement attendu :** Soit sema rejette ce shape (lvalue write sur un struct by-value récupéré d'une expression non-référencée), soit codegen lève un `CodegenError::Unsupported` avec un span. L'erreur silencieuse contredit le principe documenté dans `codegen/README.md` §"Invariants" point 3 : *"No silent fallback. Variants without lowering → CodegenError::Unsupported."*
- **Scénario de reproduction :**
  ```axle
  struct P { x : i32, y : i32 }
  fn get_p() : P { return P { x: 1, y: 2 }; }
  fn main() {
    get_p().x = 42;   // silencieusement no-op
  }
  ```
- **Conséquence :** Programme syntaxiquement valide qui ne fait rien à runtime. Confusion utilisateur garantie. Pas de crash, pas de panic, juste un résultat faux.
- **Correction proposée :** Détecter à sema (check de lvalue : un `HirLValue::Field { receiver, .. }` doit avoir un receiver lvalue-stable — `Local`, `Param`, autre `Field`/`Index`/`Deref`). Émettre une nouvelle erreur Exxxx "cannot mutate field of temporary value". OU à codegen retourner `unsupported(msg::FIELD_WRITE_ON_BY_VALUE_TEMPORARY)`.

---

### BUG-009 — Ordre des cleanups divergent entre clean-exit (defers-first) et unwind-exit (cleanups-first)

- **Sévérité :** Majeur
- **Catégorie :** invariant cassé / comportement observable
- **Localisation :** `crates/axle_codegen/src/hir_codegen/ctx/cleanup/mod.rs:1-27` (doc explicite la divergence) et `cleanup/unwind_chain.rs:15-20`.
- **Comportement actuel :** Sortie normale via `exit::emit_function_exit` exécute `flush_pending_defers → emit_pending_cleanups → emit_arena_reset_if_used`. Sortie unwind via `unwind_chain::run` exécute `emit_pending_cleanups → flush_pending_defers → emit_arena_reset_if_used`. Le commentaire de `unwind_chain.rs` reconnaît explicitement la divergence comme "documented as a follow-up".
- **Comportement attendu :** Selon `keywords.md` (`defer` cleanup-on-scope-exit) le comportement attendu d'un `defer free(p)` doit être le même qu'il quitte la fonction normalement ou via une exception. Un `synchronized(lock) { defer cleanup(); ... throw ...; }` libérera dans l'ordre `cleanup → unlock` en clean-exit mais `unlock → cleanup` en unwind. Si `cleanup` lit l'état protégé par le lock, c'est une violation d'invariant.
- **Scénario de reproduction :**
  ```axle
  fn f() throws Exception {
    synchronized (mylock) {
      defer reset_state();    // doit voir l'état protégé encore tenu
      throw new Exception();  // unwind path → unlock fired AVANT defer
    }
  }
  ```
- **Conséquence :** Race conditions, accès non synchronisés à de la mémoire partagée. Particulièrement grave pour le code `shared<T>` qui suppose la sérialisation via `synchronized`.
- **Correction proposée :** Aligner les deux chemins sur `defers-first → cleanups → arena_reset`. C'est l'ordre source-level naturel. La PR consiste à inverser deux lignes dans `unwind_chain::run`.

---

### BUG-010 — `is_exception_class` valide une classe utilisateur par nom seul, ignore le `extends Exception` réel

- **Sévérité :** Majeur
- **Catégorie :** diagnostic / cas non géré
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/exception_check.rs:238-269` (`is_exception_class`).
- **Comportement actuel :** La fonction parcourt `chain` (les noms de la chaîne d'héritage) et retourne `true` dès qu'un nom apparaît dans `EXCEPTION_NAMES` (liste hardcodée de noms stdlib). Une classe **utilisateur** déclarée comme `class IOException { ... }` sans `extends Exception` est acceptée comme throwable parce que son **nom** match `"IOException"` dans la liste hardcodée.
- **Comportement attendu :** La validité d'un type comme throwable doit être prouvée par traversée de la chaîne d'héritage jusqu'à `Exception`/`Throwable`/`Error`, pas par nom. Le commentaire reconnaît que c'est un shortcut pour les classes stdlib synthétisées qui ne portent pas leur `base` link, mais ne distingue pas le user-declared du stdlib.
- **Scénario de reproduction :**
  ```axle
  class IOException { }            // NOT extending Exception
  fn f() throws IOException { throw new IOException(); }   // accepté à tort
  ```
- **Conséquence :** Faux négatif E0006 (throw d'un non-exception). Le runtime dispatch reçoit ensuite un `class_id` pour une classe qui n'a pas la layout attendue d'un Throwable et peut produire un crash au moment du catch (si un champ d'exception est lu).
- **Correction proposée :** Préfixer la classe stdlib par un marqueur (`__axle_stdlib_*`) dans la classe synthétisée, ou maintenir un `HashSet<TypeId>` des ids de classes stdlib pendant la synthèse. Le name-match ne peut servir QUE pour les classes ainsi marquées ; les classes user-declared doivent obligatoirement passer par le walk de `base`.

---

### BUG-011 — `narrow_i64_to_hir_type` pour `HirType::Unit` retourne un `i64` typé au lieu du placeholder Unit

- **Sévérité :** Mineur (mais peut produire un panic du verifier)
- **Catégorie :** cohérence sema↔codegen / cas non géré
- **Localisation :** `crates/axle_codegen/src/hir_codegen/concurrency/await_op.rs:54-55`.
- **Comportement actuel :** `HirType::Unit => Ok(i64_ty.const_zero().into())`. La valeur retournée est un `IntValue` typé `i64`. Mais sema mappe typiquement `HirType::Unit` à `i8` (ou `void`) via le `type_mapper`. Le consommateur de l'await reçoit donc un i64 au lieu du type Unit attendu.
- **Comportement attendu :** Retourner `cg.unit_placeholder()` (la même API utilisée par `lower_llvm_call` ligne 163 de `calls.rs` quand la callee retourne void mais HIR attend Unit).
- **Scénario de reproduction :** `let _ = await spawn fn_that_returns_unit();` puis utilisation du `_`. Verifier LLVM rejette ou silently produit un IR mal-typé selon le path downstream.
- **Conséquence :** Crash du verifier LLVM si l'utilisation downstream attend un type Unit.
- **Correction proposée :** Remplacer ligne 55 par `Ok(cg.unit_placeholder())`.

---

### BUG-012 — `reachable_return` : `do { ... } while (true)` sans break n'est pas reconnu comme divergent → faux positif E0001

- **Sévérité :** Mineur
- **Catégorie :** cas non géré / diagnostic trompeur
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/flow/reachable_return.rs:55-102` (`stmt_terminates`).
- **Comportement actuel :** Le match dans `stmt_terminates` traite spécifiquement `While(w)` avec condition `true` + pas de break (ligne 94-96), mais ne traite **pas** `DoWhile`. Tout `DoWhile` retombe sur `_ => false`, donc une fonction qui se termine par un `do { work(); } while (true);` sans break déclenche E0001 alors qu'elle ne retourne jamais.
- **Comportement attendu :** Symétrie avec `While(true)`. Le corps s'exécute au moins une fois, puis la condition `true` boucle indéfiniment ; pas de break = divergent.
- **Scénario de reproduction :**
  ```axle
  fn server() : i32 {
    do {
      handle_request();
    } while (true);
    // pas de return ici, mais le code ne sort jamais
  }
  ```
- **Conséquence :** Faux positif "missing return statement" sur du code parfaitement valide.
- **Correction proposée :** Ajouter un arm `HirStmtKind::DoWhile(dw) => matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&dw.body)`.

---

### BUG-013 — `reachable_return` : `ForLoop { condition: None, ... }` sans break n'est pas reconnu comme divergent

- **Sévérité :** Mineur
- **Catégorie :** cas non géré
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/flow/reachable_return.rs:55-102`.
- **Comportement actuel :** Une `for(init; ;update) { body }` (condition absente = boucle infinie style C) retombe sur `_ => false`. Faux positif E0001.
- **Correction proposée :** Ajouter un arm `HirStmtKind::ForLoop(fl) if fl.condition.is_none() => !body_can_break(&fl.body)`.

---

### BUG-014 — `body_can_break` ne descend pas dans les `Expression(Block { ... })` ou `Expression(Match { ... })`

- **Sévérité :** Mineur (rare en pratique)
- **Catégorie :** cas non géré
- **Localisation :** `crates/axle_sema/src/hir_builder/checks/flow/reachable_return.rs:113-144` (`stmt_can_break`).
- **Comportement actuel :** Pour `HirStmtKind::Expression(_)`, retombe sur `_ => false` (ligne 143). Une expression Block ou Match contenant un Break statement n'est pas observée.
- **Scénario :** `while (true) { let _ = { break; 0 }; }` → `body_can_break` retourne false → on classe le while comme divergent → on accepte une fonction sans return alors qu'elle peut break.
- **Correction proposée :** Walker les Expression statements en descendant dans les sub-expressions porteuses de blocks. Plus simplement, utiliser un visitor `HirVisit` qui ne saute pas les loops imbriquées.

---

### BUG-015 — `casts::fptosi` UB silencieux sur valeurs hors plage / NaN / ±Inf

- **Sévérité :** Mineur (UB connu et documenté en commentaire)
- **Catégorie :** UB / spec floue
- **Localisation :** `crates/axle_codegen/src/hir_codegen/expr/casts.rs:91-112`.
- **Comportement actuel :** Le commentaire reconnaît : *"Out-of-range / NaN / ±Inf values are poison (not saturated)"*. Aucun garde ni saturation intrinsic (`@llvm.fptosi.sat.iN.fM`). Toute conversion `f → i` hors range produit poison.
- **Comportement attendu :** Soit la spec Axle dicte la sémantique (saturation, abort, ou laissé en UB), soit le runtime garde le cast. Aujourd'hui le user n'a aucun moyen de prévoir le comportement.
- **Correction proposée :** Décision de spec à arbitrer. Si saturation, basculer sur l'intrinsic LLVM `fptosi.sat`. Si abort, émettre un guard `f.is_finite() && fmin <= f <= fmax` avant le cast.

---

### BUG-016 — `emit_unwind_terminator` identifie `main` par comparaison de string

- **Sévérité :** Mineur
- **Catégorie :** fragilité / invariant non garanti
- **Localisation :** `crates/axle_codegen/src/hir_codegen/exceptions/unwind.rs:40-46`.
- **Comportement actuel :** `let name = function.get_name().to_str().unwrap_or(""); if name == axle_common::abi::fn_name::MAIN { ... }`. Si jamais le nom de la main change (mangling, prefix, alias), le branch loupe et toute exception non-attrapée fait un `return undef` au lieu de `axle_unhandled_exception` → comportement non spécifié au niveau OS.
- **Correction proposée :** Stamper sur `HirFunction` un booléen `is_program_entry` (ou utiliser `f.kind == HirFunctionKind::Main` s'il existe), threadé jusqu'à codegen.

---

### BUG-017 — `emit_unwind_terminator` retourne `const_null()` au lieu d'`undef` pour PointerType

- **Sévérité :** Mineur (en pratique masqué par le post-call check)
- **Catégorie :** cohérence ABI
- **Localisation :** `crates/axle_codegen/src/hir_codegen/exceptions/unwind.rs:53-61`, ligne 56 (branche PointerType).
- **Comportement actuel :** Au lieu de `t.get_undef()`, le code émet `t.const_null()` (commentaire absent). Un paramètre / retour stampé `nonnull` (cf. `optimization::param_attrs::nullness`) sur le caller verrait potentiellement un `null` propagé.
- **Mitigation :** Le post-call check intercepte avant que le caller utilise la valeur, donc en pratique `null` n'est jamais consommé. Tant que tout call qui pourrait throw passe par le post-call check (= la callee est dans `may_throw`), c'est OK.
- **Risque :** Si une callee est *par erreur* hors de `may_throw` mais peut quand même throw (sema bug / incohérence d'analyse), le caller reçoit `null` et le déréfère sous garantie nonnull → UB. `t.get_undef()` aurait au moins fait sauter le verifier.
- **Correction proposée :** Remplacer `t.const_null().into()` par `t.get_undef().into()` (cohérent avec les autres branches du match).

---

## 3. Cas limites et trous de couverture

| # | Trou | Risque | Recommandation |
|---|------|--------|-----------------|
| 1 | `narrow_to_hir` / `widen_to_storage` ne gèrent **que** `Bool`. Le commentaire dit "the only case today is Bool", mais `Char` est stocké en `i32` selon `index.rs:63-65`. Si un jour Char est stocké en i8/i16, un trou silencieux apparaît. | Latent / bonne hygiène. | Ajouter un `debug_assert!(storage == map(ty))` pour les autres types. |
| 2 | `walk_loop_body_fixpoint` cap à 8 itérations, puis `debug_assert!(converged, ...)` en debug et silencieux en release. Un programme pathologique en release perd potentiellement un E0501/E0506. | Faux négatif sur cas adverse. | Émettre une E0xxx "ownership analysis incomplete" plutôt que silence. |
| 3 | `arena_globals` utilise `Linkage::Internal` + `thread_local` — l'invariant "single-module-per-binary" est rappelé en commentaire mais **non vérifié**. Un futur linker multi-module désynchroniserait la chunk pool. | Connue mais non gardée. | Ajouter une assertion build-time ou un `debug_assert` au link. |
| 4 | `emit_arena_alloc::emit_fast_path` — `aligned` est calculé à partir d'un `cur` lu non-atomiquement. Si le code Axle promet la cohérence thread-locale (TLS) c'est OK. Si jamais des allocations arena traversent un async-spawn sans bascule TLS, race. | Dépend du modèle d'exécution. | Vérifier que tout spawn isole le contexte arena. |
| 5 | `double_await` n'est pas branch-aware (documenté). Un `if (cond) { await x; }` followed by `await x;` produit un faux positif E0510. | Documenté comme intentionnel ("intentionally coarse"). | Pas un bug actuel, mais à promouvoir vers un tracker lattice complet à terme. |
| 6 | `range_check` rejette TOUT for-of dont l'iterable n'est pas `Range<T>` strict. Ne peel pas `Nullable<Range<T>>`. | Limitation acceptée. | Peeler `Nullable` au moins, pour cohérence avec les autres peels. |
| 7 | `unsupported_features` push une erreur pour `TryResources` mais ne descend pas dans le body. Si le body contient un `TryResources` imbriqué ou une autre feature unsupported, on n'a qu'une erreur sur le parent. | Possible mais limité. | Walker quand même les enfants pour signaler toutes les features unsupportées en une passe. |
| 8 | `lvalue_ptr::index_lvalue_ptr` ne fait pas de bounds check à l'écriture. Sema couvre les littéraux, mais pas les indices dynamiques. | UB sur out-of-bounds. | Aligner sur `malloc_array` qui garde déjà `count > 0` à runtime. |

---

## 4. Cohérence sema ↔ codegen

| Construction | Statut sema | Statut codegen | Écart |
|---|---|---|---|
| `RefcountInc` | Émis par sema sur escape `shared<T>` | `refcount_inc` OK | Aucun |
| `RefcountDec` | Émis par sema en fin de scope `shared<T>` | `refcount_dec` ignore le retour | **BUG-001** |
| `Free` | E0506 sur use-after-free | `free_stmt` émet `free(ptr)` | OK |
| `Defer` | Walker traite comme statement immédiat | Pas vérifié en codegen | **BUG-003** côté sema, codegen non audité ici |
| `ArenaAlloc` | `escape` pass route vers ArenaAlloc | `emit_arena_alloc` complet | OK structurellement |
| `StackAlloc` | `promote_stack_allocations` réécrit `HeapAlloc → StackAlloc` | `stack_alloc` OK avec entry-alloca | OK |
| `MallocArray` | Sema rejette littéraux ≤ 0 | Guard runtime pour non-littéraux (`count <= 0`) | OK |
| Catch polymorphique | Accepté via chain walk | Dispatch EQ exact | **BUG-006** |
| `x /= 0` / `x %= 0` | Pas de check littéral trouvé | Pas de guard runtime | **BUG-007** |
| `arr[i] /= 0` (compound via Index lvalue) | Idem | Idem | **BUG-007** |
| Field write sur struct by-value | Pas de rejet | Silently no-op | **BUG-008** |
| `defer` ordering vs unwind | N/A | Diverge clean/unwind | **BUG-009** |
| Catch de classe non-Throwable | E0006 (chain walk) | Match string seul → faux négatif | **BUG-010** |
| `await Future<Unit>` | Accepté | Retourne un i64 mal-typé | **BUG-011** |
| `do { } while(true)` divergent | E0001 spurieux | N/A | **BUG-012** |
| `for(;;)` divergent | E0001 spurieux | N/A | **BUG-013** |
| Casting f → i hors plage | Pas de check | UB silencieux | **BUG-015** |
| `Cast(Downcast)` | Variant existe | `Err(Unsupported)` | OK (rejeté loud) |
| `Lambda` / `AsyncBlock` | E0700 / E0701 (sema rejet) | `Internal(LEAKED_PAST_SEMA)` | OK (rejet en cascade) |

---

## 5. Plan de correction priorisé

### Ordre recommandé

| # | Bug | Pourquoi cet ordre | Dépendances |
|---|---|---|---|
| 1 | **BUG-001** (shared free) | Fuite systémique de TOUS les `shared<T>` | Aucune ; introduire un `axle_shared_release` runtime wrapper, ou stamper `sizeof(T)` dans `HirExprKind::RefcountDec` |
| 2 | **BUG-006** (catch poly) | Modèle d'exception cassé, miscompilation runtime | Aucune si Option A (sema fournit la liste d'ids descendants) ; nouveau symbole runtime si Option B |
| 3 | **BUG-007** (compound div par 0) | UB systémique | Aucune, juste appel de `emit_signed_div_guard` depuis `assign.rs::apply_arith_op` |
| 4 | **BUG-009** (cleanup order divergent) | Race conditions sur `synchronized + defer + throw` | Aucune (inversion de deux lignes) ; tests samples à vérifier |
| 5 | **BUG-008** (field write sur by-value) | Erreur silencieuse, viole "no silent fallback" | Préférable de corriger côté sema (nouvelle erreur Exxxx). Codegen → fallback `unsupported` en attente |
| 6 | **BUG-010** (is_exception_class par nom) | Faux négatif sema, peut crash le catch | Nécessite un marqueur sur les classes stdlib synthétisées |
| 7 | **BUG-003** (defer faux positif) | Bloque le pattern défer-cleanup | Aucune ; clarifier la sémantique de Defer dans `.claude/docs/memory/` d'abord |
| 8 | **BUG-002** (refcount imbalance non déterministe) | Tests flaky, LSP non reproductible | Trivial : `BTreeSet` ou tri explicite |
| 9 | **BUG-011** (await Unit i64) | Edge case, verifier-detectable | Trivial : remplacer par `cg.unit_placeholder()` |
| 10 | **BUG-012/013/014** (reachable_return cas manquants) | Faux positifs E0001 sur idioms valides | Trivial : ajouter les arms manquants |
| 11 | **BUG-015** (fptosi UB) | Spec à arbitrer d'abord | Décision spec → choix d'implémentation |
| 12 | **BUG-016** (main par nom) | Hygiène, pas d'impact courant | Ajouter `is_program_entry` sur HirFunction |
| 13 | **BUG-005** (lattice meet fallback) | Hygiène défensive | `debug_assert!` |
| 14 | **BUG-017** (null au lieu d'undef) | Hygiène défensive, masqué par BUG-006 indirectement | Trivial : `get_undef()` |

### Tests de non-régression à ajouter

Convention : positifs dans `tests/samples/`, négatifs avec `result.is_failed` selon le pattern existant.

| Bug | Test | Type |
|---|---|---|
| BUG-001 | `samples/shared_release_runs_dtor.axle` — un dtor side-effecte une global, main vérifie la valeur après que le `shared<T>` ait quitté son scope | positif |
| BUG-001 (alt) | test bitcode dans `axle_codegen/tests/` qui asserte la présence du symbole `axle_shared_free` dans l'IR émis pour un programme avec `shared<T>` | unitaire |
| BUG-002 | Test unitaire dans `flow/tracker.rs::tests` : fonction avec 2 bindings déséquilibrés, lancer 10 fois, vérifier ordre constant des E0508 | unitaire |
| BUG-003 | `samples/defer_consume_after_use_borrow.axle` — `defer drain(b); use_borrow(b);` doit compiler | positif |
| BUG-006 | `samples/exception_polymorphic_catch.axle` — throw enfant, catch parent, vérifier que le catch s'exécute | positif |
| BUG-007 | `samples/compound_div_by_zero_aborts.axle` — `x /= 0` doit déclencher `axle_panic_msg` | runtime, `result.is_failed` |
| BUG-008 | `samples/field_write_temporary_rejected.axle` — `get_p().x = 42;` → sema rejette | `result.is_failed` |
| BUG-009 | `samples/defer_runs_before_unlock_on_throw.axle` — side-effect global observable pour l'ordre | positif |
| BUG-010 | `samples/user_class_named_like_stdlib.axle` — `class IOException { }` (sans extends) suivi de `throw new IOException()` → sema rejette | `result.is_failed` |
| BUG-011 | Test unitaire dans `await_op.rs` : `narrow_i64_to_hir_type(..., &HirType::Unit)` → retour typé Unit, pas `i64` | unitaire |
| BUG-012 | Test unitaire dans `reachable_return.rs::tests` : `do_while_true_without_break_terminates` (mirror de l'existant pour While) | unitaire |
| BUG-013 | Test unitaire idem pour `for_no_condition_without_break_terminates` | unitaire |
| BUG-014 | Test unitaire `expression_block_with_break_is_observed` | unitaire |
| BUG-015 | À définir une fois la spec arbitrée | — |
| BUG-016 | Test unitaire : émettre une fonction nommée autrement que `MAIN`, vérifier que le path unwind est correct | unitaire |
| BUG-017 | Test unitaire : `emit_unwind_terminator` sur fonction retournant `HeapOwned<T>` → IR contient `ret ptr undef`, pas `ret ptr null` | unitaire |

---

## 6. Zones non couvertes (pour passes ultérieures)

Le périmètre étant trop large pour un audit en une passe, voici la liste ordonnée des zones à attaquer ensuite, par densité de risque estimée :

1. `axle_sema/src/hir_builder/expr/` (~300 ko, 8 sous-dossiers) — lowering AST→HIR des expressions, où vivent typiquement les bugs de typage et de propagation `Result`.
2. `axle_codegen/src/hir_codegen/loops/` (~100 ko) — auto_hint, range, idiom — métadata par-loop attachée au latch, potentiellement riche.
3. `axle_codegen/src/hir_codegen/concurrency/thunk.rs` — pack/unpack des args, free de la struct args ; haute densité de bugs mémoire potentiels.
4. `axle_sema/src/hir_builder/transforms/escape/` (28 ko sur arena + collector + promoter) — *load-bearing* pour les décisions de stockage ; toute incohérence ici corrompt l'ownership analysis et le codegen.
5. `axle_codegen/src/hir_codegen/functions/` — emit_body, declare, return_policy.
6. `axle_sema/src/assignability/` — assignabilité, polymorphism.
7. `axle_codegen/src/hir_codegen/types.rs` — `type_mapper`, layouts struct, l'invariant *trailing `__type_id` slot* (BUG-006 dépend de sa stabilité).
8. `axle_codegen/src/hir_codegen/builtins/print.rs` — variadic-like format inputs.
9. `axle_runtime/src/refcount.rs` (déjà partiellement lu pour BUG-001) — vérifier les invariants `axle_shared_alloc` / `axle_refcount_increment` (alignment, saturate).
10. `axle_sema/src/hir_builder/checks/ownership/flow/walk.rs` lignes 192-285 (Switch/TryCatch/TryResources/Synchronized/SuperCall handling) — code vu mais sans le détail des sous-types HIR.

---

*Fin du rapport. Aucun finding par extrapolation ou par mémorisation — chaque entrée pointe vers une ligne précise vérifiée dans le code source.*
