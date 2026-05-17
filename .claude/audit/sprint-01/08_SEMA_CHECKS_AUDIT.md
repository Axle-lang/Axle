# SEMA_CHECKS_AUDIT — Axle compiler (v2)

> **Closed in dev sprint** :
> - **C4** (`while (true)` sans break = divergent dans `reachable_return`) — `71462158`
> - **D2** (bounds propagate mirror form `N < i`) — `c67fbf11`
> - **D3** (bounds propagate equality narrowing `i == N`) — `c67fbf11`
> - **E1.defer** (ownership walker descend dans Defer body) — `9871081c`
>
> Les sections détaillées restent pour traçabilité.

> **Périmètre** : checks sémantiques manquants, incomplets ou mal-ordonnés dans `crates/axle_sema/`. Inclut type checking, exception checking, flow analysis, range/bounds, ownership flow, generics/inheritance, stdlib metadata, analyses cross-pass, diagnostics quality, dead error codes.
>
> **Version 2** : audit v1 + précisions sur E1/E5 vs MEMORY, ajout de items cross-références BUGS et HIR_OPT.

---

## 1. Résumé exécutif

### Compteurs par catégorie

| Cat. | Sujet | S1 | S2 | S3 | S4 | ! | Total |
|------|-------|---:|---:|---:|---:|---:|-----:|
| A | Type checking | 1 | 4 | 4 | 4 | 0 | 13 |
| B | Exception checking | 1 | 3 | 4 | 1 | 0 | 9 |
| C | Flow analysis & reachability | 3 | 4 | 4 | 0 | 0 | 11 |
| D | Range / Bounds | 1 | 3 | 4 | 1 | 0 | 9 |
| E | Ownership flow | 2 | 1 | 6 | 2 | 0 | 11 |
| F | Generics / Inheritance | 0 | 2 | 3 | 1 | 0 | 6 |
| G | Stdlib metadata / handles | 0 | 1 | 3 | 1 | 0 | 5 |
| H | Multi-pass interactions | 0 | 2 | 1 | 0 | 0 | 3 |
| I | Analyses raffinement | 0 | 1 | 5 | 1 | 0 | 7 |
| J | Dead error codes / unimplemented | 0 | 0 | 0 | 4 | 4 | 8 |
| K | Diagnostics quality | 0 | 1 | 4 | 4 | 4 | 13 |
| **Total** | | **8** | **22** | **38** | **19** | **8** | **95** |

Légende sévérité : S1 critique (correctness), S2 erreur structurelle, S3 warning, S4 info, **!** = dead/désync code.

### Top-10 actions prioritaires

1. **C1-C3** `reachable_return` ignore Switch/Match/TryCatch — S1 — fixe l'analyse de terminaison
2. **E1** Ownership tracker ne walks pas Throw/TryCatch — S1 — dual de MEMORY E-01
3. **A1** Coercion lossy i64→i32 en Return/CallArg/Ternary — S1
4. **D1** Bounds infer ne supporte que Add/Sub/Mul — S1 — débloque HIR_OPT D.1/D.2
5. **B1** `throw <non-class>` accepté silencieusement — S1
6. **E5** `apply_call_consume` ne couvre que Function — S1 — dual de MEMORY E-02
7. **C5** Pas de definite-assignment check — S1
8. **A6** Type narrowing `if (x is Foo)` incomplet — S2
9. **C9** Match exhaustiveness limitée à bool — S2
10. **B5** `is_checked` est name-allowlist au lieu de base-walk — S2

### Cross-references avec autres audits

| SEMA item | Cross-référence |
|-----------|-----------------|
| E1 ownership Throw/TryCatch | MEMORY E-01, BUGS E-01 |
| E2 Defer | MEMORY E-04, BUGS D-04 |
| E3 Synchronized | MEMORY E-05, BUGS E-02 |
| E4 SuperCall | MEMORY E-03 |
| E5 apply_call_consume | MEMORY E-02 |
| D1 Div/Mod/Shift | BUGS A-13, HIR_OPT D.2 (BCE) |
| C1-C3 reachable_return | BUGS D-07 partiel |
| A6 type narrowing | (autonome) |
| H1 may_throw transitive | BUGS D-06 |

