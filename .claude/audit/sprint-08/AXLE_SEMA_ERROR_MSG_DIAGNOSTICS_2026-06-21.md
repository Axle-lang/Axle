# Audit — `axle_sema::error` + `error/msg/` — centralisation des diagnostics

**Périmètre** : `crates/axle_sema/src/error/` (`mod.rs`, `code.rs`, `diag.rs`)
et `crates/axle_sema/src/error/msg/*.rs` (20 modules thématiques).
Vérifications croisées sur les sites producteurs (`hir_builder/`, `hir_checks/`)
pour la conformité CONV-008/009/024 du système de messages.

**Thématique** : centralisation des messages (factories `SemanticError::*`,
macro `def_error!`), interdiction du `format!` multi-ligne au site,
interdiction du `{:?}` sur un type, couverture des codes `E0xxx`, spans réels.

**Sévérité dominante** : S4 (dette/info). **Aucun S1, aucun S2.**

**Risque de régression des corrections proposées** : très faible — toutes les
propositions sont des déplacements de texte ou des ajouts de tests, strictement
iso-sémantiques (mêmes codes, mêmes chaînes rendues, mêmes spans).

---

## Synthèse d'état SAIN (pour calibrer et éviter une « correction » destructrice)

Le sous-système d'erreurs de `axle_sema` est l'un des plus propres du dépôt sur
son axe. Avant les findings, ce qui est vérifié sain et ne doit **pas** être
touché :

- **Macro `def_error!` (diag.rs:136-158)** : SSOT réelle. Génère le corps du
  constructeur + colocalise la chaîne de format avec la signature, capture les
  args via implicit format-arg (Rust 2021), appende `span` en dernier
  positionnel. Les deux formes (avec/sans `hint`) sont correctes ; la forme
  `hint` passe bien `format!($hint)` donc le hint capture aussi ses args.
- **`SemanticErrorData` + `with_data` (diag.rs:33-109)** : modèle d'état
  machine-lisible bien conçu, `#[default] None`, variantes peuplées uniquement
  par les factories qui portent une quick-fix (E0002 `UndefinedName`,
  `StdlibTypeNeedsUse`). Pas d'état illégal représentable.
- **`ErrorCode` wire-encoding (code.rs:214-251)** : la macro `error_code_wire!`
  dérive `stable_id` ET `from_stable_id` d'une liste unique ; le `match` est
  exhaustif donc ajouter un variant sans le lister est une erreur de
  compilation. Découplage explicite de `Debug`/`Display` documenté. Bien testé
  (round-trip, display==stable_id, unknown→None).
- **Aucun `format!("{:?}", *_ty)`** dans tout `error/` (CONV-009) : la seule
  occurrence de `{:?}` y est un **commentaire** (`types.rs:160`) qui documente
  précisément l'évitement. Les `{:?}` du reste de `axle_sema` sont tous dans
  des `#[cfg(test)]`, dans `pretty/hir_dump` (dumper de debug, pas un
  diagnostic utilisateur), ou dans les messages de `assert!` de `tables.rs`
  (invariant interne, pas un message utilisateur).
- **Aucun `Span::dummy()`** dans `error/` (CONV-024). Les factories prennent
  toutes un `span: Span` réel fourni par l'appelant.
- **Aucune construction par littéral de struct `SemanticError { … }`** hors de
  `diag.rs` : tous les sites passent par `new` / `with_hint` / une factory.
  Le canal de drift de message est fermé.
- **`field_not_visible` (access.rs:50-60)** rend la visibilité via le `Display`
  de `axle_ast::Visibility` (« private »/« protected »), pas via `{:?}`.
- **`int_literal_out_of_range` (types.rs:152-178)** : le `match` sur `HirType`
  pour nommer le type entier a un bras `_ => "<sized int>"` **justifié** — il
  ne masque pas un variant utile (les types non-entiers ne peuvent pas
  atteindre ce site) et le commentaire explique que c'est pour rester sans
  `{:?}`. Acceptable.

Conclusion de calibrage : il n'y a **rien à réparer en urgence** ici. Les
findings ci-dessous sont de la dette de cohésion et des lacunes de test.

---

## Findings

### 1. Texte de label secondaire construit en `format!` inline au site (CONV-008, angle mort du watchdog)

**Le fait.** Le seul producteur de `with_label` côté sema construit la chaîne
du label secondaire en `format!` directement au site d'appel :

```rust
// crates/axle_sema/src/hir_builder/stmt/var_decl.rs:187-193
let declared_pretty = ctx.pretty_type(slot_ty);
let init_pretty = ctx.pretty_type(&init.ty);
let label = format!("declared as {}", declared_pretty);
ctx.err(
    SemanticError::var_decl_type_mismatch(&declared_pretty, &init_pretty, init.span)
        .with_label(decl_span, label),
);
```

Le watchdog `tools/check_no_format_in_diag.sh` ne le voit pas : (a) c'est un
`format!` mono-ligne (le watchdog ne flague que le multi-ligne), et (b) son
heuristique de contexte ne reconnaît que `internal_err(` / `unsupported(` /
`.message(` / `Err(` dans les 4 lignes précédentes — jamais `.with_label(`.

