# Audit consolidation — `axle_sema::assignability`

**Thématique** : règles d'assignabilité / sous-typage HIR, `is_subclass_of`,
partage de `MAX_INHERITANCE_DEPTH` avec le walk RTTI de codegen, soundness
du sous-typage (classes, interfaces, pointeurs, tableaux, nullable, numérique).

**Sévérité dominante** : S2 (un sous-typage tableau potentiellement non-sain +
une lacune de sous-typage interface→interface).

**Risque de régression** : faible pour les durcissements proposés — ils
resserrent les règles vers le sain (rejet d'un cas aujourd'hui accepté à tort)
et ajoutent des tests ; aucun ne change le comportement des programmes
valides existants (samples `compile_pass`).

**Périmètre lu intégralement** :
`crates/axle_sema/src/assignability/mod.rs` (532 l.) et
`crates/axle_sema/src/assignability/rules.rs` (279 l.), avec recoupement des
appelants (`LowerCtx::is_assignable_in` / `is_subclass_or_same`,
`hir_builder/expr/dispatch/calls/*`, `stmt/var_decl.rs`, `expr/coerce/type_ops.rs`),
du jumeau codegen (`axle_codegen/src/hir_codegen/expr/rtti.rs::reaches`),
des walkers frères (`axle_hir::program::queries`, `hir_checks/exception_check.rs`,
`hir_analyses/interface_vtables.rs`) et de la constante partagée
(`axle_common::limits::MAX_INHERITANCE_DEPTH`).

---

## Finding 1 — Sous-typage tableau covariant sous *widening* d'élément : relecture mémoire possible (`i8[] → i64[]`)

### Le fait

`array_compatible_for_init` recurse la compatibilité d'élément en **conservant
le contexte `VariableInit`**, qui autorise le widening entier :

```rust
// rules.rs:154-172
fn array_compatible_for_init(from, to, ctx, class_base) -> Option<bool> {
    if !matches!(ctx, AssignContext::VariableInit) { return None; }
    match (from, to) {
        (HirType::Array { elem: a, .. }, HirType::Array { elem: b, .. }) => {
            Some(is_assignable_dyn(a, b, ctx, class_base))   // ctx == VariableInit
        }
        ...
    }
}
```

et le contexte `VariableInit` accepte tout élargissement entier :

```rust
// rules.rs:256-268
AssignContext::VariableInit => {
    if from.is_integer() && to.is_integer() {
        return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
    }
    ...
}
```

Conséquence : `is_assignable_in(&i8_array, &i64_array, VariableInit)` renvoie
`true`. La règle byte-buffer voisine (`pointer_wrapper_compatible`,
rules.rs:135-139) prend soin d'exiger l'**égalité exacte** de l'élément
(`a == elem`, tous deux `i8`), mais le bras `Array → Array` ne pose aucune
contrainte de largeur : il délègue à la règle scalaire qui, elle, élargit.

La valeur source `i8[]` est représentable et atteignable hors littéral : un
paramètre `fn f(buf : i8[])`, un champ `i8[]`, ou un retour `i8[]` produisent
une valeur dont l'assignation `let x : i64[] = buf;` passe sema. (Le chemin
littéral `[1,2,3]` est protégé en amont par `array_init`, qui infère
l'élément depuis le premier élément — collections.rs:23-36 — mais cela ne
couvre pas les valeurs tableau déjà typées.)

### Pourquoi c'est un risque ou un bug

Un tableau n'est pas covariant sous le widening : `i8[]` et `i64[]` ont des
tailles d'élément différentes (1 vs 8 octets) et un *stride* GEP différent.
Si codegen indexe le slot `i64[]` sur un backing-store réellement `i8[]`, il
lit 8 octets par élément là où 1 seul est valide → relecture hors-bornes /
réinterprétation d'octets adjacents. C'est exactement le hazard que le
commentaire de la règle byte-buffer dit vouloir éviter
(« can therefore NOT be passed where a `Cls[]` would be indexed, which would
read out of bounds », rules.rs:131-134) — mais la garde n'a pas été reportée
sur le bras `Array → Array`. Le test `heapowned_nonbyte_does_not_flow_into_array`
verrouille le cas pointeur ; il n'existe **aucun** test verrouillant le cas
tableau→tableau à largeurs différentes.