---

## 2. Catégorie A — Type checking

### A1 — Coercion implicite lossy en `Return`/`CallArgument`/`Ternary` — **S1**

**Site** : `crates/axle_sema/src/assignability/mod.rs::numeric_assignable`

**Cause** : la fonction distingue `AssignableContext::Initialize` (cas `let x: i32 = ...`) mais ne le fait PAS pour Return / CallArgument / Ternary, ce qui accepte un i64 → i32 silencieusement dans ces 3 cas.

**Repro** :
```axle
fn foo(): i32 {
    let x: i64 = 1_000_000_000_000;
    return x;   // ← lossy, accepté silencieusement
}
```

**Fix** :
```rust
pub enum AssignableContext {
    Initialize,
    Assign,
    Return,         // ← treated lossy-strict
    CallArgument,   // ← idem
    Ternary,        // ← idem
}

pub fn numeric_assignable(from: &HirType, to: &HirType, ctx: AssignableContext) -> bool {
    match ctx {
        AssignableContext::Initialize | AssignableContext::Assign => {
            // widening lossless OK
            widening_allowed(from, to)
        }
        AssignableContext::Return | AssignableContext::CallArgument | AssignableContext::Ternary => {
            // strict — pas de lossy implicite
            from == to || identity_widening(from, to)
        }
    }
}
```

**Tests à ajouter** : 3 nouveaux samples `compile_fail/`.

---

### A2 — Generic instantiation `T = T` cycle — **S3**

**Site** : `crates/axle_sema/src/hir_builder/transforms/monomorph.rs` (à vérifier)

**Cause** : `class Box<T> { value: T }` + `Box<Box<Box<...>>>` cycle infini de monomorphisation.

**Fix** : `MAX_MONO_DEPTH` constant + erreur E0xxx si dépassé.

---

### A3 — Interface conformance — **S2**

Si une classe `implements I`, sema doit vérifier que toutes les méthodes de `I` sont implémentées dans la classe. Aujourd'hui : partial (vérifie l'existence du name, pas la signature).

**Fix** : pour chaque méthode declarée dans l'interface, vérifier qu'une méthode avec le même nom ET signature exacte existe dans la classe.

---

### A4 — Override de méthode avec mauvaise signature — **S2**

Pattern :
```axle
class A { fn foo(x: i32): i64 { ... } }
class B extends A { fn foo(x: i32): i32 { ... } }   ← return type changé, silencieusement accepté ?
```

**Vérif** : sema-side check existe pour name conflict. La signature exacte est-elle vérifiée ?

**Fix** : si la méthode override (présente dans le parent), exiger signature identique. Si signature différente, c'est une overload, pas un override → autre check.

---

### A5 — Generic variance — **S4**

Aujourd'hui Axle traite les generics comme invariant (`Box<i32>` et `Box<i64>` sont totalement distincts). Pas de covariance / contravariance support.

**Status** : design decision, pas un bug.

---

### A6 — Type narrowing `if (x is Foo)` — **S2**

**Cause** : aujourd'hui sema reconnaît `if (x is Foo) { /* x: Foo */ }` mais limited cases :
- Local / Param OK
- Field : pas narrowed
- Index : pas narrowed
- Ternary : pas narrowed

**Fix** : étendre `type_test_state` pour couvrir Field, Index, Ternary.

---

### A7 — Nullable narrowing limité à `Local`/`Param` — **S3**

Similaire A6 mais pour `if (x != null) { /* x: T (non-nullable) */ }`.

**Fix** : couvrir Field, Index.

---

### A8 — Union types `T | U` exhaustivité — **S4**

Pas de support union types aujourd'hui. **Future feature**.

---

### A9 — Enum tag réutilisé non détecté — **S3**

```axle
enum E { A = 0, B = 0 }   // ← devrait erreur "duplicate tag"
```

---

### A10 — Method overload ambiguity — **S4**

