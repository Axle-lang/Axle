# AXLE_EXCEPTIONS — dossier d'implémentation prêt-à-brancher (`!`/`?`)

> **But de ce fichier.** Préparer à ~70 % l'implémentation du modèle d'erreurs
> `!`/`?` décrit dans `AXLE_EXCEPTIONS.md`, pour qu'une session future puisse
> coder le réel en ~5 min : lire ce `.md`, copier/adapter les blocs, brancher
> les tests, valider les watchdogs.
>
> **Rédigé à partir d'une lecture réelle de la codebase** (HEAD `dev`). Chaque
> ancre de fichier/ligne a été vérifiée au moment de l'écriture — re-`grep` si la
> ligne a bougé, mais le **point d'insertion** (la fonction, le match) est stable.
>
> **Discipline CONV.** Tout passe par parser + sema. Le runtime ne bouge pas
> (cf. `AXLE_EXCEPTIONS.md` §6). On respecte : dispatchers exhaustifs (CONV-003),
> diagnostics centralisés via `def_error!` (CONV-008), zéro `unwrap`/panic
> (CONV-021/023), `..Default::default()` sur `HirFunction` (CONV-026), pas de
> `match &kind` hors dispatcher (CONV-002), fichiers ≤450 l (CONV-017).

---

## État de préparation (honnête, par phase)

| Phase | Prêt à brancher | Temps réel estimé | Pourquoi |
|---|---|---|---|
| **A** (`!` alias) | ✅ copier-coller (bloc exact) | **~5 min** + build | une édition parser |
| **B** (`?` propag.) | ✅ copier-coller (arms + helper + lowering 1 ligne, tous vérifiés) | **~15‑20 min** + build | + compléter les `match ExpressionKind` exhaustifs (le compilo les liste tous) |
| **B'** (checks E0001) | ✅ code complet + refactor 5 l | **~15 min** + build/tests | free-fn `thrown_name_chain` + boucle |
| **C** (`catch` expr) | ✅ **code complet donné** (fichier `catch_expr.rs` entier + factories + wiring) | **~20‑30 min** + build | désugare en HIR existant, zéro codegen |
| **D** (non‑silence) | ✅ code du check greffé + wiring flag | **~20 min** code | mais **+ SWEEP** (stdlib+samples+docs) = **heures**, intrinsèque |

**Verdict franc.** Le **code** de chaque phase est maintenant donné, copiable.
Réaliste : **A+B+B'+C ≈ 1 h** (coller + build + résoudre les `match` exhaustifs +
tests). **D** : le code est là (~20 min) mais le **sweep** qui l'accompagne est un
chantier de plusieurs heures (réécrire stdlib + samples + docs) — c'est
irréductible, et la seule phase qui casse le CI. Ce n'est donc pas « 3 min »
global, mais c'est « coller sans réfléchir » pour A→C, puis du sweep mécanique
pour D.

Confirmés pendant la prépa (plus d'inconnu bloquant) : `Token::Eof` ✅ ;
`VariableDecl.var_type: Option<AxleType>` ✅ ; dispatcher sema
`convert_expression(ctx, expr) -> HirExpr` (pas `Result`) ✅ ; `HirBlock`,
`HirVariableDecl`, `HirAssignExpr`, `HirLValue::Local`, `HirExprKind::{Block,Local,Assign}`
✅ ; pattern `ctx.program.<champ> = …` ✅ ; `ctx.alloc_local_id()` +
`ctx.fn_ctx.current_locals.push(HirLocal{..})` + `ctx.fn_ctx.scope.declare(..)` ✅.
Restent à confirmer au build (mineurs) : `Token::Underscore` (token `_`) ; type
exact de `HirExpr.id` (pour le set `try_propagated_sites`) ; fichier exact AST
`walk_expressions`. `grep` indiqué à chaque point.

---

## 0. Décision d'architecture (lis ça d'abord — ça conditionne tout)

### 0.1 L'observation qui rend le chantier petit

Le runtime d'Axle **propage déjà** automatiquement. Après **chaque** appel à une
fonction `may_throw`, codegen émet le poll `axle_has_exception()` +
branche-vers-épilogue (`emit_post_call_unwind_check`, gardé par
`callee_may_throw`). C'est **exactement** l'ABI d'un `Result<T,E>` (cf.
`AXLE_EXCEPTIONS.md` §2.1). Donc :

