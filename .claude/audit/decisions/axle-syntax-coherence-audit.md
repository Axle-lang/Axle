# Axle — cohérence syntaxique : les deux décisions qui restent

> Audit d'origine : treize incohérences relevées à travers le lexer, le parser, sema,
> codegen, la stdlib et le corpus. **Vérifié le 9 août 2026 : le chantier est livré**
> (C1→C15), et le détail des quinze étapes vit dans `git log`. Ne survivent ici que les
> deux décisions qu'il ne faut pas rouvrir, parce qu'elles ont été prises *contre* la
> proposition initiale — et qu'un lecteur qui retrouverait la proposition sans la
> décision referait le travail à l'envers.

## 1. L'instanciation reste `new MyClass()`

La proposition d'origine alignait l'instanciation sur l'accès statique :
`MyClass::new()`, avec `constructor` remplacé. Elle a été **tentée puis abandonnée**
avant commit, et tranchée dans l'autre sens : `new X()` et le mot-clé `constructor`
restent. Seul l'accès statique *de méthode* passe par `::`.

La distinction qui la justifie : `::` nomme un chemin (module, variant d'enum, méthode
statique) ; `new` est un opérateur d'allocation, pas un chemin. Les fondre aurait fait
lire `MyClass::new()` comme un appel statique parmi d'autres, là où le site alloue et
construit.

## 2. Le nullable reste `T | null`

La proposition d'origine adoptait le suffixe `T?`. La décision retenue est de **garder
`T | null`**, et la spec a été alignée dans ce sens (`language.md`,
`sema/typing/{nullable-narrowing,assignability}.md`). Un éventuel `Optional<T>` est un
sujet distinct, pas une réécriture de la surface nullable.

> Cette décision est celle que le ledger contredisait : `features.md` §15.5 portait
> encore « PROP-002 : adopt `T?` nullable suffix at parser, drop `T | null` » comme une
> proposition P0 ouverte. Entrée retirée.

## Ce qui a été livré, pour mémoire

Tout le reste est dans l'arbre et gardé : l'accès statique en `::` (rejeté en `.` par
E0027, avec son sample `compile_fail`), la fusion des façades `math::` / `Math::` en une
seule surface, `let mut` rejeté au parse, le narrowing `is` avec `as` autorisé seulement
là où un `is` l'a prouvé, la visibilité réduite à `pub`, le mot-clé `impl` retiré de bout
en bout, le destructeur sur le membre réservé `drop()`, `KEYWORDS` resynchronisé avec son
test de complétude, et le corpus normalisé au `;` (1 339 insertions sur 326 fichiers,
via un fixeur utilisant le parser comme oracle). La normalisation a porté sur les
sources, pas sur la grammaire : `parse_field_separator`
(`axle_parser/src/declarations/structs/mod.rs:69-77`) accepte toujours indifféremment
la virgule, le point-virgule ou rien entre deux champs de classe. Le `;` de fin de
**statement**, lui, est bien exigé.