**Pourquoi c'est un risque.** C'est un fragment de texte utilisateur
(« declared as … ») vivant hors des factories `error/msg/*`. CONV-008 veut que
*tout* message utilisateur soit dans une factory typée : le label est aussi
visible que le message principal dans le rendu ariadne. Si une autre forme de
diagnostic « declared as … here » apparaît un jour, la formulation divergera.

**Correction proposée (iso-sémantique).** Ajouter au module `types.rs` (à côté
de `var_decl_type_mismatch`) un petit formateur de label, comme le précédent
`pre_pass_label::*` de `internal.rs`, et l'appeler au site :

```rust
// error/msg/types.rs — module sibling, &'static-style label builder
pub mod decl_label {
    pub fn declared_as(ty_pretty: &str) -> String {
        format!("declared as {ty_pretty}")
    }
}
```

Le rendu est identique au caractère près ; le seul changement est l'origine de
la chaîne. (Cf. le précédent exact : `error::msg::internal::pre_pass_label`.)

**Sévérité : S4** (dette de centralisation, fragment mono-ligne, angle mort
mécanique).

---

### 2. Trois messages passent par l'échappatoire générique `type_mismatch` au lieu d'une factory nommée (CONV-008)

**Le fait.** `SemanticError::type_mismatch(message, span)` est l'échappatoire
documentée « prefer one of the named factories when it fits » (types.rs:9-14).
Trois sites l'utilisent avec un littéral de message statique au lieu d'une
factory dédiée :

```rust
// hir_builder/type_def/class.rs:250
ctx.err(SemanticError::type_mismatch(
    "class base must be a named type (interfaces or classes)", span));

// hir_builder/types/mod.rs:309
self.errors.push(SemanticError::type_mismatch(
    "SIMD vector lane must be a numeric primitive (i8..i64 / f32 / f64)", self.span));

// hir_builder/types/mod.rs:327
self.errors.push(SemanticError::type_mismatch(
    "`Inferred` type leaked into HIR construction", self.span));
```

**Pourquoi c'est un risque.** Ce sont des messages statiques (pas de `format!`,
donc pas de risque de drift de copie immédiat), mais ils contredisent la propre
règle documentée du module : un message utilisateur identifiable devrait être
une factory nommée pour qu'un `grep SemanticError::class_base_not_named`
retrouve le site unique. Tant qu'ils restent des `&str` inline au site, le
texte n'est pas indexable par nom.

Le cas `mod.rs:327` (« `Inferred` type leaked into HIR construction ») est en
outre **mal classé** : c'est un invariant compilateur (un `Inferred` n'aurait
jamais dû atteindre la construction HIR), pas un type-mismatch utilisateur. Il
appartient sémantiquement à `internal.rs` (famille « internal: … — this is a
compiler bug ») et non à la famille E0001 type-mismatch.

**Correction proposée (iso-sémantique).** Promouvoir les deux premiers en
factories `def_error!` dans `types.rs` (mêmes E0001, mêmes textes) :
`class_base_not_named()` et `simd_lane_not_numeric()`. Pour le troisième,
ajouter `SemanticError::inferred_leaked_into_hir()` dans `internal.rs` avec la
formulation « internal: … — this is a compiler bug — please report it » ; le
code reste E0001 (comme les autres `internal.rs`) donc **aucun changement de
code observable**, seul le wording du hint/suffixe interne s'aligne. Si on veut
rester strictement zéro-changement de chaîne rendue, garder le texte exact et
ne déplacer que l'origine.

**Sévérité : S4** (dette de centralisation + une classification à corriger).

---

### 3. Cohésion des familles : E0292 (vectorize) logé dans `flow.rs`, séparé de la famille SIMD `simd.rs`

**Le fait.** `vectorize_width_unsupported` (E0292) vit dans
`error/msg/flow.rs:86-94`, alors que toute la famille de dispatch vectoriel
(E0714…E0718, E0727) vit dans `error/msg/simd.rs`. Le `//!` de `flow.rs`
annonce « break/continue, return coverage, condition typing, reachability,
throw, for…of » — `@vectorize` n'y a aucune cohésion thématique.

```rust
// error/msg/flow.rs:86  — orphelin dans le module flow
def_error!(
    vectorize_width_unsupported(width: u32, max: u32) = E0292,
    "`@vectorize(width: {width})` exceeds the target's maximum lane count (max {max})", …);
```

Symétriquement, le `code.rs` documente E0292 comme « Raised by
`vectorize_width_unsupported` in `error::msg::flow` » (code.rs:64-67) — la doc
acte donc l'emplacement bancal au lieu de le corriger.

**Pourquoi c'est un risque.** CONV-018 : un fichier = une responsabilité,
dossiers/regroupements par taxonomie du langage. Un lecteur qui cherche « où
est la diagnostic de largeur de vectorisation » regarde `simd.rs`, pas
`flow.rs`. C'est de la friction de navigation, pas un bug.