```axle
class C { fn foo(x: i32): void; fn foo(x: i32): void }   // ← duplicates ?
```

---

### A11 — Class constant vs instance field — **S4**

```axle
class C {
    static N: i32 = 42;
    n: i32 = 42;   // collision via `C::n` vs `C.n` ?
}
```

**Status** : pas critique — convention de syntaxe.

---

### A12 — Tuple destructuring arity match — **S3**

```axle
let (a, b, c) = some_tuple_of_2();   // ← arity mismatch
```

---

### A13 — Const eval timing — **S3**

Si `const X: i32 = some_complex_expr;` est évalué AVANT que sema résolve les types → cyclic dependency.

**Status** : partial — eval simple OK, complex non testé.

---

## 3. Catégorie B — Exception checking

### B1 — `throw <non-class>` accepté silencieusement — **S1**

**Site** : `crates/axle_sema/src/hir_builder/checks/exception_check.rs`

**Cause** : avant de register le throw, sema ne vérifie pas que le type peelé du `e` dans `throw e` est une class qui dérive de `Throwable`.

**Repro** :
```axle
fn foo() throws Exception {
    throw 42;   // ← devrait erreur, mais accepté ?
}
```

**Fix** :
```rust
fn check_throw(e: &HirExpr, errors: &mut Vec<SemanticError>) {
    let ty = peel_type(&e.ty);
    if !ty.is_class() {
        errors.push(SemanticError::ThrowNonClass(e.span));
        return;
    }
    if !derives_from_throwable(&ty) {
        errors.push(SemanticError::ThrowNonThrowable(e.span));
    }
}
```

---

### B2 — Catch class doit dériver de `Throwable` — **S2**

```axle
try { ... } catch (i32 e) { ... }   // ← catch d'un i32 ? devrait erreur
```

**Fix** : check sema dans le `TryCatch` walking.

---

### B3 — Catch unreachable après catch parent — **S2**

```axle
try { ... }
catch (Exception e) { ... }      // catches everything
catch (IOException e) { ... }     // ← unreachable (Exception déjà catché)
```

**Fix** : check ordering des catches. Émettre warning E0xxx.

---

### B4 — Try sans catch ni finally — **S3**

```axle
try { ... }   // ← pas de catch, pas de finally → équivaut au bloc nu
```

**Fix** : check sema. Soit warning, soit accepté avec rewriter.

---

### B5 — `is_checked` est un name-allowlist — **S2**

**Cause** : `is_checked(class_name)` aujourd'hui = `class_name in HARDCODED_LIST_OF_CHECKED_EXCEPTIONS`. Devrait être un **base-walk** sur la chaîne d'héritage.

**Fix** : `is_checked(class)` walks up la chain jusqu'à hit `CheckedException` base.

---

### B6 — Re-throw cross-type catch — **S3**

```axle
try { ... }
catch (IOException e) {
    throw new ParseException();   ← thrown_type pour la fonction must include ParseException
}
```

Sema doit re-inférer les throws après catch.

---

### B7 — Exception mid-ctor + partial init — **S3**

Voir BUGS F-03.

---

### B8 — Exception dans dtor — **S4**

Throw dans un dtor : aujourd'hui silencieusement accepté → catastrophique.

**Fix** : check sema-side "dtor body cannot throw".

---

### B9 — Subclass walking via name-list au lieu de base-chain — **S3**

Similaire B5 — pattern systémique.

---

### B10 — `thrown_name_chain` peut court-circuiter à cause de … — **S3**

(Original truncated dans v1.) Bug subtil dans le walk de la chain. À vérifier.

---

## 4. Catégorie C — Flow analysis & reachability

### C1 — `reachable_return` ignore `Switch` — **S1**

**Site** : `crates/axle_sema/src/hir_builder/checks/flow/reachable.rs`

**Cause** : si tous les arms d'un switch terminent (return/throw/break to outer), la fn est terminating. Aujourd'hui non détecté.