Le sous-typage faux est ici une asymétrie sema/codegen au sens CONV-001 :
sema affirme « assignable », codegen transcrit un GEP de stride incohérent.

### Correction / durcissement proposé (iso-sémantique)

Exiger l'**identité de l'élément** pour le flux tableau→tableau (le cas
réellement sain : un `T[]` flotte dans un `T[]`, Static↔Dynamic restant
interchangeables sur la taille). Le widening n'a de sens que sur un scalaire
isolé, jamais sur le contenu d'un tableau partagé par pointeur :

```rust
(HirType::Array { elem: a, .. }, HirType::Array { elem: b, .. }) => {
    // L'élément doit être identique : un tableau est partagé par
    // pointeur, aucun widening d'élément n'est représentable (stride
    // GEP différent → relecture hors-bornes). Static↔Dynamic restent
    // interchangeables car seul l'élément gouverne le stride.
    Some(a == b)
}
```

Cela reste iso-sémantique pour tout programme sain (un `T[]` dans un `T[]`
identique passe toujours via le `from == to` initial ou ce bras), et rejette
proprement `let x : i64[] = i8Array;` avec le E0001 de mismatch déjà câblé
(var_decl.rs:184-193). Ajouter deux tests : `array_to_array_same_elem_flows`
(happy) et `array_to_array_widening_elem_rejected` (erreur).

### Sévérité
**S2** (sous-typage non-sain → miscompile potentiel à l'indexation ;
atteignable mais via une source tableau à élément étroit, pas par le chemin
littéral courant — d'où S2 plutôt que S1).

---

## Finding 2 — `is_subclass_of` ne gère pas le sous-typage interface → super-interface

### Le fait

Quand la cible `sup` est une interface, `is_subclass_of` délègue
intégralement à `class_implements` :

```rust
// mod.rs:49-54
if matches!(types.get(sup.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Interface { .. })) {
    return class_implements(types, sub, sup);
}
```

Or `class_implements` n'accepte que `sub` **classe** — il bail dès que le
nœud n'est pas `HirTypeDef::Class` :

```rust
// mod.rs:88-95
for _ in 0..MAX_INHERITANCE_DEPTH {
    let Some(class) = cur else { return false };
    let Some(HirTypeDef::Class { interfaces, base, .. }) = def(class) else {
        return false;   // sub est une Interface → rejet immédiat
    };
    ...
}
```

Donc si `sub` est elle-même une **interface** qui `extends sup`, le verdict
est `false` (hors le cas identité capté par `sub == sup` en tête). La doc de
`is_subclass_of` (mod.rs:30-35) annonce pourtant « on a `sup` interface it
also consults the implements/extends graph » — ce qui ne couvre que
classe→interface, pas interface→interface.

Atteignable : les paramètres typés interface existent
(`fn use_reader(r : Reader)`, sample `interface_dispatch.axle`) et le graphe
`interface … extends …` est un cas de première classe
(`interface_chain_reaches`, `HirTypeDef::Interface { extends }`). Un
`fn f(c : Closeable)` appelé avec une valeur statiquement typée `Reader` où
`interface Reader extends Closeable` serait rejeté à tort (E0001 / mismatch
d'argument).

### Pourquoi c'est un risque ou un bug

C'est un **faux négatif** de sous-typage : un programme sain (sous-interface
vers super-interface) est refusé. Pas de danger mémoire, mais une règle de
sous-typage incomplète et divergente de sa propre documentation. Le walk
`interface_chain_reaches` existe déjà et fait exactement le travail — il
n'est simplement pas branché sur le cas `sub` interface.

### Correction / durcissement proposé (iso-sémantique vis-à-vis des
programmes acceptés ; élargit l'acceptation aux programmes sains aujourd'hui
refusés)

Avant de tomber dans `class_implements`, traiter le cas `sub` interface via
le walk `extends` déjà présent :

