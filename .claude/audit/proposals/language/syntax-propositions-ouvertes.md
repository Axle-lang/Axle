# Audit de cohérence du langage Axle — propositions ouvertes

> Les propositions de cohérence de syntaxe **encore ouvertes** (PROP-029, PROP-047, PROP-049), avec leur
> identifiant stable `PROP-XXX`, référencées depuis
> [`../../../roadmap/features.md`](../../../roadmap/features.md) §15.5.
> **Aucune implémentation ici** — uniquement la description actionnable.
>
> **Vérifié une par une contre l'arbre le 14 septembre 2026.** Quatorze des
> dix-neuf propositions du catalogue d'origine étaient closes et sont parties ;
> ce qui suit est ce qui tient encore, chacune reproduite dans l'arbre. Le
> détail de ce qui a été livré vit dans `git log` et dans
> [`../../decisions/axle-syntax-coherence-audit.md`](../../decisions/axle-syntax-coherence-audit.md), qui garde
> les deux décisions prises *contre* la proposition d'origine.

Conventions de sévérité :

| Sévérité | Critère |
|---|---|
| **P1** | Incohérence visible mais contournable, ou source future de bugs sema (e.g. deux syntaxes équivalentes) |
| **P2** | Confort d'écriture, complétude attendue (e.g. opérateur manquant standard) |

Légende statut : **HARM** = harmonize, **COMP** = complete, **DOC** = document.

---

## §1 Propositions de syntaxe (parser)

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
Java/C++/TS class fields). Trailing `;` avant `}` accepté. Sed stdlib +
samples.

**Complexité.** Moyenne (impact tests large mais sed-able).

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

### PROP-049 · P1 · COMP — `?.` SafeNav : pas d'accès indexé

**Scope** : parser + AST + HIR + sema + codegen.

```axle
obj?.method()       // SafeMethodCall — court-circuite sur null
obj?[idx]           // PARSE ERROR
```

`Token::SafeNav` ne branche que sur `(` ou un identifiant
(`parser/expressions/postfix.rs`) ; `SafeIndexAccess` n'existe ni dans l'AST ni
plus bas.

**Proposition.** Étendre `parse_postfix` sur `SafeNav` :

```text
obj?[idx]          → SafeIndexAccess { receiver, idx }
```

Ajouter les variants HIR / sema / codegen correspondants.

**Complexité.** Moyenne (4 étages).
