# Audit de cohérence du langage Axle — propositions ouvertes

> Source de détail pour les propositions de cohérence de syntaxe encore
> ouvertes. Chaque proposition porte un identifiant stable `PROP-XXX`
> réutilisable, référencé depuis `.claude/roadmap/remaining.md` §15.5.
> **Aucune implémentation ici** — uniquement la description actionnable
> que Claude Code exécute dans des tickets ultérieurs.

Conventions de sévérité :

| Sévérité | Critère |
|---|---|
| **P1** | Incohérence visible mais contournable, ou source future de bugs sema (e.g. deux syntaxes équivalentes) |
| **P2** | Confort d'écriture, complétude attendue (e.g. opérateur manquant standard) |

Légende statut : **HARM** = harmonize, **COMP** = complete, **DOC** = document.

---

## §1 Propositions de syntaxe (parser)

### PROP-002 · P1 · HARM — Nullable : adopter `T?` comme source unique

**Scope** : parser + AST Display + samples.

Trois orthographes coexistent pour le type nullable :

| Source | Forme |
|---|---|
| Source code | `T \| null` |
| AST Display | `T?` |
| Doc langage.md | `T?` |
| HIR | `Nullable(T)` |

```axle
let q : Box | null = null;        // accepté
let q : Box? = null;              // REJETÉ — `?` n'est pas un suffix type
```

**Proposition.** Adopter `T?` (forme doc) au parser :

1. Dans `parse_type`, après `parse_base_type` + `parse_array_suffix`, si
   `Token::Question` suit, wrapper en `Nullable`.
2. Retirer la branche `Token::Pipe + Token::Null`.
3. Sed des samples utilisant `T | null` → `T?`.

**Complexité.** Faible.

---

### PROP-027 · P1 · HARM — `let mut x` accepté mais redondant

**Scope** : parser.

`statements/variables.rs` consume un `mut` redondant :

```rust
// `let x` and `let mut x` both declare a mutable variable;
// the `mut` keyword is accepted as a redundant but legal form.
let _is_mut = self.match_token(&Token::Mut);
```

`let x` et `let mut x` déclarent tous deux une variable mutable — le
`mut` n'apporte rien et crée une confusion Rust-like.

**Proposition.** Rejeter `let mut x` au parser avec hint :
"`let` already declares a mutable binding ; use `const` for immutable".

**Complexité.** Triviale.

---

### PROP-029 · P1 · HARM — Class field separator : fixer `;` obligatoire

**Scope** : parser + samples.

`structs/mod.rs::parse_field_separator` accepte trois formes :

```rust
self.match_token(&Token::Comma);     // optional
self.match_token(&Token::Semicolon); // optional
Ok(())
```

```axle
class A {
    x : i32,
    y : i32;
    z : i32
}
```

… parse sans erreur, mélangeant `,`, `;`, et rien.

**Proposition.** Exiger **`;` obligatoire** entre fields (cohérent
Java/C++/TS class fields, et avec les interface methods). Trailing `;`
avant `}` accepté. Sed stdlib + samples.

**Complexité.** Moyenne (impact tests large mais sed-able).

---

### PROP-030 · P1 · HARM — Interface methods sans `fn`, class methods avec `fn`

**Scope** : parser + stdlib.

```axle
interface I {
    method(p : T) : R;          // PAS de `fn`
}

class C implements I {
    fn method(p : T) : R { ... }      // `fn` obligatoire
}
```

**Proposition.** Exiger `fn` partout (`parse_interface_decl` exige
`Token::Fn` avant le nom). Sed stdlib.

**Complexité.** Faible.

---

### PROP-036 · P1 · HARM — Trois manières d'attacher des méthodes

**Scope** : parser.

```axle
class Foo { fn method(...) : T { ... } }      // (1) Inline class body
struct Foo { fn method(...) : T { ... } }     // (2) Inline struct body
impl Foo { fn method(...) : T { ... } }       // (3) Separate impl block
```