**Repro** :
```axle
fn foo(x: i32): i32 {
    switch (x) {
        case 1: return 1;
        case 2: return 2;
        default: return 0;
    }
    // ← sema: "missing return", mais le switch couvre tout
}
```

**Fix** : étendre `is_terminating(stmt)` pour Switch avec tous-arms-terminate.

---

### C2 — `reachable_return` ignore `Match` — **S1**

Idem C1 pour Match.

---

### C3 — `reachable_return` ignore `TryCatch` — **S1**

```axle
fn foo(): i32 {
    try {
        return ok();
    } catch (Exception e) {
        return err();
    }
    // ← sema: missing return
}
```

**Fix** : `is_terminating(TryCatch)` = try AND all catches terminate.

---

### C4 — `while true {}` divergence non reconnue — **S2**

```axle
fn foo(): i32 {
    while (true) {
        if (cond) return 1;
    }
    // ← sema: missing return; mais le while ne sort que via return
}
```

**Fix** : `is_terminating(While{cond=BoolLit(true)})` = true ssi pas de break.

---

### C5 — Pas de definite-assignment — **S1**

```axle
fn foo(): i32 {
    let x: i32;        // uninit
    if (cond) { x = 1; }
    return x;           // ← read uninit dans branche !
}
```

**Fix** : ajouter analyse `definite_assignment` qui walks le control-flow et exige init avant read sur chaque path.

---

### C6 — Switch sur enum sans default — **S2**

```axle
enum E { A, B, C }
fn foo(e: E): i32 {
    switch (e) {
        case A: return 0;
        case B: return 1;
        // ← case C oublié, pas de default
    }
}
```

**Fix** : check exhaustiveness sur enum match/switch.

---

### C7 — Never-return type pour `fn` throw inconditionnel — **S3**

```axle
fn foo(): i32 throws Exception {
    throw new Exception();   ← never returns
}
```

**Status** : Axle n'a pas de `Never` type. Sema pourrait inférer mais pas utiliser.

---

### C8 — `is_ast_terminator` ne reconnaît pas `if-both-branches-terminate` — **S3**

Similaire C1-C3 mais pour AST level.

---

### C9 — Match exhaustiveness limitée à `bool` — **S2**

Sema check exhaustivité pour `match` sur bool, mais pas pour enum / class hierarchy.

**Fix** : étendre `check_exhaustiveness` à tous les types finis.

---

### C10 — Loop infini sans break — voir C4

---

### C11 — Break / continue : depth-track OK, mais pas de validation — **S3**

`break 2` (label) pas validé contre depth réelle des loops.

---

## 5. Catégorie D — Range / Bounds

### D1 — `bounds/infer.rs` ne supporte que Add/Sub/Mul — **S1**

**Cause** : Div, Mod, Shl, Shr, And, Or, Xor ne sont pas couverts → `unknown` retourné → BCE / NCE peuvent pas faire de prove.

**Fix** : étendre le match dans `bounds::infer::eval_binary`.

**Débloque** : HIR_OPT D.2 BCE.

---

### D2 — `propagate.rs` rate la forme mirror `N < i` — **S2**

```axle
if (10 < i) {
    // i > 10 → range(i) ⊂ (10, ...)
}
```

Aujourd'hui : range narrowing pour `i < 10` OK, pour `10 < i` non.

**Fix** : normaliser via mirror lookup.

---

### D3 — `propagate.rs` ne gère pas `==` / `!=` — **S3**

```axle
if (i == 5) {
    // range(i) = {5}
}
```

---

### D4 — Cast lossy explicite `i64 as i32` non diagnostiqué — **S3**

Le cast explicit est censé être un opt-in à la perte. Pas de check.

**Status** : intentionnel ? À documenter.

---

### D5 — Const overflow en `bounds/infer.rs` rend `unknown` au lieu d'erreur — **S2**

`const X: i32 = 2_000_000_000 * 2;` → overflow, mais bounds::infer retourne `unknown` au lieu d'erreur E0xxx.

**Fix** : trigger `EvalOverflow` error.

---

### D6 — Division par zéro non-littéral — **S3**