**Correction proposée (iso-sémantique).** Déplacer `vectorize_width_unsupported`
de `flow.rs` vers `simd.rs` (les blocs `impl SemanticError` fusionnent à la
compilation, donc la surface d'appel `SemanticError::vectorize_width_unsupported`
ne bouge pas). Mettre à jour la phrase de `code.rs:64-67` en conséquence
(CONV-035 : doc dans le même commit). Zéro changement de code/texte rendu.

**Sévérité : S4** (cohésion de module / navigation).

---

### 4. Lacunes de tests unitaires sur la couche d'erreurs (CONV-032/033)

**Le fait.** Le seul module de `error/` portant des tests unitaires est
`code.rs` (round-trip wire-encoding). Aucun test ne couvre :

- le **`Display` de `SemanticError`** (diag.rs:112-120) — le format exact
  `error[Exxxx]: <msg>` puis `\nhelp: <hint>`. C'est la sortie textuelle que
  voit l'utilisateur final ; un changement involontaire (ex. retirer le `\n`,
  changer `help:`) passerait inaperçu.
- la **macro `def_error!`** sur ses deux formes (avec / sans `hint`) : qu'une
  factory générée produise bien le bon `code`, que `hint` soit `Some` dans la
  forme hint et `None` dans l'autre, et que les args soient capturés dans
  l'ordre avec `span` en dernier.
- `with_label` / `with_data` : qu'ils empilent bien le label et qu'ils
  remplacent bien `data`.

**Pourquoi c'est un risque.** Le `Display` et la macro sont le cœur de rendu de
*toutes* les ~120 factories. Une régression de format y est une régression
massive et silencieuse côté CLI/LSP. CONV-033 exige happy-path + au moins un cas
limite par unité testée ; ces unités centrales n'en ont aucun.

**Correction proposée (iso-sémantique, ajout pur).** Ajouter un
`#[cfg(test)] mod tests` à `diag.rs` :

- `test_display_renders_code_message_then_hint` — construire via une factory
  `division_by_zero` (qui a un hint), asserter la sortie exacte sur deux lignes.
- `test_display_without_hint_has_no_help_line` — via `break_outside_loop`.
- `test_def_error_hint_form_sets_some_hint` / `…_plain_form_sets_none`.
- `test_with_label_appends` / `test_with_data_replaces`.

Tous en `Span::dummy()` (toléré en test) — aucune touche au code de prod.

**Sévérité : S3** (lacune de test sur du code central ; CONV-033 est « hard »
via reviewer mais structurellement greppable comme manquant).

---

### 5. (Information) Codes partagés entre factories — vérifié intentionnel, pas un finding

**Le fait.** `E0719` est minté par **deux** factories (`await_on_task` et
`join_on_future`, concurrency.rs:40 et :58) ; `E0713` par deux
(`spawn_target_not_direct`, `spawn_builtin`, unsupported.rs:73/81) ; E0001 par
25+. `E0006` apparaît dans `access.rs` ET `concurrency.rs` (`timeout_arity`).

**Pourquoi ce n'est pas un bug.** C'est documenté et voulu : `code.rs:19-25`
acte E0001 comme catch-all assumé, et le splitter serait user-observable. Les
deux producteurs d'E0719 portent des wordings distincts (mauvais verbe dans un
sens ou dans l'autre) mais la même classe sémantique « mauvais verbe de
consommation entre les deux mondes de concurrence ». C'est exactement le
pattern « un code = une classe, plusieurs sites/wordings » légitime.

**Action : aucune.** Mentionné pour calibrage (ne pas « unifier » ces
factories : la séparation porte le wording adapté à chaque site).

**Sévérité : S4 (info).**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV | Sévérité | Régression si corrigé |
|---|---------|---------------|------|----------|------------------------|
| 4 | Tests manquants sur `Display`, `def_error!`, `with_label/with_data` | `error/diag.rs:112-158` | CONV-032/033 | **S3** | Nulle (ajout pur) |
| 1 | Label secondaire en `format!` inline (angle mort watchdog) | `hir_builder/stmt/var_decl.rs:189` | CONV-008 | S4 | Nulle |
| 2 | 3 messages via `type_mismatch` générique au lieu de factory nommée ; 1 mal classé (devrait être `internal`) | `type_def/class.rs:250`, `types/mod.rs:309,327` | CONV-008 | S4 | Nulle |
| 3 | `vectorize_width_unsupported` (E0292) logé dans `flow.rs` au lieu de `simd.rs` | `error/msg/flow.rs:86` | CONV-018/035 | S4 | Nulle |
| 5 | Codes partagés multi-factories — vérifié intentionnel | `concurrency.rs`, `unsupported.rs` | — | S4 (info) | — (ne pas toucher) |

**Verdict global.** Sous-système sain et bien architecturé. Zéro problème de
sûreté mémoire (pas d'`unsafe`, pas de ptr ici), zéro panic/unwrap masquant une
erreur, zéro `{:?}` ou `Span::dummy()` en prod dans le périmètre. Les findings
sont de la dette de cohésion (déplacements de texte) et une lacune de test sur
le cœur de rendu. Priorité réelle : finding #4 (tester `Display` + `def_error!`).