**Proposition.** OOP classique pure : retirer le `impl` block. Aucun
sample n'utilise (3), et la stdlib est sur (1) inline class. Retirer
`Token::Impl` du dispatch et `impl_block.rs` (garder le token réservé
pour un usage futur).

**Complexité.** Faible (~50 LoC retirés).

---

### PROP-041 · P1 · COMP — `static fn` parsé, `static field` non

**Scope** : parser + sema.

`try_parse_method` consume `Token::Static` ; `parse_struct_field` ne le
lit pas :

```axle
class C {
    static fn factory() : C { ... }    // OK
    static count : i32;                 // PARSE ERROR
}
```

**Proposition.** Étendre `parse_field_modifiers` / `parse_struct_field`
pour consommer `Token::Static`. Sema : storage statique single-instance.
Codegen : LLVM global.

**Complexité.** Moyenne (4 étages).

---

### PROP-047 · P1 · COMP — Sous-patterns dans variant non supportés

**Scope** : parser + AST.

```axle
match opt {
    Some(x) => f(x),         // OK
    Some(0) => g(),          // PARSE ERROR — expected identifier
}
```

`patterns.rs` n'accepte que des identifiers dans les bindings de variant :

```rust
loop {
    bindings.push(self.expect_identifier()?);   // identifier seulement
    ...
}
```

**Proposition.** Remplacer `expect_identifier` par un `parse_pattern`
récursif. Renommer `bindings : Vec<String>` → `subs : Vec<Pattern>`.

**Complexité.** Moyenne.

---

### PROP-049 · P1 · COMP — `?.` SafeNav : asymétrie field / call / index

**Scope** : parser + AST + HIR + sema + codegen.

```axle
obj.method()        // MethodCall
obj?.method()       // (SafeFieldAccess) puis FunctionCall — DEUX étapes !
obj?[idx]           // PARSE ERROR
```

`obj?.method()` ne propage pas null comme attendu (il accède au field
de façon safe puis appelle, au lieu de court-circuiter sur null).

**Proposition.** Étendre `parse_postfix` sur `SafeNav` :

```text
obj?.method(args)  → SafeMethodCall { receiver, method, args }
obj?[idx]          → SafeIndexAccess { receiver, idx }
```

Ajouter les variants HIR / sema / codegen correspondants.

**Complexité.** Moyenne (4 étages).

---

### PROP-052 · P1 · COMP — Function type `fn(T) -> R` documenté mais non parsé

**Scope** : parser.

La doc liste `fn(T) -> R` comme fn-pointer type, et le HIR a
`HirType::Function(FunctionSig)`, mais le parser n'a pas de cas
`Token::Fn` dans `parse_base_type`.

**Proposition.** Ajouter dans `parse_base_type` :

```text
Token::Fn :
    advance
    expect LParen
    let params = parse_type_list_until(RParen)
    expect RParen
    let ret = if match Arrow then parse_type else Void
    Ok(AxleType::Function { params, return_type, is_async: false, is_variadic: false })
```

Le `->` reste lexable et trouve ici son usage légitime (return type des
fn-types).

**Complexité.** Faible.

---

## §2 Propositions sémantiques (sema)

### PROP-012 · P1 · DOC — `volatile` parsé puis ignoré

**Scope** : documentation OU codegen.

`language.md` :

> `volatile` (PARTIAL — not observed by codegen)

Le modifier `volatile` est consommé au parser mais silencieusement
ignoré par le codegen.

**Proposition.** Émettre un warning (catégorie W01xx) à chaque field
`is_volatile = true`, OU retirer le keyword du surface user et
introduire `atomic<T>` quand un vrai besoin atomics se présente.

---

### PROP-022 · P1 · DOC — `for-of` sur Array rejeté (E0517)

**Scope** : documentation (à terme : sema/codegen).

`sema/error/code.rs:E0517` :