Voir aussi BUGS A-13 (litéral).

```axle
let z: i32 = some_fn();  // peut être 0
let r: i32 = 10 / z;     // pas de check si z est in-range
```

**Fix** : si bounds::infer prouve que `z` peut être 0, émettre warning ou erreur. Sinon, pas de check.

---

### D7 — Désync : `bounds::infer::infer_program` n'existe pas — **S4**

Référencé dans pipeline mais fonction missing ?

**Action** : vérifier puis nettoyer.

---

### D8 — Mixed-sign Mul donne `unknown` — **S3**

```axle
let i: i32 (range [-10, 10]);
let j: i32 (range [5, 20]);
let p = i * j;   // range devrait être [-200, 200], aujourd'hui : unknown
```

**Fix** : calculer min/max correctement avec 4 produits.

---

### D9 — Static array `i32[5]` covarie en `i32[*]` (dynamic) — **S4**

Question de design. À documenter.

---

## 6. Catégorie E — Ownership flow

### E1 — Tracker ne walks pas `Throw` / `TryCatch` / `TryResources` — **S1**

Cf MEMORY E-01, BUGS E-01.

Le walker actuel couvre Return / If / While / For / Switch / Block / Defer mais pas Throw / TryCatch / TryResources / Synchronized / SuperCall.

**Fix** : étendre le `walk_stmt` match.

---

### E2 — Tracker ignore `Defer` — **S2**

Cf MEMORY E-04. Le `defer free(p); free(p);` (double-free) pas détecté.

---

### E3 — Tracker ignore `Synchronized` — **S3**

`synchronized(m) { consume p }` : le consume pas tracké.

---

### E4 — Tracker ignore `SuperCall` — **S4**

Cas rare. Si super-call passe un binding consumed, pas tracké.

---

### E5 — `apply_call_consume` ne couvre que `Function` — **S1**

Cf MEMORY E-02. Method / Constructor / Builtin calls avec params `consume` ne sont pas trackés.

---

### E6 — Multiple mutable borrows simultanés — **S3**

```axle
fn foo(a: &mut T, b: &mut T): void { ... }
let x = new T();
foo(x, x);   // ← deux mut-borrows de x simultanément
```

**Fix** : sema vérifie qu'au plus un mutable borrow simultané.

---

### E7 — Borrow longer than donor — **S3**

```axle
fn foo(): Borrow<T> {
    let x = new T();
    return &x;   // ← borrow lives longer than x
}
```

---

### E8 — Drop ordering LIFO — **S3**

Cf MEMORY F-01 (lié codegen). Sema-side : doit garantir que les RefcountDec inserted respectent LIFO.

---

### E9 — Partial-init ctor + throw — voir B7

---

### E10 — Closure capture mode — **S4**

Lambdas capture mode (by-value / by-reference) ambigu.

---

### E11 — E0509 `spawn(&local)` réservé mais jamais émis — **S2**

Error code défini mais path d'émission manquant.

---

## 7. Catégorie F — Generics / Inheritance

### F1 — Generic bounds checking — **S2**

`class Box<T: Comparable>` — sema vérifie-t-il que `T` satisfait `Comparable` au call site ?

### F2 — Diamond inheritance — **S3**

Si Axle supporte les interfaces multiples → diamond inheritance possible. Resolution order ?

### F3 — Static method inheritance — **S3**

`class B extends A {}`, `A::static_method()` accessible via `B::static_method()` ?

### F4 — Generic constraint propagation — **S3**

`class C<T> where T: I { fn foo(): T { ... } }` — au call site sur `C<S>` avec `S: I`, le retour est `S: I`.

### F5 — Generic instantiation with default — **S4**

`class Box<T = i32>` — défaut OK ?

### F6 — Sealed class detection — **S2**

Une classe `sealed` ne devrait pas être étendue hors du fichier. Sema-side check ?

---

## 8. Catégorie G — Stdlib metadata / handles

### G1 — Stdlib class lookup peut miss — **S2**

Cf BUGS F-04. ThreadPoolExecutor "Runnable not in metadata".

