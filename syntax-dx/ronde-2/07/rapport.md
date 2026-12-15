# Motifs, énumérations et `match` sur bool — angle 07 (round 2)

> Périmètre: lecture seule du dépôt et des scratchpads. Rien n'est compilé: la syntaxe décrite
> ci-dessous est la **cible**. Le programme cible complet est dans `snippet.axle` (même dossier).
> Décision du coordinateur, ferme: **`if` n'est pas une expression**. Aucun `x = if (c) {…}`, aucun
> `return if (…)`. Le choix d'une valeur s'écrit `match c { true => A, false => B }`.

## 0. Corrections à SYNTHESE.md et au brief

| Point | Ce que dit le document | Ce que le dépôt dit |
|---|---|---|
| R10, `if` expression | « décision D8 du v0.23 » | **Faux pour le numéro.** D8 = `==` strict, `===` retiré, `@derive(Eq, Ord, Hashable)` (registre, tableau D1–D14, l. 1223). Le `if` expression est **D11** (l. 1226), statut « Not started », parseur `infix.rs:45` encore sur le ternaire. Décision retirée de cette cible par le coordinateur: `if` reste une instruction. |
| Q12, bras `=> { …; VALEUR }` | « Oui, le registre dit que le code est l'arbitre » | Le registre (§3.8, ligne « FALSE ») confirme que le bras à bloc rend sa valeur finale. **Mais** `docs/public/language/pattern-matching.md` (note sous « Anatomy ») dit l'inverse: « un bloc ne rend pas de valeur ». Contradiction doc/code non listée dans SYNTHESE §5. |
| R9.1, `Rect(h, w)` | « compile et calcule faux » | Surtout faux sur « calcule faux »: la liaison est **positionnelle** (c'est la règle). Le défaut réel: les noms d'une charge positionnelle ne sont pas vérifiés, et aucune charge nommée n'existe dans la grammaire. |
| Brief, « E0001 pour or-pattern sans liaison » | — | Inexact. Un or-motif **sans** liaison (`1 \| 3 \| 5`) est accepté. E0001 (`or_pattern_binding`) frappe l'or-motif **avec** liaison. |
| Q10, « MAJUSCULE = constante » | règle proposée | Le compilateur ne connaît **aucune règle de casse**. Il décide par déclaration: constante en portée → comparaison; variante de l'enum du scrutinee → variante; sinon liaison (`pattern_lower.rs` l. 45–72). Conséquence: un nom majuscule inconnu devient une **liaison silencieuse**. |

## 1. Lexique des noms dans un motif (règle de casse)

Le sens d'un nom dans un motif est fixé par son **orthographe**, jamais par le type du scrutinee.
Trois classes:

| Classe | Forme lexicale | Sens |
|---|---|---|
| liaison | commence par une minuscule ou `_` (`n`, `other`, `_x`) | nouveau local |
| constante | ne contient que majuscules, chiffres, `_` avec au moins une lettre (`SPACE`, `EPS`, `A`) | égalité avec la constante en portée |
| nom de variante | commence par une majuscule et contient une minuscule (`Red`, `Rect`) | variante de l'enum du scrutinee, nue ou qualifiée |

Mots réservés: `_` (joker), `null`, `true`, `false`.

Règles associées:

1. Une constante toute en majuscules doit exister et avoir un type comparable (entier, `bool`, `char`, `string`). Sinon **erreur**, plus de liaison silencieuse.
2. Une liaison minuscule qui porte le nom d'une constante en portée est **refusée**: « écrire `TAB` pour comparer, ou renommer la constante ». Une liaison ne masque jamais une constante.
3. Une variante doit être écrite en capitale initiale suivie de minuscules. Une variante en capitales (`OK`) doit être qualifiée (`Status::OK`), sinon elle lit comme une constante.
4. Un nom capitalisé qui n'est pas variante du scrutinee est une **erreur**, pas une liaison (`Missing` sur `i32`).
5. Les constantes `f64` et objets sont **refusées** en motif (aujourd'hui: liaison silencieuse, `pattern-matching.md` « Const-equality »).

Pourquoi: `Empty` nu sur un `i32` ne peut pas être une liaison qu'on a voulu; `EPS` f64 ne peut pas être une liaison qu'on a voulu. Le registre (D1-bis, « une règle qui change avec le contenu du type est un défaut », mémoire `deterministic-semantics`) demande que la forme seule décide.

Coût (à vérifier sur les samples avant de coder): les samples `match_arm_names_a_global_const_compares` et `match_const_pattern` utilisent des MAJUSCULES, donc compatibles. `match_arm_names_a_local_binds_it` (`n2`, local minuscule) reste liaison. Aucun sample ne fige une constante minuscule en motif, mais les `const` de `tests/samples/` ne sont pas toutes passées au crible.

## 2. Variantes à charge

### 2.1 Déclaration

Une variante porte **soit** une charge positionnelle `V(T, …)`, **soit** une charge nommée `V { f : T, … }`, jamais les deux. Les deux formes existent dans les scratchpads (05: `Died { entity : EntityId, cause : DeathCause }`; 06: `Number { value : f64 }`), et `tour.md` L67 n'a que la positionnelle.

### 2.2 Forme nue (« n'importe quelle charge »)

**Règle**: `V` sans parenthèses ni accolades correspond à **toute** charge de `V`, y compris `V` sans charge; **aucune liaison**. Valable pour les deux formes de déclaration. `Expr::Number | Expr::Text` (scratch 06, L465) a exactement ce sens.

- `V()` et `V {}` sont **refusés** (deux graphies pour une intention). Écrire `V`, ou `V(_, _)` / `V { f: _ }` quand on veut énumérer.
- Aujourd'hui `V()` et `V` sont identiques (`pattern_variant.rs`: `!bindings.is_empty() && …` ne déclenche rien quand la liste est vide). Le comportement est le même; seule la graphie change.

### 2.3 Charge positionnelle `V(a, b)`

- Une liaison par champ, **arité exacte**. `Circle(a, b)` sur un champ → erreur d'arité.
- `_` dans une position: joker, pas de liaison. (À vérifier: `expect_identifier` ne mentionne pas `_`.)
- Forme nommée sur variante positionnelle `Circle { r }` → erreur « Circle a des champs positionnels: écrire `Circle(r)` ».

### 2.4 Charge nommée `V { f, g: pat }`

- Raccourci `f` ≡ `f: f` (liaison de même nom). Le parseur exige aujourd'hui `:` (`patterns.rs` l. 55–57): le raccourci est donc **nouveau**, à ajouter au parseur. Même raccourci pour les classes (`Point { x }`).
- Liste partielle: les champs non listés sont ignorés.
- Champ inconnu → erreur. Champ répété → erreur (`Rect { w, w }`).
- Sous-motifs: tout motif (littéral, liaison, imbriqué). Les sous-motifs imbriqués dans une variante sont **PROP-047** (P1, ouvert, `.claude/audit/proposals/language/syntax-propositions-ouvertes.md` l. 53): aujourd'hui `Some(0)` est une erreur de parse.

### 2.5 Qualification

- `Enum::V` et `V` nu sont résolus **contre l'enum du scrutinee**. Un préfixe qui n'est pas cet enum est une **erreur** (aujourd'hui `pattern_variant.rs` l. 71–75 fait `rsplit("::")` et ignore le préfixe: `Expr::Lambda` sur un scrutinee `Shape` serait accepté si `Shape` avait un variant `Lambda`).
- Variante bare inconnue (`Purple` sur `Color`): aujourd'hui **liaison silencieuse** (`bare_name_is_enum_variant` renvoie faux, `pattern_lower.rs` l. 58–70). Cible: erreur.

## 3. Liaisons

- Chaque liaison crée un local dont le type est celui du composant **après narrowing** (§5).
- Un nom ne peut être lié deux fois dans un même motif (`Rect { w, w }`).
- Une liaison ne peut pas porter le nom d'une constante en portée (§1).
- Un motif `A | B` lie les mêmes noms, de même type, dans toutes les branches (§6).

## 4. `null` et narrowing dans les bras suivants

- `null` est un mot-clé (`parse_base_pattern`, `Token::Null`). Il n'est jamais une liaison. Déjà le cas.
- `null` sur un scrutinee non nullable: **erreur** (aujourd'hui E0001, `null_pattern_on_non_nullable`).
- **Narrowing (cible)**: après un bras `null` inconditionnel, le reste du `match` voit le type **non nul**. Conséquences:
  - `Box { value: v }` après `null` est total (les champs liants sont irréfutables): pas de `_` requis.
  - Une liaison `present` après `null` a le type `Box`, pas `Box | null`.
  - Un bras `null` placé après une liaison irréfutable est **inatteignable** (erreur).
- Une garde ne narrowe pas: `null if cond` ne couvre pas `null`.
- **Aujourd'hui**: aucun narrowing. `is_match_exhaustive` (`exhaustive.rs` l. 103) ne regarde pas les bras précédents; `Box { value: v }` sur `Box | null` est réfutable (`pattern_is_irrefutable`, `Struct` exige `!Nullable`), et une liaison garde le type `Box | null` (`declare_pattern_local` avec `scrutinee_ty`). Scratch 05 L329–331 (`null => throw …, component => component` rendant `T`) ne compile donc pas.

## 5. Exhaustivité imbriquée

Cible: algorithme d'**utilité** (style Maranget): un `match` est exhaustif si le vecteur joker n'est pas utile après tous les bras non gardés. Il couvre:

| Type | Constructeurs |
|---|---|
| `bool` | `true`, `false` |
| enum | ses variantes (charge = produit de ses sous-motifs) |
| `T \| null` | `null` + constructeurs de `T` |
| classe / struct | produit des champs **listés** (les autres = joker) |
| entiers, `char` | intervalles (union de plages, `0..=MAX` compte) |
| tuple | produit (**absent de la grammaire**, §8) |

Gardes exclues (inchangé). Message: **témoin** de non-exhaustivité, par exemple « manque `Shape::Rect { w: _, h: _ }` » (aujourd'hui: « match on `T` is not exhaustive » sans témoin, `flow.rs` l. 294–312).

Aujourd'hui: un motif imbriqué n'est jamais exhaustif sans `_` (`pattern-matching.md`, « Nested patterns are refutable »; `pattern_is_irrefutable`).

## 6. Or-motifs

**Règle**: `A | B | C` ne lie rien, ou lie **les mêmes noms, de même type**, dans chaque branche. Chaque alternative écrit dans le même local.

| Cas | Verdict |
|---|---|
| `1 \| 3 \| 5`, `0 \| 7..=9 \| 100` | ✓ |
| `Expr::Variable { at } \| Expr::Unary { at }` (même type `Position`) | ✓ |
| `Shape::Circle(r) \| Shape::Empty` (`r` absent d'une branche) | ✗ |
| `A(x) \| B(y)` (noms différents) | ✗ (sample `or_pattern_two_bindings`, reste ✗) |
| `Some(x) \| None` | ✗ (sample `or_pattern_nested_binding`, reste ✗) |
| `Number(v) \| Text(v)` avec `v: f64` puis `v: string` | ✗ type |
| `1 \| _` | ✓ total |

Aucun sample `compile_fail` ne change de verdict. Un sample `compile_pass` nouveau est à écrire avant d'ouvrir la règle. Le registre (§3.15.5, P2, « allow when all branches bind the same names and types », staged §914) est **ouvert**: ce point n'est donc pas une décision prise, c'est une recommandation. Côté codegen: chaque alternative doit écrire dans le local partagé. La décision reste sema (CONV-001), codegen ne fait que stocker.

## 7. `match` sur bool et formes de bras (décision: `if` reste instruction)

- Forme préférée: `match c { true => A, false => B }`. Ne jamais la « corriger » en `if`/ternaire (mémoire `match-on-bool-preferred`).
- Exhaustivité bool: `true` et `false` non gardés, sans `_`. Un `_` après les deux est **inatteignable** (erreur, `unreachable_match_arm`).
- Une garde ne compte pas: `true if flag` + `false` n'est pas exhaustif.
- Un `match` bool en valeur : tous les bras rendent le même type; un bras divergent (`return`, `throw`, `never`) ne contraint pas.
- `cond ? a : b` (ternaire) reste en sucre pendant la migration (§3.8 remède 2), à retirer à l'édition suivante. Il n'est pas la forme cible.

### Forme des blocs de bras

| Écriture | Valeur du bras | Règle |
|---|---|---|
| `V => expr,` | `expr` | forme valeur |
| `V => { …; expr }` | `expr` (dernière sans `;`) | Q12: oui, comme Rust |
| `V => { …; expr; }` | `void` | un `;` final fait le bras `void` |
| `V => { … return …; }` | divergent | ne contraint pas le type |
| `match` en instruction, bras `{}` | ignorée | pas de contrainte de type |

Un `match` en valeur dont un bras rend `void` et un autre une valeur est une **erreur de type** (aujourd'hui: `match_arm_mismatch`, `mod.rs` l. 122). Ce qui manque à la doc: `pattern-matching.md` dit l'inverse de la ligne 2 du tableau. À corriger dans le même commit que la règle.

## 8. Grammaire cible (EBNF)

```ebnf
match      ::= 'match' expr '{' arm (',' arm)* ','? '}'
arm        ::= pattern ('if' expr)? '=>' (expr | block)
block      ::= '{' stmt* expr? '}'                       (* expr final sans ';' = valeur *)

pattern    ::= base ('|' base)*                          (* or-motif: liaisons partagées, §6 *)
base       ::= '_'
             | 'null' | 'true' | 'false'
             | intLit | charLit | stringLit | '-' intLit
             | bound ('..' | '..=') bound                 (* plage, bornes de même genre *)
             | lowerName                                  (* liaison *)
             | CONST_NAME                                 (* constante, §1 *)
             | variantRef                                 (* forme nue: toute charge *)
             | variantRef '(' pattern (',' pattern)* ')'  (* positionnelle, arité exacte *)
             | variantRef '{' field (',' field)* ','? '}' (* nommée, liste partielle *)
             | typeName '{' field (',' field)* ','? '}'   (* classe / struct *)
             | '(' pattern (',' pattern)+ ')'             (* tuple: cible, à ajouter *)

field      ::= ident (':' pattern)?                      (* raccourci: ident ≡ ident : ident *)
variantRef ::= (typeName '::')? UpperName                (* préfixe = enum du scrutinee *)
bound      ::= intLit | charLit | CONST_NAME | lowerName

lowerName  ::= [a-z_] [A-Za-z0-9_]*   - '_'
CONST_NAME ::= [A-Z] [A-Z0-9_]*                          (* sans minuscule *)
UpperName  ::= [A-Z] [A-Za-z0-9_]* (avec une minuscule)
```

Notes:
- `variantRef` nu n'a pas d'accolades ni de parenthèses: pas de liaison.
- Les sous-motifs dans `(…)` et `{…}` sont des `pattern` complets: c'est PROP-047, dépendance des scratchpads 05/06.
- Le tuple `'(' pattern (',' pattern)+ ')'` n'existe pas dans `crates/0-base/axle_ast/src/pattern.rs` (enum `Pattern`: `Variant`, `Literal`, `Binding`, `Wildcard`, `Or`, `Range`, `Struct`). Les scratchpads 05 et 06 s'en servent six fois (`match (horizontal, dx > 0, dy > 0)`, `match (world.isWall(to), world.occupantAt(to))`).

## 9. Diagnostics (un code par cause, R14)

Aujourd'hui, **E0001** couvre au moins 35 causes dans `flow.rs` et 3 dans `pattern.rs` (dont: non-exhaustif, bras inatteignable, bras doublon, or-motif avec liaison, arité, variante inconnue, `null` sur non nullable, garde non bool, plage mixte). Le catalogue public (`errors.md` L263) ne donne à E0001 que le sens « une classe ne peut pas étendre `Exception` ». Chaque cause ci-dessous reçoit **son** code; les numéros sont à attribuer, aucun n'est choisi ici.

| Cause | Forme | Code actuel | Message cible |
|---|---|---|---|
| Non exhaustif | `match` sans couverture | E0001 `match_not_exhaustive*` | « non exhaustif: manque `Shape::Rect { w: _, h: _ }` » (témoin) |
| Bras inatteignable | après joker ou liaison irréfutable | E0001 `unreachable_match_arm` | « ce bras est couvert par `other` ligne N » |
| Doublon de valeur | même littéral deux fois | E0001 `duplicate_match_arm` | inchangé (sample `match_duplicate_literal_arm`) |
| Arité positionnelle | `Circle(a, b)` | E0001 `variant_pattern_arity` | « Circle a 1 champ; 2 liaisons données » |
| Forme nommée sur positionnelle | `Circle { r }` | (aujourd'hui: parse/type) | « Circle a des champs positionnels: écrire `Circle(r)` » |
| Forme positionnelle sur nommée | `Rect(w, h)` | (aujourd'hui: accepté, positionnel) | « Rect a des champs nommés: écrire `Rect { w, h }` » |
| Champ inconnu / répété | `Rect { depth }` / `Rect { w, w }` | (aujourd'hui: `field_not_found` E0001) | « Rect n'a pas de champ `depth` » |
| Préfixe étranger | `Expr::Lambda` sur `Shape` | silencieux | « `Expr` n'est pas l'enum du scrutinee (`Shape`) » |
| Variante inconnue, nue | `Purple` sur `Color` | silencieux (liaison) | « `Purple` n'est pas une variante de `Color`; une liaison s'écrit `purple` » |
| Constante inconnue, MAJUSCULES | `MISSING` | silencieux (liaison) | « constante `MISSING` non déclarée » |
| Constante capitalisée | `Missing` sur `i32` | silencieux | « `Missing` n'est pas une variante de `i32`; une liaison est minuscule » |
| Liaison = nom de constante | `tab` avec `const tab` | silencieux (liaison, masque) | « `tab` désigne une constante en portée: écrire `TAB` » |
| Constante f64 / objet | `EPS` | silencieux (liaison) | « constante `EPS` de type `f64` non comparable en motif » |
| `null` non nullable | `null` sur `Box` | E0001 `null_pattern_on_non_nullable` | inchangé |
| Or-motif avec liaison | `A(x) \| B(y)` | E0001 `or_pattern_binding` | « liaison `x` absente de `B`; les branches lient les mêmes noms » |
| Or-motif, type divergent | `v: f64` vs `v: string` | (aujourd'hui: n'existe pas) | « `v` est `f64` ici et `string` là » |
| Liaison répétée | `Rect { w, w }` | (aujourd'hui: accepté?) | « `w` lié deux fois dans ce motif » |
| Garde non bool | `x if 1` | E0001 `match_guard_not_bool` | inchangé |
| Plage mixte | `'a'..9` | E0001 `range_pattern_bound_mismatch` | inchangé |
| Littéral flottant | `1.5 =>` | (parse, « Expected pattern ») | inchangé |
| Bras à valeur contre `void` | `=> { …; x; }` | E0001 `match_arm_mismatch` | « le bras rend `void`, les autres `f64` » |
| Cast downcast non prouvé | `m as Flies` sans `is` | E0001 | à séparer: « pas de test `is` qui prouve ce type » |

Règle de rédaction (CLAUDE.md §1, règle 6): « non exhaustif » sans témoin est refusé. Le témoin est le motif manquant écrit dans la syntaxe cible.

## 10. Q10, Q12, Q22 (réponses)

- **Q10** (casse, `null`, variante nue, constante comparée): §1, §2.2, §4. Variante nue = toute charge, sans liaison. Constante = MAJUSCULES, existante, de type comparable. `null` = mot-clé, narrowe les bras suivants.
- **Q12** (bloc de bras, dernière expression sans `;`): **oui**, la valeur. Un `;` final la supprime (`void`). Décision du coordinateur: `if` reste instruction, donc la valeur d'un bloc de bras ne sert qu'au `match`. Contradiction avec `pattern-matching.md` à corriger (§0).
- **Q22** (`is` puis `as`): `is` prouve et narrowe le binding dans la branche (`recipes/oop.md` L570–575 pour la classe). Les samples `is_narrowing_method.axle` (`s.area()`) et `is_narrowing_field.axle` (`b.barks`) lisent **sans** `as`. Pour un trait, `trait_is_narrowing.axle` écrit `(m as Flies).flee()` et aucun sample n'écrit `m.flee()` nu après `is`. Verdict: `m.flee()` **doit** résoudre dans la branche prouvée (même règle que la classe); `as` reste accepté et n'est plus requis. Avant de changer le doc: ajouter un sample `compile_pass/oop/trait_is_narrowing_bare_call.axle` (CONV-034: ne pas réécrire les existants). `as` sans preuve reste **E0001** (`compile_fail/oop/trait_as_without_is.axle`). Le narrowing tombe à la réaffectation et hors de la branche (`oop.md`).

## 11. Décisions du registre qui contraignent

| Décision | Effet ici |
|---|---|
| §3.8 (`if`/ternaire, D11 « Not started », §869 décidé 2026-11-27) | **Écarté par le coordinateur.** Le ternaire reste en sucre à retirer; pas de `if` expression. |
| D8 (`==` strict, `===` retiré, derive) | Non concerné par les motifs. Ce n'est **pas** la décision `if`. |
| §3.15.5 (or-motifs, P2, ouvert, §914) | §6: recommandation, pas décision. |
| PROP-047 (sous-motifs de variante, P1, ouvert) | §2.4, §8: prérequis des scratchpads 05/06. |
| PROP-049 (`?.[ ]`, ouvert) | hors de cet angle; `?.` sur nul dans `ternary?.name ?? "x"` fonctionne déjà. |
| surface-refusals: `T \| null` gardé, pas de `T?` | §4: le narrowing porte sur `T \| null`, pas sur un nouveau suffixe. |
| Mémoire « prefer exhaustive match over else-if » | §5: l'exhaustivité descend; un oubli casse à la compilation. |
| Mémoire « match arrow `=>` only » | Forme des bras inchangée. |

## 12. Incohérences de SYNTHESE.md (trois, plus une)

1. **R10 / D8.** « `if` est une expression (décision D8 du v0.23) »: faux (D8 = `==`); `if` expression = D11, non construite, et refusée par le coordinateur. Retirer la phrase.
2. **Q12 / §5 de SYNTHESE.** Le doc `pattern-matching.md` affirme qu'un bras à bloc ne rend pas de valeur; le registre et le code disent qu'il la rend. Contradiction absente de §5. Corriger le doc.
3. **R9.4 / Q10 (« la casse porte le sens »).** Présenté comme une règle; elle n'existe pas. Le compilateur décide par déclaration, avec liaison silencieuse pour tout nom inconnu. Le changement est une rupture de sens pour `Missing` et `EPS`, pas un ajout.
4. **R9.1 (`Rect(h, w)` « calcule faux »).** Surtout la liaison est positionnelle, donc juste. Le vrai défaut est que la charge nommée n'existe pas dans la grammaire. Reformuler.

Manquants dans SYNTHESE, non listés: les **tuples** en motif (absents de l'AST, six usages dans les scratchpads), **PROP-047** (sous-motifs, P1 ouvert), et **E0001 surchargé** (38 causes au moins, et `errors.md` L263 le définit comme « classe qui étend Exception »).

## 13. Ce qui reste non vérifié

- Compilation: aucun exemple de `snippet.axle` n'a été lancé. Le parseur et la sema ont été lus, pas exécutés.
- `_` dans une liste de liaisons positionnelles: le parseur utilise `expect_identifier`; à vérifier.
- Narrowing sur `T | null` après `null`: déduit du code (`is_match_exhaustive`, `declare_pattern_local`), pas d'un test.
- Le sample `trait_is_narrowing` avec `m.flee()` nu: à écrire.
- Le registre cite §869 (« décidé ») et la ligne « Not started » ensemble: je retiens « non construit ».