```rust
if matches!(types.get(sup.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Interface { .. })) {
    // sub interface : super-typage par la chaîne `extends`.
    if matches!(types.get(sub.0 as usize).map(|(_, d)| d),
                Some(HirTypeDef::Interface { .. })) {
        return interface_chain_reaches(types, sub, sup);
    }
    return class_implements(types, sub, sup);
}
```

> Note de calibrage : ceci **change un comportement observable** (acceptation
> d'un cas aujourd'hui rejeté). Sous la contrainte « zéro feature, zéro
> changement de comportement » de cet audit, le livrable iso-sémantique est
> de **documenter la limite** (corriger la doc de `is_subclass_of` pour dire
> « classe → interface uniquement ; interface → super-interface n'est pas
> reconnu hors identité ») et d'ouvrir l'item dans `remaining.md`. La
> correction de fond ci-dessus est à réserver à un sprint « feature » dédié,
> avec un sample `compile_pass` interface→super-interface.

### Sévérité
**S3** (sous-typage incomplet + doc trompeuse ; faux négatif, pas de risque
mémoire).

---

## Finding 3 — Asymétrie d'idiome de cap de profondeur entre walkers frères

### Le fait

Le même invariant « borner le walk de hiérarchie par `MAX_INHERITANCE_DEPTH`
contre un cycle malformé » est codé sous **deux idiomes** qui ne bornent pas
à la même valeur :

| Walker | Forme | Liens suivis max |
|---|---|---|
| `is_subclass_of` (mod.rs:56) | `for _ in 0..MAX` | 64 |
| `class_implements` (mod.rs:88) | `for _ in 0..MAX` | 64 |
| codegen `reaches` (rtti.rs:107) | `while depth < MAX { depth += 1; }` | 64 |
| `interface_chain_reaches` sema (mod.rs:117) | `if depth > MAX` | 65 |
| `HirProgram::base_chain` (program/mod.rs:383) | `if depth > MAX` | 65 |
| `class_extends`/`class_implements` (queries.rs, via `base_chain`) | `> MAX` | 65 |
| `exception_check::thrown_name_chain` (l.263) | `if depth > MAX` | 65 |

Les caps `is_subclass_of` (sema, 64) et `reaches` (codegen RTTI, 64) sont
heureusement **symétriques** — c'est le couple le plus critique pour le
contrat « sema décide / codegen transcrit », et il est sain. En revanche le
`class_implements` *local* à `assignability` (64) et le `class_implements`
*de `HirProgram`* (queries.rs, 65 via `base_chain`) divergent d'un cran.

### Pourquoi c'est un risque ou un bug

Pratiquement inoffensif : aucun programme réel n'a une chaîne d'héritage de
64-65 niveaux, et au-delà du cap les deux idiomes répondent `false`
(fail-safe). Mais c'est une dette : deux fonctions homonymes
(`class_implements` dans `assignability` vs dans `HirProgram::queries`) avec
deux bornes différentes invitent un futur refactor à supposer l'égalité et à
introduire une vraie divergence sema/codegen. Le commentaire d'`exception_check`
dit même « Same depth cap as `assignability::is_subclass_of` » alors que les
formes (`> MAX` vs `0..MAX`) diffèrent d'une itération.

### Correction / durcissement proposé (iso-sémantique)

Unifier l'idiome sur une seule forme (`for _ in 0..MAX_INHERITANCE_DEPTH`,
qui est la plus lisible et n'a pas d'off-by-one), et — mieux — extraire un
helper unique consommé par tous les walkers de chaîne `base` :
`axle_hir::HirProgram::base_chain` existe déjà et borne à 65 ; faire que
`is_subclass_of` et `reaches` réutilisent un itérateur de chaîne partagé
(ou au minimum la même borne) supprime structurellement la possibilité de
divergence. À défaut d'extraction, aligner les trois formes `0..MAX` et
`> MAX` sur une seule, et corriger le commentaire d'`exception_check`.
Comportement inchangé pour toute chaîne < 64.