### G2 — Handle classes (File, Thread) layout — **S3**

Handles sont i64 registry pointers, layout dérivée.

### G3 — Stdlib const folding — **S3**

Si une stdlib const est ré-évaluée, doit hit le metadata cache.

### G4 — Stdlib interface lookup — **S3**

Cf BUGS F-04. Interfaces missing dans metadata.

### G5 — Stdlib generic bounds — **S4**

`Comparable<T>` etc.

---

## 9. Catégorie H — Multi-pass interactions

### H1 — `may_throw` doit être transitive — **S2**

Si `fn foo() { bar(); }` et `bar` throws, alors foo throws (sans déclaration explicite).

**Fix** : fixpoint sur le call graph.

### H2 — `purity` doit être transitive — **S2**

Similar.

### H3 — Pass ordering termination → tail_call — **S3**

Voir BUGS D-07. termination::compute doit être precise avant tail_call::compute.

---

## 10. Catégorie I — Analyses raffinement

### I1 — `escape` ne couvre pas Field/Index — voir BUGS B-01

### I2 — `termination` ne raffine pas `for i in 0..N` — **S3**

Si N est const, la termination est garantie. Aujourd'hui : prudent.

### I3 — `purity` argmem-read/write — **S3**

Distinguer "pure" (no memory) vs "argmem-read" vs "argmem-write".

### I4 — `tail_call` ignore le tail-result implicite — **S3**

`fn foo() : i32 { bar() }` (block tail) — peut-il être tail-call ? Aujourd'hui non.

### I5 — `tail_call` pas de musttail check — **S4**

Voir LLVM E-1.

### I6 — `may_throw` traite `Builtin` / `Lambda` / `Import` comme non-throw — voir BUGS D-06

### I7 — `loop_shape` placeholder vide — **S3**

`HirProgram.loop_shape` est vide → débloque rien.

---

## 11. Catégorie J — Dead error codes

### J1 — E0702 (Import call) jamais émis — **!**

Code défini mais path d'émission manquant.

### J2 — E0706 (Top-level global from fn) jamais émis — **!**

### J3 — E0517 référencé en docs / pipeline-audit mais absent — **!**

### J4 — E0502, E0503, E0507 réservés — **S4**

Codes "réservés pour futur" mais sans path.

### J5 — E0007, E0010-E0012, E0020 — **S4**

Dead codes legacy.

### J6 — Codes définis sans factory `def_error!` — **S4**

Inconsistance API.

### J7-J8 — Autres dead codes — **!**

À auditer fin.

---

## 12. Catégorie K — Diagnostics quality

### K1 — E0001 fourre-tout — **!**

E0001 = "generic error" utilisé partout. À splitter.

### K2 — `missing_return` span pointe la signature — **S3**

Devrait pointer le `}` final du body pour user-experience.

### K3 — `refcount_imbalance` span = `f.span` (toute la fonction) — **S3**

Trop large. Devrait pointer le scope-exit.

### K4 — `break_outside_loop` / `continue_outside_loop` sans hint — **S4**

Pas de "did you mean ...?" hint.

### K5 — `for_of_non_range_iterable` émet E0001, pas E0517 — **!**

E0517 défini pour ça mais E0001 émis.

### K6-K8 — Désync doc/code sur E0009, E0008, E0013 — **!**

Code émet une chose, doc dit l'autre.

### K9 — `division_overflow` sans hint — **S4**

### K10-K11 — Tests fixtures manquantes — **S2-S3**

Pour E0508, E0700-E0705, E0510, E0294.

---

## 13. Plan d'exécution

### Batch 1 — Diagnostics & doc drift (1-2 jours, S4-S3)

- Fix J1-J8 dead codes (retirer ou implémenter)
- Fix K5-K8 désync doc/code
- Fix K1 E0001 split

### Batch 2 — Bug fixes ponctuels (2-3 jours, S1-S2)

- A1 lossy coercion
- B1 throw non-class
- B2 catch non-Throwable
- B3 catch unreachable