- **`!` (ensemble d'erreur)** = pur **alias parser** de la clause `throws`
  existante. Remplit le **même** champ `FunctionDecl.throws` → `HirFunction.throws`.
  **Zéro changement** sema/codegen/HIR. Le check E0005 existant
  (`hir_checks/exception_check.rs`) fonctionne tel quel.
- **`?` (propagation)** = **marqueur sema** de « faillible reconnu ». La
  propagation runtime est déjà émise par le post-call poll. Donc `?` peut être
  **érasé** après le check sema (lowering transparent : `TryPropagate(e)` → `e`).
  Aucun nouveau variant HIR, aucun codegen.
- **`catch` (expression)** = sucre. Désugarisé en sema vers la machinerie
  try/catch **existante** (statement). Aucun codegen.

> **Conséquence : le chantier est 100 % parser + sema + sweep.** Aucun symbole
> runtime, aucun changement d'ABI, aucun variant codegen. C'est le chemin au
> plus faible risque, conforme à « sema decides, codegen transcribes ».

### 0.2 LE piège — la règle « non‑silence » est un breaking change

Aujourd'hui Axle **propage implicitement** : une fonction qui déclare
`throws IOException` et appelle un callee `throws IOException` **sans `?`** est
**acceptée** (couverte par son propre `throws`). Voir
`exception_check.rs::is_covered_chain` : la couverture est satisfaite par le
`throws` englobant, **`?` n'est pas requis**.

La spec §4.3/§10 exige l'inverse : *« un appel faillible consommé sans `?`/`catch`
→ E0005 »*. **Activer cette règle rougit TOUT le corpus** (stdlib `.axle`,
samples) tant qu'on n'a pas ajouté les `?` partout.

**Donc l'enforcement non‑silence se flippe EN DERNIER**, derrière un flag sema
`require_explicit_try` (défaut `false`), et **dans le même PR que le sweep**
(Phase D). Séquencer ainsi :

```
Phase A  `!` accepté (alias throws)              ← additif, vert immédiat
Phase B  `?` accepté + parse + lowering erasé    ← additif, vert immédiat
Phase B' E0001 unchecked-dans-`!` + warning `?`-sur-non-faillible
Phase C  `catch` expression (sucre)              ← additif
Phase D  flip non‑silence + SWEEP stdlib/samples/docs + retrait `throws`
```

A, B, B', C sont **tous additifs et laissent CI vert**. Seul D casse, et D
inclut le sweep qui répare dans le même commit.

---

## 1. PHASE A — `!` ensemble d'erreur (alias de `throws`)

**Effort : ~15 lignes. Risque : nul. Entièrement additif.**

Le `!` se place **immédiatement après le type de retour**, avant le corps :
`fn f() : R ! E1, E2 { … }`. Faisabilité parser : en position de type, `!` n'a
aucun usage (la nullabilité s'écrit `T | null`, jamais `T?`), donc zéro
ambiguïté.

### A.1 Parser — `crates/axle_parser/src/declarations/functions.rs`

Le return type est parsé dans `parse_fn_function_decl_with_modifiers`
(lignes ~125‑130), puis `build_function_decl` (ligne 41) parse `throws`
(lignes 46‑50). On ajoute le `!` **au même endroit que `throws`**, en remplissant
le **même** vecteur. `Token::Not` est le token `!` (token.rs:285).

Remplacer le bloc actuel (functions.rs:46‑50) :

```rust
        let throws = if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };
```

par :

```rust
        // Error set: `! E1, E2` is the modern spelling; `throws E1, E2`
        // is the transitional alias kept until the sweep retires it
        // (AXLE_EXCEPTIONS.md §8). Both feed the same `throws` vec — the
        // error set IS the return-type's failure component, so it is
        // parsed right after the return type, before the body.
        let throws = if self.match_token(&Token::Not) {
            self.parse_exception_list()?
        } else if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };
```

> **Note de placement.** `build_function_decl` est appelé juste après le parse du
> return type, donc `self.peek()` est bien positionné sur le `!` éventuel. Rien
> d'autre à toucher : `parse_exception_list` (functions.rs:222) lit déjà une
> liste `Type {, Type}` terminée par le `{` du corps (ou `;` pour native).

### A.2 Vérif désambiguïsation (aucune régression)

| Cas | Lecture | OK |
|---|---|---|
| `fn f() : string ! IOException {` | retour `string`, erreur `IOException` | ✅ `parse_type` s'arrête avant `!`, puis `match_token(Not)` |
| `fn f() : Map<K,V> ! Error {` | générique fermé puis `!` | ✅ |
| `fn f() : bool { return !done; }` | `!` en position d'expression = NOT | ✅ contexte distinct (jamais dans `build_function_decl`) |
| `native fn x() : bool ! IOException;` | erreur puis `;` | ✅ `parse_exception_list` s'arrête au `;` |

### A.3 Tests Phase A (compile_pass)

`tests/samples/compile_pass/error_set_bang.axle` :

```axle
exception ParseException2 extends ParseException { constructor(m : string) { super(m); } }

fn readThing() : string ! IOException {
    throw FileNotFoundException("nope");
}

fn parseThing(s : string) : i32 ! ParseException2 {
    throw ParseException2("bad");
}

fn main() : i32 {
    try {
        let a : string = readThing();
        let n : i32 = parseThing(a);
    } catch e : Exception {
        return 1;
    }
    return 0;
}
```

> Ce sample doit **déjà** passer après Phase A seule (la propagation reste
> implicite, `?` pas requis). Il prouve que `!` ≡ `throws`.

---

## 2. PHASE B — `?` propagation (postfix)

**Effort : AST (1 variant) + parser (~30 l, dont la désambiguïsation) + sema
lowering (transparent) + AST walk. Risque : faible. Additif.**

### 2.1 Désambiguïsation `?` postfix vs ternaire — règle conservatrice ZÉRO‑régression

`?` est **aujourd'hui** uniquement infixe (ternaire), bp `(4,3)`
(`operator.rs:21`), absent de `postfix_binding_power`. La boucle Pratt
(`expressions/mod.rs:47‑67`) teste postfix **avant** infix.

**Décision (committée).** Le ternaire reste le sens **par défaut** de `?`. La
propagation postfixe ne se déclenche **que** si le token **immédiatement
suivant** appartient à un FOLLOW‑set conservateur qui ne peut **jamais** continuer
un ternaire :

```
Semicolon, RParen, RBracket, RBrace, Comma, Dot, SafeNav, Eof
```

Dans **tous les autres cas**, `?` reste le ternaire (comportement inchangé →
**zéro régression** sur le corpus existant). Conséquence documentée : chaîner une
propagation dans un opérateur binaire demande des parens : `(read()?) + 1`. C'est
le pattern Rust/Swift (le `?` apparaît en fin de sous-expression : `read()?;`,
`f(read()?)`, `read()?.field`, `parse(x)?` suivi de `;`). Acceptable et sûr pour
la prod.

### 2.2 AST — `crates/axle_ast/src/expression/mod.rs`

Ajouter le variant à `ExpressionKind` (juste après `Ternary`, ligne ~243) :

```rust
    // === Error propagation ===
    /// `expr?` — propagate the failure of a fallible call to the
    /// enclosing function's error set. Pure surface marker: sema
    /// verifies visibility/non-silence, then erases it (the runtime
    /// propagation is already emitted by codegen's post-call poll).
    TryPropagate(Box<Expression>),
```

### 2.3 AST walk — `crates/axle_ast/src/visitor/walk_expressions.rs` (VÉRIFIÉ)

Le match `&expr.kind` y est exhaustif (finit sur `| ExpressionKind::Error => {}`).
Ajouter l'arm (le nom de la fn de descente est `walk_expression`) :

```rust
        ExpressionKind::TryPropagate(inner) => walk_expression(visitor, inner),
```

> **La cascade exhaustive, exhaustivement listée** (vérifié par grep workspace) :
> ajouter `ExpressionKind::TryPropagate` (et plus tard `CatchExpr`) casse la
> compilation dans EXACTEMENT **deux** fichiers de production (les seuls `match`
> exhaustifs sur tout `ExpressionKind`, sans `_`) :
>
> 1. `crates/axle_ast/src/visitor/walk_expressions.rs` (ce §)
> 2. `crates/axle_sema/src/hir_builder/expr/mod.rs::convert_expression` (§2.5)
>
> `access_grp/lvalue.rs` a un `_ => …` (TryPropagate/CatchExpr ne sont pas des
> lvalues → tombe sur l'erreur, rien à faire). Les autres occurrences sont des
> **constructions** (parser) ou des **tests** (`comprehensive_expr.rs`,
> `integration_expr.rs`, `expression/tests.rs` — à compléter pour qu'ils
> compilent, mais pas de logique). Le compilo Rust te pointe les deux fichiers de
> prod ; corrige + complète les tests.

### 2.4 Parser — `crates/axle_parser/src/expressions/mod.rs` (boucle Pratt)

Insérer le test de propagation **avant** le test infixe, dans la boucle
`parse_expression_bp` (entre la ligne 56 `continue;` du bloc postfix et la ligne
58 du bloc infixe) :

```rust
            // `expr?` postfix propagation. `?` stays the ternary infix
            // by default; it only binds as postfix-propagate when the
            // *next* token cannot continue a ternary (conservative
            // FOLLOW set → zero regression on existing ternaries).
            if matches!(token, Token::Question) && self.question_is_propagate() {
                self.advance(); // consume '?'
                let span = start.merge(self.previous_span());
                left = self.make_expr(ExpressionKind::TryPropagate(Box::new(left)), span);
                continue;
            }
```

Ajouter le helper dans le même `impl Parser` (ou dans `postfix.rs`) :

```rust
    /// `true` when a `?` at the cursor is the postfix error-propagation
    /// operator rather than the ternary `? … :`. Conservative: only the
    /// tokens that can never begin a ternary then-branch trigger it, so
    /// every existing ternary keeps parsing as before.
    fn question_is_propagate(&self) -> bool {
        matches!(
            self.peek_ahead(1),
            Token::Semicolon
                | Token::RParen
                | Token::RBracket
                | Token::RBrace
                | Token::Comma
                | Token::Dot
                | Token::SafeNav
                | Token::Eof
        )
    }
```

> **Imports.** `mod.rs` importe déjà `ExpressionKind`? Vérifie l'en-tête : il
> utilise `axle_ast::Expression`. Ajoute `use axle_ast::ExpressionKind;` et
> assure-toi que `make_expr` est en scope (il l'est via `Parser`). `Token` est
> déjà importé par les sous-modules ; dans `mod.rs` ajoute `use axle_lexer::Token;`
> si absent (il référence déjà `Token` via les sous-parsers — confirme au build).
> `Token::Eof` : vérifie le nom exact du variant EOF dans `token.rs` (probablement
> `Eof` ou `EOF`) — `grep "Eof\|EOF" crates/axle_lexer/src/token.rs`.

### 2.5 Sema — lowering transparent du `TryPropagate`

**VÉRIFIÉ.** Le dispatch AST→HIR des expressions est
`convert_expression(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr`
dans **`crates/axle_sema/src/hir_builder/expr/mod.rs:43`**. ⚠️ Il retourne
**`HirExpr` directement (PAS `Result`)** ; les erreurs sont poussées via
`ctx.err(SemanticError::…)` et un placeholder `ctx.make_error(span, ty)` est
retourné. Recursion via `convert_expression(ctx, inner)`.

Ajouter l'arm (juste après `ExpressionKind::Ternary { … }`, ligne ~93) :

```rust
        // `expr?` — pure surface marker. The runtime propagation is
        // already emitted by codegen's post-call poll after the inner
        // call, so `?` carries no HIR and no codegen: lower the inner
        // expression and return it unchanged. The visibility / non-silence
        // guarantees are enforced by sema checks, not by a HIR node.
        ExpressionKind::TryPropagate(inner) => convert_expression(ctx, inner),
```

C'est tout pour le MVP : `?` est **érasé** au lowering. Aucun variant HIR, aucun
walker HIR, aucun codegen, aucune sérialisation.

### 2.6 Sema — tracking des sites `?` : **DÉFÉRÉ EN PHASE D**

Le set d'IDs des sites `?` n'est consommé que par le check non‑silence
(Phase D). Si on l'ajoutait dès la Phase B il serait **dead code** → clippy
`-D warnings` casse. **Donc on ne l'ajoute QUE en Phase D**, dans le même commit
que sa consommation. Voir §5.1 pour le wiring complet (champ sur `HirProgram`,
note au lowering, check). En Phase B, le lowering reste la ligne unique de §2.5.

### 2.7 Tests Phase B (compile_pass — `?` accepté)

`tests/samples/compile_pass/propagate_question.axle` :

```axle
fn readFile(p : string) : string ! IOException {
    throw FileNotFoundException(p);
}

fn parseCfg(s : string) : i32 ! ParseException {
    throw ParseException("bad");
}

fn load(p : string) : i32 ! IOException, ParseException {
    let raw : string = readFile(p)?;     // propage IOException
    return parseCfg(raw)?;               // propage ParseException
}

fn main() : i32 {
    try {
        let n : i32 = load("x")?;
    } catch e : Exception {
        return 0;
    }
    return 0;
}
```

> Tant que le flag non‑silence est `false` (défaut), ce sample passe **et** la
> version sans `?` passe aussi. Quand D flippe le flag, la version sans `?`
> devient E0005.

---

## 3. PHASE B' — checks sema additionnels

### 3.1 E0001 — exception **unchecked** placée dans un ensemble `!`

Spec §5 / §10 : `RuntimeException` & descendants (et la famille `Error`)
**interdits** dans le `!`. Aujourd'hui rien ne le vérifie.

Ajouter une factory dans `crates/axle_sema/src/error/msg/exception.rs` (style
`def_error!`, CONV-008) :

```rust
    def_error!(
        unchecked_in_error_set(name: &str) = E0001,
        "`{name}` is an unchecked exception and cannot appear in a `!` error set",
        hint = "Unchecked exceptions (the `RuntimeException` and `Error` families: \
                `NullPointerException`, `ArithmeticException`, `IndexOutOfBoundsException`, …) \
                model bugs and propagate automatically like a panic — never declare them. \
                Remove `{name}` from the error set; only checked exceptions \
                (`IOException`, `ParseException`, …) belong there."
    );
```

**Refactor d'abord (5 l), puis le check.** `thrown_name_chain` est aujourd'hui une
**méthode privée** de `ExceptionVisitor` (exception_check.rs:215) mais elle
n'utilise que `self.program`. Extrais-la en **fonction libre** pour la réutiliser
dans `check` sans visiteur jetable :

```rust
// remonter cette fn au niveau module (remplacer la méthode du même nom ;
// adapter ses 2 call-sites internes : self.thrown_name_chain(x) -> thrown_name_chain(self.program, x))
fn thrown_name_chain(program: &HirProgram, thrown: &HirType) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = thrown.peel_class_id();
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > axle_common::limits::MAX_INHERITANCE_DEPTH { break; }
        depth += 1;
        if let Some(name) = class_name(program, id) { out.push(name); }
        cur = match program.type_def(id) {
            HirTypeDef::Class { base: Some(b), .. } => Some(*b),
            _ => None,
        };
    }
    out
}
```

`is_checked` (exception_check.rs:255) est **déjà** une fonction libre. Puis dans
`check`, après avoir construit `own` et **avant** `visitor.visit_block` :

```rust
        // E0001 — an unchecked exception must not appear in a `!` set.
        // unchecked == throwable but no checked ancestor in its chain.
        for t in &f.throws {
            let chain = thrown_name_chain(program, t);
            if !chain.is_empty() && !is_checked(&chain) {
                let name = chain.first().cloned().unwrap_or_default();
                errors.push(SemanticError::unchecked_in_error_set(&name, f.span));
            }
        }
```

> **Span.** `f.span` existe sur `HirFunction` et EST un vrai span (CONV-024 OK).
> Idéalement on pointerait le type dans la clause `!`, mais `HirFunction.throws`
> est un `Vec<HirType>` sans span par entrée — `f.span` est le fallback correct.
> (Si tu veux le span précis : il faudrait porter un span sur les entrées throws,
> hors-scope MVP — note-le dans `remaining.md`.)

`compile_fail` : `tests/samples/compile_fail/unchecked_in_error_set.axle` →

```axle
fn bad() : i32 ! IllegalArgumentException {   // E0001 : unchecked dans `!`
    return 0;
}
fn main() : i32 { return 0; }
```

### 3.2 (diag dédié) — `?` sur une expression non‑faillible → warning/hint

Spec §10 : `?` sur une valeur qui ne peut pas échouer = warning. **Optionnel
pour le MVP.** Si tu l'implémentes : dans le check `try_propagation`, pour chaque
site `?` enregistré (§2.6), si l'expression inner n'est **pas** un `Call` vers un
callee `may_throw` (ni un throw checked), émettre un hint. Axle n'a pas de canal
« warning » distinct des erreurs bloquantes a priori — **vérifie** s'il existe un
niveau `Severity::Warning` dans `axle_diagnostics`. Si non, **skip** ce point pour
le MVP (note-le dans `remaining.md`).

### 3.3 `throw new X()` et `class … extends Exception` — DÉJÀ FAITS

Vérifié : les factories existent déjà dans `error/msg/exception.rs` :
`throw_new_redundant` (E0001) et `class_extends_exception_forbidden` (E0001).
**Rien à coder** pour ces deux points de la spec §4.5/§4.6/§10. Confirme juste
qu'elles sont bien câblées à un site d'appel (grep leurs noms).

---

## 4. PHASE C — `catch` expression (sucre, optionnel MVP)

**Effort : AST (1 variant) + parser (~25 l) + sema désugarisation (~40 l).
Codegen : ZÉRO (réutilise try/catch statement). Risque : moyen (sémantique de
la valeur du bloc handler).**

### 4.1 Sémantique cible (spec §4.3)

```axle
let raw : string = read(p) catch e {
    Console.println(e.message);
    return defaultConfig();     // le handler SORT (return/throw)…
};
let cfg : Config = parse(raw) catch _ {
    defaultConfig()             // …OU fournit une valeur du type attendu (tail expr)
};
```

`expr catch binding { handler }` : si `expr` réussit → sa valeur ; sinon → bind
l'exception dans `binding` (ou `_`) et exécuter `handler`, qui **doit** soit
fournir une valeur (tail expr du bloc), soit sortir.

### 4.2 AST — `crates/axle_ast/src/expression/mod.rs`

```rust
    // === Inline catch ===
    /// `expr catch e { handler }` (or `catch _ { … }`). Handles a single
    /// fallible expression in value position. `binding` is `None` for
    /// `catch _`.
    CatchExpr {
        body: Box<Expression>,
        binding: Option<String>,
        handler: Block,
    },
```

Walk (`crates/axle_ast/src/visitor/walk_expressions.rs`, même fichier que §2.3 ;
`walk_block` y est déjà importé/disponible) :

```rust
        ExpressionKind::CatchExpr { body, handler, .. } => {
            walk_expression(visitor, body);
            walk_block(visitor, handler);
        }
```

### 4.3 Parser — `catch` postfixe dans la boucle Pratt

Comme `?`, intercepter `Token::Catch` dans `parse_expression_bp`
(`expressions/mod.rs`), avant le bloc infixe :

```rust
            // `expr catch e { … }` inline catch. Binds looser than the
            // fallible call on its left; the handler is a full block.
            if matches!(token, Token::Catch) {
                // guard against statement-level `catch` (handled by try):
                // here we are mid-expression, so a `catch` always attaches.
                self.advance(); // consume 'catch'
                let binding = if self.match_token(&Token::Underscore) {
                    None
                } else {
                    Some(self.expect_identifier()?)
                };
                let handler = self.parse_block()?;
                let span = start.merge(self.previous_span());
                left = self.make_expr(
                    ExpressionKind::CatchExpr { body: Box::new(left), binding, handler },
                    span,
                );
                continue;
            }
```

> **`Token::Underscore`** : vérifie le nom exact du token `_` dans `token.rs`
> (`grep "Underscore\|\"_\"" crates/axle_lexer/src/token.rs`). Si `_` est lexé
> comme `Identifier("_")`, gère ce cas à la place.
>
> **Conflit avec le `try/catch` statement.** Le statement `try { } catch e : T { }`
> parse son `catch` dans `parse_try` (`statements/throw_try.rs:62`), pas via la
> boucle d'expression — donc pas de collision : le `catch` postfixe d'expression
> ne se voit que quand une expression précède (`expr catch …`), jamais après un
> bloc `try`. Le `catch` d'expression n'a **pas** de `: Type` (il attrape tout),
> ce qui le distingue syntaxiquement du `catch e : T` du statement.

### 4.4 Sema — désugarisation vers try/catch (ZÉRO codegen, ZÉRO variant HIR)

**VÉRIFIÉ — toutes les formes HIR confirmées.** `catch` expr se désugare
**entièrement en HIR existant** : un `HirExprKind::Block` contenant
`[VariableDecl __catch_tmp, TryCatch]` avec `result` (tail) = `Local(__catch_tmp)`.
Le try-body assigne le temp via le chemin normal, le catch-body via le handler.
**Aucun nouveau variant HIR, aucun walker, aucun codegen** — comme `?`.

Formes utilisées (toutes vérifiées dans `axle_hir`) :
`HirBlock { stmts, result: Option<Box<HirExpr>>, span }` (`with_result`/`new`) ·
`HirVariableDecl { local, name, ty, init, mutability }` ·
`HirStmtKind::{VariableDecl, Expression, TryCatch}` ·
`HirExprKind::{Block(Box<HirBlock>), Local(LocalId), Assign(HirAssignExpr)}` ·
`HirAssignExpr { target: HirLValue, value: Box<HirExpr> }` ·
`HirLValue::Local(LocalId)` ·
`HirTryCatchStmt { try_block, catches, finally_block }` ·
`HirCatchClause { exception_types, variable, variable_name, body, span }`.

**Crée `crates/axle_sema/src/hir_builder/expr/ctrl/catch_expr.rs`** (code complet,
calqué sur `stmt/exceptions.rs::lower_catch` + `stmt/var_decl.rs`) :

```rust
//! `expr catch e { handler }` — inline catch desugared to a block
//! expression wrapping a `try/catch` statement, so it reuses the
//! existing exception lowering/codegen with zero new HIR or codegen.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{AxleType, Expression as AstExpression, Mutability};
use axle_diagnostics::Span;
use axle_hir::{
    HirAssignExpr, HirBlock, HirCatchClause, HirExpr, HirExprKind, HirLValue, HirLocal,
    HirStmt, HirStmtKind, HirTryCatchStmt, HirType, HirVariableDecl, LocalId,
};

/// Desugar `body catch <binding> { handler }` (type `T` = type of `body`).
pub(crate) fn catch_expr(
    ctx: &mut LowerCtx,
    body: &AstExpression,
    binding: &Option<String>,
    handler: &AstBlock,
    span: Span,
) -> HirExpr {
    ctx.program.uses_exceptions = true; // consumer side of the class registry

    // 1. Lower the protected expression; its HIR type is the result type T.
    let body_hir = convert_expression(ctx, body);
    let result_ty = body_hir.ty.clone();

    // 2. Result temp `__catch_tmp : T`, assigned in both arms.
    let tmp = ctx.alloc_local_id();
    push_local(ctx, tmp, "__catch_tmp", result_ty.clone(), span);
    let tmp_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: "__catch_tmp".to_string(),
            ty: result_ty.clone(),
            init: None,
            mutability: Mutability::Mutable,
        }),
        span,
    );

    // 3. try { __catch_tmp = <body>; }
    let try_block = HirBlock::new(vec![assign_tmp(ctx, tmp, body_hir, span)], span);

    // 4. catch <binding> : Exception { __catch_tmp = <handler value> }
    let exc_ty = resolve_type(
        ctx,
        &AxleType::Named { name: "Exception".to_string(), generic_args: vec![] },
        span,
    );
    let exc_local = ctx.alloc_local_id();
    let exc_name = binding.clone().unwrap_or_else(|| "__catch_exc".to_string());
    push_local(ctx, exc_local, &exc_name, exc_ty.clone(), span);
    let handler_block = ctx.with_scope(|ctx| {
        ctx.fn_ctx.scope.declare(
            exc_name.clone(),
            Symbol {
                kind: SymbolKind::Local(exc_local),
                ty: exc_ty.clone(),
                mutability: Mutability::Mutable,
            },
        );
        let hb = block::convert(ctx, handler);
        finalize_handler(ctx, hb, tmp, &result_ty, span)
    });
    let catch = HirCatchClause {
        exception_types: vec![exc_ty],
        variable: exc_local,
        variable_name: exc_name,
        body: handler_block,
        span,
    };

    // 5. try/catch statement (no finally).
    let trycatch = HirStmt::new(
        HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block,
            catches: vec![catch],
            finally_block: None,
        }),
        span,
    );

    // 6. Block expr: { let __catch_tmp : T; try {…} catch {…}; __catch_tmp }
    let tail = ctx.make_expr(span, result_ty.clone(), HirExprKind::Local(tmp));
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![tmp_decl, trycatch],
            tail,
            span,
        ))),
    )
}

/// Register a synthetic local on the function so codegen allocates its
/// slot (mirrors `lower_catch` / `var_decl`).
fn push_local(ctx: &mut LowerCtx, id: LocalId, name: &str, ty: HirType, span: Span) {
    ctx.fn_ctx.current_locals.push(HirLocal {
        id,
        name: name.to_string(),
        ty,
        span,
        ..Default::default()
    });
}

/// `__catch_tmp = <value>;` as a statement.
fn assign_tmp(ctx: &mut LowerCtx, tmp: LocalId, value: HirExpr, span: Span) -> HirStmt {
    let ty = value.ty.clone();
    let assign = ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(tmp),
            value: Box::new(value),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(assign), span)
}

/// Build the catch body: if the handler yields a tail value, assign it
/// to `__catch_tmp` (type-checked against `T`); if it exits via
/// return/throw, keep it as-is; otherwise it neither provides a value
/// nor exits → diagnostic.
fn finalize_handler(
    ctx: &mut LowerCtx,
    hb: HirBlock,
    tmp: LocalId,
    result_ty: &HirType,
    span: Span,
) -> HirBlock {
    if let Some(result) = hb.result {
        if !matches!(result.ty, HirType::Error)
            && !ctx.is_assignable_in(&result.ty, result_ty, AssignContext::VariableInit)
        {
            let expected = ctx.pretty_type(result_ty);
            let actual = ctx.pretty_type(&result.ty);
            ctx.err(SemanticError::catch_expr_type_mismatch(&expected, &actual, result.span));
        }
        let mut stmts = hb.stmts;
        stmts.push(assign_tmp(ctx, tmp, *result, span));
        HirBlock::new(stmts, hb.span)
    } else if block_terminates(&hb) {
        hb
    } else {
        ctx.err(SemanticError::catch_expr_no_value(span));
        hb
    }
}

/// `true` when the handler block ends in an unconditional exit, so it
/// needn't assign `__catch_tmp`.
fn block_terminates(hb: &HirBlock) -> bool {
    matches!(
        hb.stmts.last().map(|s| &s.kind),
        Some(HirStmtKind::Return(_)) | Some(HirStmtKind::Throw(_))
    )
}
```

Wiring `ctrl/mod.rs` : ajouter `pub mod catch_expr;` + `pub use catch_expr::catch_expr;`.
Le dispatcher (`expr/mod.rs`, alias `control = ctrl`) appelle l'arm :

```rust
        ExpressionKind::CatchExpr { body, binding, handler } => {
            control::catch_expr(ctx, body, binding, handler, expr.span)
        }
```

**Deux factories à ajouter** dans `error/msg/exception.rs` :

```rust
    def_error!(
        catch_expr_type_mismatch(expected: &str, actual: &str) = E0001,
        "the `catch` handler yields `{actual}` but the expression it guards \
         produces `{expected}` — both sides of a `catch` expression must agree",
        hint = "Make the handler's final expression a `{expected}`, or exit the \
                handler with `return` / `throw`."
    );

    def_error!(
        catch_expr_no_value(/* no args */) = E0001,
        "the `catch` handler neither produces a value nor exits",
        hint = "End the handler block with an expression of the guarded type \
                (its value replaces the failed call), or exit with `return` / `throw`."
    );
```

> ⚠️ `def_error!` exige au moins le `span` (ajouté auto). Pour `catch_expr_no_value`
> sans argument, la macro génère `pub fn catch_expr_no_value(span: Span)` — OK
> (la liste d'args est vide mais valide). Vérifie que la macro accepte la liste
> vide `()` ; sinon, écris la factory à la main (`SemanticError::with_hint(...)`).

> **Sémantique tail/exit — gérée.** `block::convert` lève déjà la dernière
> expression non-`;` du handler dans `hb.result` ; `finalize_handler` l'assigne
> au temp. Un handler qui finit par `return`/`throw` a `result == None` et
> `block_terminates == true` → pas d'assignation, le temp reste mort sur ce
> chemin (codegen gère le bloc terminé). Le cas « ni valeur ni sortie » est
> diagnostiqué.

### 4.5 Tests Phase C

`tests/samples/compile_pass/catch_expr_default.axle` :

```axle
fn read(p : string) : string ! IOException { throw FileNotFoundException(p); }

fn loadOrDefault(p : string) : string {
    let raw : string = read(p) catch e {
        "default"
    };
    return raw;
}
fn main() : i32 { return 0; }
```

---

## 5. PHASE D — flip non‑silence + sweep + retrait `throws`

**C'est la seule phase qui casse. Elle répare dans le même commit.**

### 5.1 Le flag d'enforcement (sema)

Ajouter une option au builder HIR (`hir_builder/mod.rs`, à côté de
`with_inline_trivial`, `with_require_main`) :

```rust
    /// When true, a fallible call whose value is consumed without `?`
    /// or an inline `catch` is rejected (E0005). The non-silence rule.
    /// Defaults to false during the migration; flipped on once the
    /// stdlib + samples carry explicit `?`.
    require_explicit_try: bool,   // default false
```

**Tracking des sites `?` (rapatrié depuis B — à faire ICI, en D, pour éviter le
dead-code clippy).** Trois petites éditions :

1. Champ sur `HirProgram` (`axle_hir/src/program/mod.rs`, à côté de
   `uses_exceptions`) :
   ```rust
       /// Node ids of expressions that carried a `?`. Populated by the
       /// HIR builder; read by the `try_propagation` non-silence check.
       pub try_propagated_sites: std::collections::HashSet<axle_hir::HirNodeId>,
   ```
   (Type exact de l'id : celui que porte `HirExpr.id` — confirme `HirNodeId`
   vs autre via `grep "pub id" crates/axle_hir/src/expr/mod.rs`.)

2. Édite l'arm de lowering de §2.5 pour enregistrer le site :
   ```rust
        ExpressionKind::TryPropagate(inner) => {
            let hir = convert_expression(ctx, inner);
            ctx.program.try_propagated_sites.insert(hir.id);  // adapt: accès program via ctx
            hir
        }
   ```
   (Vérifie le chemin d'accès au `HirProgram` mutable depuis `LowerCtx` —
   `grep "uses_exceptions = true" crates/axle_sema/src/hir_builder` montre le
   pattern exact : `ctx.program.uses_exceptions = true` est utilisé en
   `hir_builder/stmt/exceptions.rs`.)

3. Propager le flag jusqu'au check. `exception_check::check(program, errors)` est
   appelé via le wrapper `ExceptionCheck` (`pipeline/checks_run.rs:120`). Le plus
   simple, sans toucher signatures ni registry : porter le flag **sur
   `HirProgram`** (à côté de `try_propagated_sites`) et le set depuis le builder :
   ```rust
       /// Non-silence enforcement toggle. When true, a checked fallible
       /// call declared in the enclosing `!` set must still carry `?`
       /// (or be caught). False during migration.
       pub require_explicit_try: bool,
   ```
   Set-le dans le builder à partir d'une option `LowerCtx.require_explicit_try`
   (champ §5.1 ci-dessus) — le pattern direct `ctx.program.<champ> = …` est déjà
   utilisé (cf. `uses_exceptions`). Mets-le avant `run_blocking_checks`.

**Le check : GREFFÉ dans `exception_check.rs` (pas de nouveau fichier ni registry).**
La non‑silence est la version stricte de la couverture : « déclaré dans `!` » ne
suffit plus, il faut `?` (ou un catch). On l'ajoute dans `visit_expr`, dans l'arm
`Call`, **après** la boucle de visibilité existante (exception_check.rs:141‑167) :

```rust
            // Non-silence (E0005): when enabled, a checked error that is
            // declared in the enclosing `!` set (visibility OK) but is
            // neither caught nor marked with `?` at THIS call site is a
            // silent propagation — forbidden. Single-fire: guarded by
            // `is_covered_chain` so it never doubles with the
            // unhandled-from-call diagnostic above (that one fires only
            // when NOT declared).
            if self.program.require_explicit_try
                && !self.program.try_propagated_sites.contains(&expr.id)
            {
                for thrown in &callee.throws {
                    let chain = thrown_name_chain(self.program, thrown); // free fn (§3.1)
                    if !is_checked(&chain) {
                        continue;
                    }
                    let caught = chain
                        .iter()
                        .any(|n| self.catch_stack.iter().any(|f| f.contains(n)));
                    // declared in own `!` (visibility passed) but not
                    // caught and no `?` → silent. (`own` coverage alone
                    // no longer silences the call site.)
                    if !caught && self.own.iter().any(|n| chain.contains(n)) {
                        let name = chain.first().cloned().unwrap_or_default();
                        self.errors.push(SemanticError::fallible_call_not_acknowledged(
                            &callee.name, &name, expr.span,
                        ));
                    }
                }
            }
```

> **`expr.id`** est l'id du `Call` ; en §2.5 le `?` enregistre `hir.id` de l'inner,
> qui EST ce `Call` (puisque `?` enveloppe directement l'appel : `read(p)?`). Donc
> `try_propagated_sites.contains(&expr.id)` matche. Si tu autorises `?` sur des
> expressions non-Call, ajuste (mais la spec ne cible que les appels faillibles).
>
> **« valeur consommée ».** Ce check fire sur TOUT appel faillible checked non
> acquitté (consommé ou en position statement). C'est ce que veut la spec
> (« forcer une action »). Si tu veux exempter les appels dont le résultat est
> jeté, ajoute une garde de contexte — mais commence strict.

Nouvelle factory (`error/msg/exception.rs`) :

```rust
    def_error!(
        fallible_call_not_acknowledged(callee: &str, exception: &str) = E0005,
        "call to `{callee}` may fail with `{exception}` but the call neither \
         propagates with `?` nor handles it — a fallible call must do one or the other",
        hint = "Append `?` to propagate `{exception}` to this function's `!` error set, \
                or handle it inline with `{callee}(...) catch e {{ … }}`, or wrap it in a \
                `try {{ … }} catch e : {exception} {{ … }}` block."
    );
```

> **Pas de nouveau `HirCheck` ni d'édition du registry** : la non‑silence vit dans
> `exception_check` (déjà ordonnancé après `DropInsertion`, avant `Flow`). Le flag
> sur `HirProgram` la rend inerte tant qu'il est `false`. Plus simple, single-fire,
> et `try_propagated_sites` + le flag sont consommés dans le même commit que leur
> écriture (pas de dead-code clippy).

### 5.2 Le sweep (mécanique, gros volume)

1. **Stdlib `.axle`** (`crates/axle_stdlib/axle/**`) : `throws X` → `! X` dans
   les signatures ; ajouter `?` sur les appels faillibles internes. Grep :
   `grep -rn "throws " crates/axle_stdlib/axle/`.
2. **Samples** (`tests/samples/{compile_pass,compile_fail}`) : idem.
3. **Docs** : `docs/` mdBook + `.claude/docs/` (CONV-035 : même commit). Réécrire
   la section Exceptions autour de `T ! E`, `?`, `catch`, en gardant le bloc
   `try/catch/finally`. Retirer les caveats obsolètes (cf. `AXLE_EXCEPTIONS.md`
   §7 : catch sous-type CÂBLÉ, héritage de champs d'exception CÂBLÉ).
4. **Retrait de `throws`** : une fois le sweep vert, retirer le branche
   `else if self.match_token(&Token::Throws)` (§A.1) et, éventuellement, le token
   `Throws` du lexer (token.rs:144). **Garde-le un cycle** si tu veux un
   message de transition (« `throws` est retiré, utilise `!` »).

### 5.3 Ordre de flip sûr

```
1. Lander A+B+B'+C (CI vert, throws ET ! marchent, ? accepté, non-silence OFF).
2. Sweep stdlib+samples+docs : ajouter ? partout, throws → ! .   (CI toujours vert)
3. Dans LE MÊME commit : require_explicit_try = true.            (CI vert SSI sweep complet)
4. Commit suivant : retirer l'alias throws.
```

---

## 6. Récapitulatif des fichiers touchés (carte d'implémentation)

| Phase | Fichier | Action |
|---|---|---|
| A | `axle_parser/src/declarations/functions.rs:46` | `!`/`throws` alias → `throws` vec |
| B | `axle_ast/src/expression/mod.rs:~243` | + `ExpressionKind::TryPropagate` |
| B | `axle_ast/src/visitor/walk_expressions.rs` | + arm walk `TryPropagate` |
| B | `axle_parser/src/expressions/mod.rs:47` | + intercept `?` postfix + `question_is_propagate` |
| B | `axle_sema/src/hir_builder/expr/mod.rs:93` | + arm lowering `TryPropagate` (transparent, 1 ligne) |
| B' | `axle_sema/src/error/msg/exception.rs` | + `unchecked_in_error_set` |
| B' | `axle_sema/src/hir_checks/exception_check.rs:29,215` | extraire `thrown_name_chain` en free fn + boucle E0001 unchecked-dans-`!` |
| C | `axle_ast/src/expression/mod.rs` | + `ExpressionKind::CatchExpr` |
| C | `axle_ast/src/visitor/walk_expressions.rs` | + arm walk `CatchExpr` |
| C | `axle_parser/src/expressions/mod.rs` | + intercept `catch` postfix |
| C | `axle_sema/src/hir_builder/expr/ctrl/catch_expr.rs` **(new)** | désugarisation complète (code §4.4) |
| C | `axle_sema/src/hir_builder/expr/ctrl/mod.rs` | `pub mod catch_expr; pub use …` |
| C | `axle_sema/src/hir_builder/expr/mod.rs` | + arm `CatchExpr => control::catch_expr(…)` |
| C | `axle_sema/src/error/msg/exception.rs` | + `catch_expr_type_mismatch`, `catch_expr_no_value` |
| D | `axle_sema/src/hir_builder/mod.rs` | + option `require_explicit_try` (défaut false) |
| D | `axle_hir/src/program/mod.rs` | + `try_propagated_sites` + `require_explicit_try` |
| D | `axle_sema/src/hir_builder/expr/mod.rs:93` | éditer l'arm `TryPropagate` pour `insert(hir.id)` |
| D | `axle_sema/src/hir_checks/exception_check.rs:137` | + bloc non‑silence gardé par le flag (greffé, PAS de nouveau check) |
| D | `axle_sema/src/error/msg/exception.rs` | + `fallible_call_not_acknowledged` |
| D | `axle_sema/src/hir_builder/pipeline/orchestrate.rs` | set `program.require_explicit_try` avant `run_blocking_checks` |
| D | stdlib `.axle`, samples, docs | sweep `throws`→`!`, ajout `?` |

**Aucune ligne dans `axle_codegen`. Aucun symbole runtime. Aucun nouveau variant
HIR. Aucun nouveau `HirCheck`/registry.** Tout est parser + sema + sweep.

---

## 7. Ancres de code vérifiées (références exactes au moment de la rédaction)

- **Token `!`** : `axle_lexer/src/token.rs:285` `Token::Not` `#[token("!")]`.
- **Token `?`** : `token.rs:295` `Token::Question`. **`?.`** : `:205` `SafeNav`.
  **`throws`** : `:144`. **`catch`** : `:140`. **`try`** : `:138`.
- **Nullable** = `T | null` (`axle_parser/src/types.rs:46‑54`), **jamais `T?`** →
  `?`/`!` libres en position de type.
- **Boucle Pratt** : `axle_parser/src/expressions/mod.rs:43‑70` (postfix testé
  avant infix).
- **Ternaire** : infix `Token::Question` bp `(4,3)` (`operator.rs:21`),
  `parse_infix_ternary` (`infix.rs:42`).
- **`throws` parsé** : `functions.rs:46‑50` (dans `build_function_decl`),
  `parse_exception_list` `:222`.
- **AST `FunctionDecl.throws: Vec<AxleType>`** : `axle_ast/.../function.rs:15`.
- **AST `ExpressionKind`** (Ternary à `:239`) : `axle_ast/src/expression/mod.rs`.
- **HIR `HirFunction.throws: Vec<HirType>`** `:147`, **`.may_throw`** `:186` :
  `axle_hir/src/program/function.rs`. (`HirFunction` est `Default` → CONV-026 OK.)
- **HIR `HirExprKind`** (dispatcher exhaustif) :
  `axle_codegen/src/hir_codegen/expr/dispatcher.rs` (se termine sur
  `HirExprKind::Error => Err(internal_err(...))`).
- **HIR try/catch** : `HirTryCatchStmt`/`HirCatchClause`
  (`axle_hir/src/stmt/payloads.rs:118` / `:235`).
- **Walkers HIR** : `axle_hir/src/visitor/visit.rs` + `visit_mut.rs` (exhaustifs).
- **Check E0005 existant** : `axle_sema/src/hir_checks/exception_check.rs`
  (entrée `check` `:29`, `is_checked` `:255`, `is_covered_chain` `:269`).
- **Registry des checks** : `axle_sema/src/hir_builder/pipeline/checks_run.rs`
  (`ExceptionCheck` après `DropInsertion`, avant `Flow`).
- **may_throw analysis** : `axle_sema/src/hir_analyses/may_throw.rs` (seed sur
  `!f.throws.is_empty()` `:131` → **marche tel quel avec `!`**, puisque `!`
  remplit `throws`).
- **Codegen propagation auto** : `hir_codegen/exceptions/post_call_check.rs`
  (`emit_post_call_unwind_check`), gardé par `callee_may_throw`
  (`ctx/program_codegen.rs:245`), appelé depuis `expr/calls.rs:136`.
- **Hiérarchie checked/unchecked** : `axle_hir/src/naming.rs`
  (`CHECKED_EXCEPTION_NAMES` `:180`, `STDLIB_EXCEPTION_NAMES` `:208`).
- **Codes d'erreur** : `axle_sema/src/error/code.rs` (E0001 `:32`, E0005 `:36` ;
  ajouter au `error_code_wire!` `:224` **si** tu introduis un nouveau code — ici
  on réutilise E0001/E0005, donc **rien à ajouter** au wire).
- **Macro `def_error!`** : `axle_sema/src/error/diag.rs:136` (`span: Span` est
  ajouté automatiquement en dernier param ; format-arg capture Rust 2021).
- **Factories déjà présentes** (rien à coder) : `throw_new_redundant`,
  `class_extends_exception_forbidden`, `throw_non_exception`,
  `catch_non_throwable`, `unhandled_thrown_checked`,
  `unhandled_exception_from_call` (`error/msg/exception.rs`).

---

## 8. Checklist de validation (definition of done)

```bash
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18
cargo build -p axle_runtime           # d'abord (sinon link axle_rt_* foire)
cargo fmt --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
cargo test -p axle_cli --test integration     # corpus compile-and-run (anti double-free)
for s in tools/check_*.sh; do bash "$s"; done # tous les watchdogs
```

Points de vigilance watchdogs :
- `check_no_kind_match_outside_dispatcher.sh` (CONV-002) : le lowering sema des
  nouveaux variants est dans le **dispatch HIR-builder** existant, pas un nouveau
  `match &kind` baladeur. OK.
- `check_no_format_in_diag.sh` (CONV-008) : toutes les nouvelles diagnostics via
  `def_error!`, **pas** de `format!` multi-ligne au site. OK.
- Exhaustivité dispatcher codegen (CONV-003) : **non touché** — `?` érasé au
  lowering, `catch` désugaré en HIR existant, aucun nouveau variant HIR.
- `check_no_temporal_marker.sh` (CONV-031) : les commentaires des nouveaux blocs
  décrivent l'état présent (pas de « TODO », « for now », « previously »).
- `check_file_lengths.sh` (CONV-017) : `exception.rs` (msg) et `exception_check.rs`
  grossissent — vérifie ≤450 l ; si dépassement, split (ex. sortir le nouveau
  check unchecked-dans-`!` dans un sous-module).

---

## 9. TL;DR pour la session d'implémentation

1. **A** (1 édition) : `!` = alias `throws` dans `functions.rs:46`. Build vert.
2. **B** : variant AST `TryPropagate` + walk + intercept `?` postfixe
   (`question_is_propagate`, FOLLOW-set conservateur §2.4) + arm lowering 1 ligne
   `=> convert_expression(ctx, inner)` (§2.5). Compléter les `match ExpressionKind`
   que le compilo signale. Build vert, `?` accepté, ternaire intact.
3. **B'** : factory `unchecked_in_error_set` (E0001) + free-fn `thrown_name_chain`
   + boucle de validation des `f.throws` (§3.1). (`throw new` /
   `class extends Exception` déjà faits.)
4. **C** : variant AST `CatchExpr` + walk + intercept `catch` postfixe (§4.3) +
   **fichier `ctrl/catch_expr.rs` complet** (§4.4, copier tel quel) + 2 factories +
   arm dispatcher. Désugare en HIR existant — zéro codegen, zéro variant HIR.
5. **D** : option `require_explicit_try` + `try_propagated_sites` + édition de l'arm
   `TryPropagate` (insert id) + **bloc non‑silence greffé dans `exception_check.rs`**
   (§5.1, gardé par le flag, single-fire) + factory `fallible_call_not_acknowledged`
   + **sweep** stdlib/samples/docs + retrait `throws`. SEULE phase qui casse — flip
   le flag dans le même commit que le sweep (§5.3).

Runtime, ABI, codegen, variants HIR, registry de checks : **tous inchangés**. Tout
le travail est parser + sema + sweep, comme annoncé par `AXLE_EXCEPTIONS.md` §6/§11.

*Fin du dossier préparé.*