### Sévérité
**S3** (dette anti-drift ; pas de bug observable aujourd'hui).

---

## Finding 4 — `class_implements` est dupliqué entre `assignability` et `HirProgram::queries`

### Le fait

`assignability::class_implements` (mod.rs:83-105) et
`assignability::interface_chain_reaches` (mod.rs:110-127) sont des copies
quasi mot-pour-mot de `HirProgram::class_implements` (queries.rs:236-249) et
`HirProgram::interface_chain_reaches` (queries.rs:255-271). La doc le
reconnaît : « Mirrors `axle_hir::HirProgram::class_implements` but over the
bare `&[(TypeId, HirTypeDef)]` table the late checkers hold » (mod.rs:79-82).
La justification (le `ReturnTypeChecker` ne tient qu'un slice
`&[(TypeId, HirTypeDef)]`, pas un `&HirProgram`) est réelle, mais deux corps
d'algorithme identiques restent un canal de drift (cf. Finding 3 : ils
bornent déjà à 64 vs 65).

### Pourquoi c'est un risque ou un bug

Toute évolution de la sémantique « implements » (p. ex. interfaces par
défaut, héritage diamant) devra être appliquée à deux endroits ; l'oubli de
l'un produit une divergence sema↔sema silencieuse. C'est précisément la
classe d'erreur que la SSOT (§2 CONVENTIONS) vise à éliminer.

### Correction / durcissement proposé (iso-sémantique)

Faire de la version « slice » la **seule** implémentation et faire que
`HirProgram::class_implements` délègue à elle en passant `&self.types`.
`HirProgram` détient `types: Vec<(TypeId, HirTypeDef)>` (ou équivalent
indexable) — l'algorithme libre sur slice est strictement plus général. La
version `HirProgram` devient un wrapper d'une ligne, exactement comme
`LowerCtx::is_subclass_or_same` est déjà un wrapper de `is_subclass_of`.
Un seul corps, une seule borne (résout aussi le Finding 3 pour `implements`).

### Sévérité
**S3** (duplication / SSOT).

---

## Finding 5 — Doc `is_subclass_of` : nom et contrat partiellement trompeurs

### Le fait

`is_subclass_of(types, sub, sup)` renvoie aussi `true` pour « `sub` est une
classe qui *implémente* l'interface `sup` » (mod.rs:49-54). Le nom dit
« subclass » ; le contrat réel est « subtype » (subclass OU implements). La
doc l'explique mais le nom appelé partout (`is_subclass_or_same`,
`is_subclass_of`) sous-vend la sémantique interface. C'est cohérent avec
l'usage (le `User↔User` arm appelle `class_base` pour les deux cas), donc
pas un bug — une imprécision de nommage relevée par CONV (nommage précis).

### Pourquoi c'est un risque ou un bug

Un lecteur peut supposer que `is_subclass_of` ne couvre QUE l'héritage de
classe et ajouter, ailleurs, une seconde vérification d'interface redondante
(ou inversement supposer qu'elle ne gère pas les interfaces et la
court-circuiter). Risque de bug induit, pas de bug présent.

### Correction / durcissement proposé (iso-sémantique)