### Batch 3 — Flow analysis étendue (3-5 jours, S1)

- C1-C3 reachable_return (Switch/Match/TryCatch)
- C4 while true divergence

### Batch 4 — Ownership tracker étendu (3-5 jours, S1)

- E1 Throw/TryCatch/TryResources/Synchronized/SuperCall
- E5 apply_call_consume Method/Constructor/Builtin
- E2 Defer

### Batch 5 — Definite assignment (5+ jours, S1)

- C5 definite-assignment
- Tests intensifs

### Batch 6 — Bounds inference étendue (3-4 jours, S1-S2)

- D1 Div/Mod/Shift dans bounds::infer
- D2-D3 propagate mirror, ==/!=
- D5 const overflow → error

### Batch 7 — Class/interface checks (4-6 jours, S2)

- A3 interface conformance
- A4 override signature
- A6 type narrowing
- F1-F6 generic checks

### Batch 8 — Analyses raffinées (5+ jours, S3)

- I1-I7 raffinements (escape Field/Index, may_throw transitive, etc.)

---

## 14. Plan algorithmique détaillé pour les fixes S1

### 14.1 A1 — `lossy_numeric_return`

Voir §2.A1.

### 14.2 C1-C4 — `reachable_return` extended

```rust
fn is_terminating(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Break | HirStmtKind::Continue => false, // depends on context
        HirStmtKind::Block(b) => b.stmts.iter().any(|s| is_terminating(s)),
        HirStmtKind::If(if_stmt) => {
            let then_term = if_stmt.then_block.stmts.iter().any(|s| is_terminating(s));
            let else_term = if_stmt.else_block.as_ref()
                .map_or(false, |b| b.stmts.iter().any(|s| is_terminating(s)));
            then_term && else_term
        }
        HirStmtKind::Switch(sw) => {
            sw.arms.iter().all(|a| a.body.stmts.iter().any(|s| is_terminating(s)))
                && sw.default.as_ref().map_or(false, |d| d.stmts.iter().any(|s| is_terminating(s)))
        }
        HirStmtKind::TryCatch(tc) => {
            let try_term = tc.try_block.stmts.iter().any(|s| is_terminating(s));
            let all_catches_term = tc.catches.iter().all(|c| c.body.stmts.iter().any(|s| is_terminating(s)));
            try_term && all_catches_term
        }
        HirStmtKind::While(w) => {
            // `while true {}` without break inside is terminating
            matches!(&w.cond.kind, HirExprKind::BoolLiteral(true))
                && !contains_break(&w.body)
        }
        _ => false,
    }
}
```

### 14.3 E1 — Ownership tracker + try/catch

```rust
match &stmt.kind {
    HirStmtKind::Throw(e) => {
        walk_expr(t, e, state);
        // After throw, the state is "exception-propagating".
        // For drops insertion: mark the binding as consumed in case
        // the caller catches it. But for diagnostic purpose, treat
        // post-throw stmts as unreachable.
        state.mark_terminating();
    }
    HirStmtKind::TryCatch(tc) => {
        let entry_state = state.clone();
        let mut try_state = state.clone();
        walk_block(t, &tc.try_block, &mut try_state);
        // Try block ended (either fall-through or throw caught)
        let mut catch_state = entry_state.clone();
        for catch in &tc.catches {
            let mut this_catch_state = entry_state.clone();
            // Inside catch: the exception var is bound
            walk_block(t, &catch.body, &mut this_catch_state);
            catch_state = catch_state.meet(&this_catch_state);
        }
        *state = try_state.meet(&catch_state);
    }
    // ... etc.
}
```

### 14.4 B1 — `throw_non_exception`

Voir §3.B1.

### 14.5 E5 — `apply_call_consume` Method/Constructor