> `for … of <expr>` iterable is not a `Range<T>` and the iterator-protocol
> lowering for arbitrary iterables (collections, strings, …) is not
> implemented yet.

Codegen `stmt/dispatcher.rs` :

```rust
match &iterable.ty {
    HirType::Range(elem_ty) => { /* ok */ }
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE))
}
```

En pratique, seul `for (i of 0..n)` fonctionne, alors que `language.md`
décrit `for (i of iter)` de façon générale. Le compile_fail sample
`for_of_int_iterable.axle` confirme le rejet.

**Proposition.** Doc fix immédiat : `for (i of <range>)` est la seule
forme supportée ; itérer un array/collection est rejeté E0517 ;
workaround = classic for loop. À terme, compléter le lowering pour Array.

---

### PROP-024 · P1 · COMP — Coercions string : `+ null` accepté, `+ i32` rejeté

**Scope** : sema.

- `s + 55` (s : string) — rejeté.
- `s + null` (s : string) — accepté silencieusement, produit `"null"`.
- `s = null` (s : string) — message erroné (`String` capitalisé).

**Proposition.** Rejeter aussi `string + null` (option stricte,
cohérente avec strict-types et avec le rejet de `string + i32`) : sema
check binary `+` quand un opérande est `String` et l'autre `NullLiteral`
→ E0001 (ou code dédié). Ajouter un compile_fail sample.

---

### PROP-057 · P1 · COMP — `use` module-qualifié rejeté

**Scope** : sema.

```axle
use std::math;
math::sqrt(2.0);     // rejeté — item-by-item uniquement
```

Seul l'import item-par-item est accepté ; le binding d'un namespace de
module n'est pas résolu (roadmap §5.1, path 1).

**Proposition.** Surface namespace binding quand `use <module-path>;`
est utilisé : walk les exports du module pour résoudre `alias::name`.

---

## §3 Manques de documentation (`.claude/docs/language.md`)

Chaque point ci-dessous décrit un comportement réel du compilateur qui
n'est pas (ou mal) documenté dans `language.md`. Action : documenter
l'état courant.

### PROP-042 · P1 · DOC — `extends` sur interface : parsé, signatures non propagées

`interface.rs` :

> Interface-to-interface inheritance is parsed for forward-compat; sema
> records the parent list on the HIR but doesn't yet propagate method
> signatures.

Documenter : `interface X extends Y` est parsé, mais les méthodes du
parent ne sont pas propagées (les classes doivent les re-déclarer).

---

### PROP-043 · P1 · DOC — Field inheritance non câblé

Les sous-classes ne voient pas les fields du parent (cf roadmap §11.4).
Documenter cette limitation dans `language.md`.

---

### PROP-044 · P1 · DOC — Ctor-throw avec `extends Exception` skip le user ctor body

Un constructeur d'une classe `extends Exception` saute le body utilisateur.
Documenter : pas de logique dans le ctor d'une exception personnalisée.

---

### PROP-055 · P1 · DOC — Doc parle de `u8` — type inexistant

`language.md` utilise `ptr<u8>`, mais aucun type unsigned n'existe dans
le lexer. Corriger : `ptr<i8>`, avec la note "unsigned types are not
exposed in surface syntax — use `i8` for byte buffers".

---

### PROP-056 · P1 · DOC — Clarifier la politique d'inférence

`language.md` affirme "No inference at the declaration site", mais `let x
= 5;` infère bel et bien le type. Réécrire la doctrine : `let` peut omettre
le type quand l'initializer est non-ambigu ; les signatures et fields
restent explicitement typés.

---

### PROP-058 · P1 · DOC — Implicit `this.` qualifier non documenté

Sample `class_methods.axle` :

```axle
class Counter {
    value : i32,
    fn double() : i32 {
        return value + value;          // ← non-qualified !
    }
}
```

Documenter : "Inside a method body, unqualified field reads default to
`this.<field>` when no local of the same name shadows it."