Aucune action de code obligatoire (renommer toucherait beaucoup d'appelants
et n'est pas iso-effort). À défaut de renommage, ancrer le contrat dans la
doc des deux entrées (`is_subclass_of` ET `LowerCtx::is_subclass_or_same`)
en une phrase : « *subtype* relation: identité, sous-classe transitive, OU
classe implémentant l'interface cible. N'inclut pas interface→super-interface
(cf. Finding 2). » Cela aligne le nom sur la réalité documentée.

### Sévérité
**S4** (info / nommage-doc).

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour éviter toute correction destructrice, les points suivants ont été
vérifiés et sont corrects :

- **Aucun `unwrap`/`expect`/`panic` masquant une erreur** dans le périmètre.
  Le seul `numeric_rank(from).unwrap_or(0)` (rules.rs:260) est gardé par
  `from.is_integer()` et le `unwrap_or` est un défaut défensif inoffensif.
- **Indexation `types[id]`** : tous les accès passent par `types.get(...)`
  avec `let … else { return false }` (mod.rs:60, 84, 121) — aucun `[]` nu,
  aucun panic d'index possible sur un `TypeId` corrompu.
- **Caps de cycle présents partout** : chaque walk de hiérarchie est borné
  (Finding 3 ne concerne que l'harmonisation de la *valeur*, pas l'absence
  de garde).
- **Règle byte-buffer `i8[]`** (rules.rs:135-139) : correctement restreinte
  à `i8` exact et verrouillée par deux tests
  (`heapowned_byte_buffer_flows_into_byte_array`,
  `heapowned_nonbyte_does_not_flow_into_array`). Modèle à recopier sur le
  bras tableau→tableau (Finding 1).
- **Symétrie du cap sema↔codegen** (`is_subclass_of` 64 / `reaches` 64) :
  saine, c'est le couple critique CONV-001.
- **`pointer_wrapper_compatible`** : le *threading* du `class_base` à travers
  les wrappers est correct et testé
  (`class_base_threaded_through_pointer_wrappers`) ; la restriction de la
  cible interface à un `User(_)` *nu* (commentaire rules.rs:101-108) est
  justifiée et évite de casser `Shared<Cell> = new shared Cell()`.
- **`nullable_absorbs`** : direction unique `T → Nullable<T>`, le retour
  `Nullable<T> → T` est explicitement refusé (rules.rs:223-227) — pas de
  perte silencieuse de garde null. Sain.
- **Exhaustivité des `match`** : aucun `_ =>` masquant un variant `HirType`
  futur dans une décision de shape (les `_ => None` / `_ => false` sont des
  fall-through de cascade de règles, légitimes ; ce module n'est pas un
  dispatcher HIR au sens CONV-002/003).
- **Tailles de fichier** : mod.rs 532 l. mais ~270 l. de production (le reste
  = `#[cfg(test)]`), rules.rs 279 l. — sous le cap CONV-017 en lignes prod.

### Lacunes de tests relevées (CONV-032/033)

- Aucun test pour le flux `Array → Array` (ni same-elem accepté, ni
  widening-elem rejeté) → à ajouter avec le durcissement Finding 1.
- Aucun test pour le sous-typage interface (classe→interface via
  `is_subclass_of`, ni le cas interface→super-interface refusé du Finding 2).
  Les tests actuels n'exercent que classe↔classe et primitifs.
- `class_implements` / `interface_chain_reaches` ne sont couverts par
  **aucun** test unitaire dans ce module (seulement indirectement via les
  samples e2e).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---|---|---|---|
| 1 | Sous-typage tableau covariant sous widening (`i8[] → i64[]`) → relecture hors-bornes possible | `rules.rs:154-172` (+ `256-268`) | **S2** | Exiger `a == b` sur le bras `Array→Array` ; 2 tests |
| 2 | `is_subclass_of` ne reconnaît pas interface → super-interface (faux négatif) | `mod.rs:49-54`, `83-95` | **S3** | Doc d'abord (iso-sémantique) ; fix de fond en sprint feature |
| 3 | Idiome de cap de profondeur divergent (64 vs 65) entre walkers frères | `mod.rs:56,88,117` ; `rtti.rs:107` ; `queries.rs` ; `exception_check.rs:263` | **S3** | Unifier l'idiome / un seul itérateur de chaîne ; fixer le commentaire |
| 4 | `class_implements`/`interface_chain_reaches` dupliqués sema vs `HirProgram` | `mod.rs:83-127` ↔ `queries.rs:236-271` | **S3** | Déléguer `HirProgram` à l'impl slice (SSOT) |
| 5 | Nom `is_subclass_of` sous-vend la sémantique interface | `mod.rs:30-41` | **S4** | Préciser le contrat en doc des deux entrées |

**Priorité d'exécution** : Finding 1 (sûreté mémoire, fix local et testable),
puis Finding 4 (SSOT, supprime structurellement les Findings 3 partiellement),
puis Findings 2/5 (doc), Finding 3 (harmonisation).