```rust
fn apply_call_consume(t: &mut Tracker, call: &HirCall, state: &mut State) {
    let fid = match call.target {
        HirCallTarget::Function(fid) => Some(fid),
        HirCallTarget::Method { class, method } => {
            t.method_fids.get(class.0 as usize)?.get(method.0 as usize).copied().map(FunctionId::new)
        }
        HirCallTarget::Constructor(ty) => {
            t.ctor_fids.get(ty.0 as usize).copied().map(FunctionId::new)
        }
        HirCallTarget::Builtin(_) => None,  // builtin call-consume table
        HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => None,  // best effort
    };
    if let Some(fid) = fid {
        let params = &t.callee_ownership[fid.0 as usize];
        for (i, (arg, ownership)) in call.args.iter().zip(params).enumerate() {
            if *ownership == OwnershipKind::Owned || *ownership == OwnershipKind::Shared {
                // Consume the arg
                if let Some(local) = resolve_lvalue(arg) {
                    state.consume(local);
                }
            }
        }
    }
}
```

### 14.6 C5 — Definite assignment

Voir §4.C5. Lattice-based : `BindingState::{Uninit, Init, MaybeInit}`.

### 14.7 D1 — `bounds/infer` Div/Mod/Shift

```rust
fn eval_binary(op: BinOp, lhs: ValueRange, rhs: ValueRange) -> ValueRange {
    match op {
        BinOp::Add => ValueRange::new(lhs.min + rhs.min, lhs.max + rhs.max),
        BinOp::Sub => ValueRange::new(lhs.min - rhs.max, lhs.max - rhs.min),
        BinOp::Mul => mixed_sign_mul(lhs, rhs),
        BinOp::Div => {
            if rhs.contains(0) { ValueRange::unknown() }
            else { /* compute via 4 quadrants */ }
        }
        BinOp::Mod => {
            if rhs.contains(0) { ValueRange::unknown() }
            else { ValueRange::new(0, rhs.max - 1) }  // si rhs > 0
        }
        BinOp::Shl => {
            if rhs.max >= 63 { ValueRange::unknown() }
            else { ... }
        }
        BinOp::Shr => { /* logique vs arith */ }
        // ...
    }
}
```

---

## 15. Tests à ajouter

### 15.1 compile_fail/

```
sema/lossy_return_i64_to_i32.axle              [A1]
sema/throw_int.axle                             [B1]
sema/catch_non_throwable.axle                   [B2]
sema/catch_unreachable.axle                     [B3]
sema/missing_return_switch.axle                 [C1]
sema/missing_return_match.axle                  [C2]
sema/missing_return_try_catch.axle              [C3]
sema/read_uninit_var.axle                       [C5]
sema/match_non_exhaustive_enum.axle             [C9]
sema/consume_in_throw_then_read.axle            [E1]
sema/consume_in_method_then_read.axle           [E5]
sema/multiple_mut_borrows.axle                  [E6]
sema/div_by_zero_const.axle                     [D6]
sema/return_arena_ref.axle                      [E from MEMORY A-04]
```

### 15.2 compile_pass/

Pour chaque fix, un sample qui passe correctement avec le check.

---

## 16. Annexe — Récapitulatif

| Batch | Items | Effort | Sévérité |
|-------|------:|--------|----------|
| 1 — Diagnostics/doc drift | ~15 | 1-2 j | S4 |
| 2 — Bug fixes ponctuels | ~6 | 2-3 j | S1-S2 |
| 3 — Flow analysis | ~5 | 3-5 j | S1 |
| 4 — Ownership tracker | ~6 | 3-5 j | S1 |
| 5 — Definite assignment | ~3 | 5+ j | S1 |
| 6 — Bounds | ~6 | 3-4 j | S1-S2 |
| 7 — Class/interface | ~10 | 4-6 j | S2 |
| 8 — Analyses raffinées | ~10 | 5+ j | S3 |
| **Total** | **~95 items** | **~30-40 jours** | |

### Récapitulatif & estimation totale

Pour traiter **tous** les items S1 + S2 : **~6 semaines** 1 dev full-time.
Pour traiter S1 uniquement : **~3 semaines**.
Pour traiter S1 + corrigés par cross-ref aux autres audits (Memory, Bugs, HIR_OPT) : **~2 semaines** (beaucoup partagés).
