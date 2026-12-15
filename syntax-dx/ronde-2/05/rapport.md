# Rapport — syntaxe de définition d'une fonction (expert 05, round 2)

Dépôt lu : `/home/matteo/RustroverProjects/axle` (lecture seule, aucun `cargo`, aucun `git` d'écriture).
Chemins relatifs ci-dessous : depuis la racine du dépôt, sauf `syntax-dx/scratchpads/…` (relatif au dépôt).
Snippet de syntaxe cible : `/tmp/claude-1000/s/765837966066/scratchpad/round2/05/snippet.axle`.

## 0. Méthode et limites

- Lu en entier : `syntax-dx/SYNTHESE.md` (375 lignes) ; `.claude/audit/decisions/README.md`,
  `2026-11-23-syntax-review-v0.23.md` (1611 lignes, §3.1–3.15, §4, Limits) et `surface-refusals-2026-11.md`.
- Lu par sections : `docs/public/language/tour.md` (paramètres 1200–1310, arguments nommés 1310–1347,
  lambdas 1349–1382, exceptions 1384–1430, concurrence 1617–1660, FFI 1741–1766, annotations 1768–1798) ;
  `docs/public/language/generics-and-traits.md` (bornes 205, `when` 485, `trait Iterator<T>` 612) ;
  `docs/internal/language/declarations.md` (ordre 5–45, fonctions 281–296, arguments 297–345).
- `docs/internal/frontend/` : README et `parse-errors.md` lus par grep (aucune page dédiée au parseur de
  fonctions). Le comportement réel a donc été lu dans le code : `crates/1-frontend/axle_parser/src/declarations/mod.rs`,
  `declarations/functions.rs`, `declarations/structs/mod.rs`, `declarations/structs/class.rs`,
  `expressions/lambda.rs`, `types/paren.rs`, `statements/foreign.rs`, `messages.rs`.
- Samples : 13 de `tests/samples/compile_pass/functions/` (fn_value_named, lambda_block_body,
  lambda_discard_params, named_arguments, pub_function, closure_capture_shared, closure_capture_escaping_heap,
  void_self_call_with_own_param, cold_annotation, noalias_attr, inline_annotation, fn_value_field_callback) plus
  `compile_pass/ffi/thin_fn_at_every_boundary.axle` et `compile_fail/functions/closure_capture_self.axle`.
- Scratchpads : les 9 `.axle` et le projet `08_outil_cli_projet/` (multi-fichiers, lu par grep des déclarations
  `fn`, non relu en entier). Les 9 `.axle` ont été lus par liste exhaustive des lignes de déclaration de fonction.
- Non vérifié : `crates/1-frontend/axle_fmt` (aucune occurrence de modificateur trouvée par grep : je ne sais pas
  ce que `axle fmt` réécrit aujourd'hui) ; le contrôle d'une implémentation de trait sur `mut`/`own` (code non lu) ;
  la compilation du snippet (il est volontairement hors compilateur).

## 1. Ce que le compilateur accepte aujourd'hui (ground truth, par le parseur)

| Pièce | Forme acceptée | Source |
|---|---|---|
| Annotations | lues avant la visibilité, au niveau fichier et au niveau membre | `declarations/mod.rs:66`, `structs/class.rs:73,136` |
| Visibilité | `pub`, `pub(file)`, `pub(crate)`, `pub(derived)`, ou absente | `declarations/mod.rs:264-279` |
| `static` | membre de classe seulement, lu après la visibilité | `structs/mod.rs:118` |
| `async` | lu après visibilité (fichier) et après `static` (membre) | `declarations/mod.rs:99`, `structs/mod.rs:139` |
| `extern "ABI"` | avant `fn` ; marqueur consommé par le parseur de fonction | `declarations/mod.rs:120-128`, `functions.rs:153` |
| `fn` | mot-clé ; nom ensuite ; `Trait::nom` seulement dans un corps de type (refusé au niveau module) | `functions.rs:154-206` |
| Génériques | `<…>` juste après le nom, avant `(` | `functions.rs:156` |
| Paramètres | `[@noalias] [mut\|own] nom : type` ; receveur `[mut\|own] self` en première position seulement | `functions.rs:208-262`, `:303-305` |
| `copy` | **pas un préfixe de paramètre** : geste d'appel (`keep(copy a)`) | `functions.rs:303-305`, tour.md:940-941 |
| Retour | `: type` optionnel ; absent = `void` | `functions.rs:166-171` |
| `! E` | après le retour, avant le corps ; utilisable sans `: T` | `functions.rs:73` (`build_function_decl`) |
| `where` | **refusé** : « 'where' clauses are not yet supported (phase 05) » | `messages.rs:129-131`, `functions.rs` (`check_where`) |
| `-> T`, `T { }` sans `:` | refusés avec un message dédié | `statements/foreign.rs:156-165` |
| Corps | `{ }` ; `;` pour trait, import, bloc `extern` ; **pas de corps `=> e`** pour une fonction | `=>` n'existe qu'en lambda, type et bras de `match` |
| Type de fonction | `(A, B) => R`, `() => R`, `extern "C" (A) => R` | `types/paren.rs:44`, `thin_fn_at_every_boundary.axle:29` |
| Lambda | `(x : T) => e`, `(x) => e`, `x => e` (un seul identifiant, sans parenthèses), corps `{ … return v; }` | `expressions/lambda.rs:54-70`, `lambda_block_body.axle:13-18` |
| Captures | **implicites** ; aucune liste `[own x]` dans le parseur | tour.md:1362-1381 ; `grep capture expressions/` vide |
| `never` | **pas un mot-clé ni un type** ; le mot n'apparaît que dans `@inline(never)` | `0-base/axle_hir/src/program/model/functions/annotation_value.rs:58-63` |
| `unsafe` | **pas un modificateur de fonction** ; seulement le bloc `unsafe { }` | `declarations/mod.rs:246` (liste de débuts d'instruction), `statements/mod.rs:64` |
| `parks` | **absent** du parseur et de `docs/public/` | grep vide |
| Valeur par défaut de paramètre | refusée (`p2 : T2 = v` s'arrête au `=`) | declarations.md:289 |

## 2. Ordre canonique unique (ce que `axle fmt` devrait imposer)

Une seule liste, de gauche à droite. `static` n'existe que dans un corps de classe. Les deux ordres que le
parseur lit déjà (fichier : visibilité, async, extern, fn ; membre : visibilité, static, async, fn/extern) sont
des sous-suites de celle-ci : la liste ne fait que les réunir.

```
1  @annotations            une par ligne, avant la visibilité (tour 1786-1795, cold_annotation.axle:14-32)
2  visibilité              pub | pub(file) | pub(crate) | pub(derived) | (absente = privé)
3  static                  membre de classe uniquement
4  async
5  extern "ABI"            avant fn ; "C" dans tous les exemples
6  fn
7  nom                     Trait::nom seulement dans un corps de type
8  <génériques>            collés au nom : <T : A + B>
9  (paramètres)            receveur en première position
10 : retour                absent = void ; le type de fonction a sa propre syntaxe (A) => R
11 ! E1, E2                ensemble d'erreurs
12 <suspension>            PLACE RÉSERVÉE, aucun mot retenu (voir §4)
13 corps                   { … }  ou  ;  (trait, import, bloc extern)
```

Dans un paramètre : `@noalias` puis `mut` ou `own`, puis `nom : type`. Un `_` ne lie aucun nom et peut se répéter.
Au site d'appel : `f(mut x)`, `f(own x)`, `f(libellé: valeur)` ; `copy` s'écrit aussi au site d'appel (`keep(copy a)`).

Vérifications contre le code : `declarations/mod.rs:98-128` (visibilité, async, extern, fn) ;
`structs/mod.rs:118-139` (visibilité, static, async) ; `functions.rs:153-171` (extern, fn, génériques, `(`, `:`).
Le point 12 n'est dans aucun parseur : c'est la place que le round laisse ouverte.

## 3. Grammaire informelle (EBNF)

```
declaration_fonction ::= annotation* visibilite? ('static')? ('async')? extern_abi? 'fn' nom generiques?
                         '(' parametres? ')' retour? clause_erreur? suspension? (bloc | ';')
    -- 'static' seulement dans un corps de classe ; sans bloc : trait, import, bloc extern "C" from { }

annotation        ::= '@' nom ( '(' arg_annotation (',' arg_annotation)* ')' )?
arg_annotation    ::= mot | nom ( '=' | ':' ) valeur      -- '=' et ':' coexistent (voir §5, S8)
visibilite        ::= 'pub' ( '(' ('file' | 'crate' | 'derived') ')' )?
extern_abi        ::= 'extern' STRING
nom               ::= identifiant | identifiant '::' identifiant   -- la 2e forme dans un corps de type seulement
generiques        ::= '<' generique (',' generique)* '>'
generique         ::= identifiant (':' type ('+' type)*)?           -- bornes sur le nom, pas de where

parametres        ::= parametre (',' parametre)*
parametre         ::= annotation_noalias? prefixe? ( identifiant | '_' ) ':' type
                    | prefixe? 'self'                               -- premier paramètre seulement, sans type
prefixe           ::= 'mut' | 'own'                                 -- 'copy' n'est pas un préfixe

retour            ::= ':' type                                       -- absent = void
clause_erreur     ::= '!' identifiant (',' identifiant)*
suspension        ::= <vide>                                         -- réservé, voir §4
bloc              ::= '{' instruction* '}'

type_fonction     ::= ('extern' STRING)? '(' (type (',' type)*)? ')' '=>' type
lambda            ::= identifiant '=>' expr
                    | '(' parametre_lambda (',' parametre_lambda)* ')' '=>' ( expr | bloc )
parametre_lambda  ::= ( identifiant | '_' ) (':' type)?           -- type pris du contexte sinon (E0730)
bloc_extern       ::= 'extern' STRING 'from' STRING '{' (signature_import ';')* '}'
                       -- signature_import = fn sans 'extern' devant chaque item
```

## 4. Réponses aux questions précises

**Où va l'effet `! E`.** Après le retour (`: T ! E`), et sans retour si la fonction ne rend rien
(`fn f(x : i32) ! NegativeInput { … }`, `functions.rs:73`). Avant le corps ou le `;`. Un type de fonction ne porte
pas de `!` (le parseur de types n'en lit pas), donc `: (i32) => i32 ! E` lit `! E` comme la clause de `f` : c'est
une règle à écrire, pas une ambiguïté technique (cas limite L1).

**Où va `parks` / la suspension.** SYNTHESE R6 et Q4 le placent dans `! E, parks`. Ce mot **n'existe pas** dans le
parseur ni dans `docs/public/`. Le mécanisme construit est un annotation sur les natifs, `@wait(parks)`
(`docs/internal/concurrency/README.md:253`, `docs/internal/errors/codes/concurrency.md:218-220`), et E0767 est
déduit du corps des fonctions `async` (`docs/internal/errors/catalogue.md:180`). Le snippet met donc une place vide
`<suspension>` entre `! E` et le corps, sans mot. Je n'ai rien écrit à cet endroit.

**Où va `where`.** Nulle part : le parseur le refuse (`messages.rs:129-131`). Les bornes se mettent sur le nom,
`fn f<T : Float>(…)` (`09_bibliotheque_numerique.axle:162`, `generics-and-traits.md:205`). La clause conditionnelle
d'une méthode s'écrit `when T : Bound { … }` dans un corps de classe (`generics-and-traits.md:485`).
Aucun scratchpad n'utilise `where`.

**Que fait `fn() : never ! E`.** Aujourd'hui, `: never` est lu comme un nom de type qui n'existe pas : `never` n'est
pas un mot-clé du parseur. Le fichier 06 le déclare comme fonctionnalité (`06_interpreteur_expressions.axle:3`) et
l'écrit à `:537`, 07 à `:1271`. La forme syntaxique `: T ! E` ne change pas avec `never` ; c'est la sémantique qui
manque : le corps d'une fonction `: never` ne doit pas terminer, et aucune règle ni code d'erreur ne l'écrit. Si
`never` est retenu, il faut un type du langage, une vérification « le corps ne revient pas » et un code E. SYNTHESE
Q14 dit « permise » sans règle.

**Un trait peut-il relâcher `mut` (Q16).** Le principe tient, mais il n'est écrit nulle part et n'a aucun sample.
Le droit (`mut`, `own`) vient de l'appelant, et la vérification au site d'appel se fait sur le paramètre
**déclaré** (tour.md:1248-1252, E0795/E0798 ; tour.md:1289-1290 : un appel par valeur de fonction n'est pas vérifié).
Une implémentation qui **retire** `mut` prend moins de droits que l'appelant n'en accorde : sûr. Une implémentation
qui **ajoute** `mut` écrit dans une valeur que l'appelant n'a prêtée qu'en lecture : non sûr. Donc Q16 va dans le bon
sens. Le contrôle réel dans sema n'a pas été lu. Les scratchpads 05:628/636 écrivent `mut` des deux côtés.

**Un paramètre primaire de constructeur est-il une fonction (Q9).** Non. C'est une **liste de paramètres**, lue par la
même grammaire que `parse_parameter_list`, sans nom de fonction, sans retour, sans `static` ni `async`. Le
constructeur à corps reste un membre à part (`constructor(…) { }`, `structs/class.rs`). Mais la liste primaire
introduit un second sens de `pub` : dans une liste de paramètres, `pub` ferait un **champ**. Aujourd'hui `pub` est
refusé dans une liste de paramètres (`functions.rs:303-305` n'accepte que `mut` et `own`). Q9 le dit lui-même ; il
faut le compter comme une nouvelle règle, pas comme une extension. Le primaire n'est pas construit (décisions
v0.23, §3.13 : « class Point(pub x : i32) is not parsed », §907).

**Autres pièces.** Pas de valeur par défaut (declarations.md:289). Pas de corps `=> e` pour une fonction. `self`
reste écrit (refus du registre). Pas de `borrow`, pas de `&T` (`surface-refusals-2026-11.md`).

## 5. Incohérences entre scratchpads (cités fichier:ligne, relatifs à `syntax-dx/scratchpads/`)

Les 5 plus graves sont marquées G. M = à trancher pour le fmt ou la doc. F = bruit.

| # | Gravité | Sujet | Ce qui est écrit | Ce qui est vrai (ground truth) |
|---|---|---|---|---|
| S1 | G | **Type de fonction** | `fn(f64) : bool` : `03_ingestion_capteurs.axle:418` (`fn alarmFilter(threshold : f64) : fn(f64) : bool {`, deux `:` dans un même retour) ; `06_…:792` (`fn(ArrayList<Value>) : Value \| null`), `:823` (`fn(f64) : f64`), `:834` (`fn(f64, f64) : f64`) | `(A) => R` : `docs/public/language/tour.md:1368`, `tests/samples/compile_pass/functions/fn_value_named.axle:9`, `closure_capture_escaping_heap.axle:6`. Le parseur n'a pas de `fn(` de type (`types/paren.rs:44`). |
| S2 | G | **`parks` dans la clause `!`** | Présent dans 02 (10 lignes, ex. `:336`), 03 (8, ex. `:99`), 04 (8, ex. `:208`), 07 (32, ex. `:476`), 10 (7, ex. `:754`). Absent de 01, 05, 06, 09, 08 (grep). | Mot inconnu du parseur. Contradit Q4 dans les fichiers mêmes : `main` le déclare (`02:461`, `03:533`, `04:541`) alors que Q4 dit « main hérite » ; `async fn` le déclare (`07:476`, `07:529`, `07:553`) alors que Q4 dit qu'une `async fn` ne parque pas ; et `07:631` (`async … ! HttpFailure, parks {`) côtoie `07:647` (même signature, sans `parks`). |
| S3 | G | **`unsafe fn` et `unsafe extern "C" fn`** | `04_mixage_audio_simd.axle:153` (`unsafe fn decodeSamplesUnchecked`), `:496`, `:505` (`unsafe extern "C" fn`), `09_bibliotheque_numerique.axle:162` (`unsafe fn dotSlices<T : Float>`) | Non construit : `unsafe` n'est pas un modificateur (`declarations/mod.rs:246`). Le seul usage est le bloc `unsafe { }` (tour.md:1751). Le 04 l'annonce pourtant dans son en-tête (ligne 2). |
| S4 | G | **Ordre et présence de `pub` / `static`** | `static fn` nu : `09_bibliotheque_numerique.axle:690` (`static fn withBiasColumn`) et `:701`, dans le même fichier que `pub static fn create` (`:200`) et `pub static fn identity` (`:210`) ; `pub(crate) static fn parse` (`07_…:774`) ; `pub(crate) static async fn open` (`07_…:529`) ; `08_outil_cli_projet/src/commands/invocation.axle:20` | Le parseur accepte les deux (`static` seul et `pub static`). Le fichier 09 mélange deux graphies dans un même module. Les docs aussi : `docs/public/errors/errors.md:34,303` (`static fn boiling()`) contre `errors.md:314` (`pub static fn`). |
| S5 | G | **Import externe** | `extern "C" from "axle_weights" { fn fetchWeightsBlob(url : string) : string ! IoError, parks; }` (`02_…:330-331`) ; `extern "C" fn descriptorWrite(…) : i64;` (`04_…:112`) ; `extern "C" fn libmSquareRoot(…)` (`04_…:115`) ; export avec corps `extern "C" fn axle_mixer_version() : u32 {` (`04_…:509`) | Trois graphies d'un import. Le bloc `extern "C" from "…" { }` est documenté (`docs/public/interop/ffi.md:20`), la forme par item aussi (tour.md:1748). La direction import/export se lit au `;` ou au `{`, comme le dit tour.md:1764. |
| S6 | M | **`: never`** | `06_…:537` (`fn fail(self, detail : string) : never ! SyntaxError {`), `07_…:1271` (`fn die(…) : never {`) | `never` n'est ni un mot-clé ni un type du parseur (cf. §1). |
| S7 | M | **Annotation `=` ou `:`** | `04_…:111` `@link(symbol: "write")`, `:114` `@link(symbol: "sqrtf")` | `tour.md:1747` `@link(symbol = "write")`, 38 occurrences `symbol =` dans `docs/` et `tests/`. `@vectorize(width: 4)` (`tour.md:1789`) utilise `:`. |
| S8 | M | **Niveaux d'annotation** | `@inline(must)` (9 fois, ex. `03_…:335`), `@inline(hint)` (`01_…:241`, `03_…:163`), `@vectorize(must)` / `@vectorize(may)` (`02_…:170,182`, `04_…:257`) | Construit : `@inline(always \| never)` (`declarations.md:293`, `tests/samples/compile_pass/functions/inline_annotation.axle:5,13`), `@vectorize(width: N)` et `@vectorize(disable)` (`tour.md:1789,1792`). |
| S9 | M | **Retour à libellés** | `: (intercept : f64, slope : f64)` (`09_…:662`) | `: (w: i32, h: i32)` sans espace avant `:` (`tour.md:848`). Même construction, deux espacements. Le fmt doit trancher. |
| S10 | F | **Bloc de lambda** | (rien dans les scratchpads ; contraste avec SYNTHESE Q12) | Le sample écrit `return v;` dans le corps de lambda (`lambda_block_body.axle:13-18`). Une valeur sans `return` n'existe que pour un bras de `match`. Deux règles, à écrire. |
| S11 | F | **Signatures longues** | `08_…/src/commands/done.axle:47` (`pub fn run(self, call : Invocation, session : Session) : void ! UsageError, StoreFailure, TaskNotFound, AlreadyDone {`, 121 colonnes) ; `10_…:566` (`fn drainJournal(` écrit sur plusieurs lignes) | Deux styles, aucune règle de césure lue dans les docs. |

**Faux positifs écartés.** `06_…:1072-1074` (`square = fn(x) => x * x;`) et `:1141-1155` sont **dans une chaîne `"""`**, source
d'un langage interprété : ce n'est pas une incohérence d'Axle. Les `fn(a, b) => a + b` de la ligne 1141 aussi (chaînes
de test). Les trois `(mut self)` de 05 et 08 sont cohérents entre trait et implémentation (`05_…:628/636`,
`08_…/commands/session.axle:19/23`).

## 6. Incohérences entre SYNTHESE.md et le code, les samples ou les docs

| # | Gravité | Où dans SYNTHESE | Problème | Preuve |
|---|---|---|---|---|
| Y1 | G | §2 R10 (« Type de fonction : `fn(A) : R` »), Q15 (`fn(A) : R` ne porte pas `! E`) | La forme construite est `(A) => R` ; SYNTHESE la change sans le dire. Elle retire aussi `=>` des types, ce qui n'est pas un « confirmé ». | `tour.md:1368`, `fn_value_named.axle:9`, `closure_capture_escaping_heap.axle:6`, `thin_fn_at_every_boundary.axle:29`, `types/paren.rs:44`. La fiche 06 de SYNTHESE écrit `fn(A) : R` en tête (`06_…:3`) et l'utilise. |
| Y2 | G | §2 R6 (« `parks` dans la clause d'effets ») et Q4 (« `async fn` ne parque pas ; `main` hérite ») | R6 remplace le mécanisme construit (`@wait(parks)` sur les natifs, E0767 déduit) par un mot de clause. Q4 est contredit par le scratchpad 07 que SYNTHESE présente comme cible (`07_…:476,529,553`). R6 dit « déclaré aux frontières (`pub`, `extern`, trait) » : E0767 exempte la cible d'un `spawn` et l'appelant d'une `async fn` (`catalogue.md:180`), règle absente de R6. | `docs/internal/concurrency/README.md:253`, `docs/internal/errors/codes/concurrency.md:218-220`, `docs/internal/errors/catalogue.md:180`. |
| Y3 | G | §2 R6 : le type `never` « remplace la liste de noms codée en dur (`exit`, `panic`, `throw`) » | `panic` n'existe pas : « There is no `panic` keyword » (`tour.md:1428`). `throw` est une instruction, pas une fonction. `never` n'est pas un type du parseur. `exit` non vérifié. | `tour.md:1426-1428`, grep parseur. |
| Y4 | M | §2 R3 : « plus de `=` dans une annotation », `@link(symbol: "sqrt")` ; `@inline(must)`, `@vectorize(must \| may \| off)` | L'existant est `@link(symbol = "write")` (38 occurrences dans docs/ et tests/), `@inline(always \| never)`, `@vectorize(width: 4)` et `@vectorize(disable)`. La migration touche donc les docs et samples existants, non chiffrée. | `tour.md:1747,1789,1792`, `declarations.md:293`. |
| Y5 | M | §2 R6 et Q14 : « `fn() : never ! E` permise » | `never` n'existe pas comme type ; la règle n'est pas écrite (voir §4). | §1 et §4. |

Non relevé ici : le tableau §5 de SYNTHESE (`tetris.axle`, `csv.axle`) et les noms de stdlib, hors périmètre.

## 7. Cas limites de la syntaxe de signature

- **L1 — portée du `!` sur un type de fonction.** `fn f() : (i32) => i32 ! E { … }` : le `! E` est le sien (le type ne porte
  pas de `!`, Q15). Le lecteur peut hésiter ; la règle doit être écrite dans la doc et le fmt doit le garder lisible.
- **L2 — `: T` absent avec `!`.** `fn f(x : i32) ! E { … }` est accepté (`functions.rs:166-171`). Un retour oublié `fn f() i32 {`
  est refusé avec un message dédié (`statements/foreign.rs:156-165`). `-> T` est refusé (`ERR_RETURN_TYPE_ARROW`).
- **L3 — lambda à paramètre unique.** `x => e` sans parenthèses n'accepte qu'un identifiant et prend son type du contexte ;
  sans contexte, E0730 (tour.md:1302-1307). `_` dans une lambda exige son type : `(_ : i32) => 1` (tour.md:1302-1303).
- **L4 — lambda `async`.** `async (p) => e` est une erreur de syntaxe (tour.md:1382) ; `async { }` existe comme bloc.
- **L5 — captures.** Implicites, par valeur, restreintes : scalaire ou `Shared<T>` (tour.md:1362-1365). Refus : E0731
  (objet), E0733 (écriture), E0734 (spawn / traversée d'await), E0700 (`self` : `closure_capture_self.axle:6`). Pas de
  liste `[own x]` dans le parseur : la proposition de SYNTHESE n'est pas construite.
- **L6 — fonction en valeur et `mut` de struct.** Une fonction qui prend un `mut` struct ne peut pas être une valeur
  (E0792, E0793 ; tour.md:976-977 ; décisions v0.23 §3.15.12). Un type de fonction n'a pas de préfixe : `(Point) => i32`
  ne peut donc pas écrire `mut` ni `own`. Le snippet n'en fait pas usage.
- **L7 — `mut` sur un scalaire.** Refusé (E0797, tour.md:1234-1236). Une signature `mut n : i32` est une erreur.
- **L8 — `own` au site d'appel.** Obligatoire quand le paramètre est `own` (E0798), interdit sinon (E0795) ; `copy` n'en
  est pas un (tour.md:1248-1252).
- **L9 — signature multi-ligne.** Le parseur accepte les sauts de ligne dans une liste ; aucune règle de césure lue. Les
  scratchpads ont deux styles (S11).
- **L10 — `static` et receveur.** Un membre `static` n'a pas de receveur (tour.md:1200-1201, declarations.md:50).
  `static fn f(self)` est une faute de sens, non vérifiée par le parseur.
- **L11 — nom qualifié `Trait::m`.** Admis dans un corps de type (`impl`, `Shape::v(self)`, `generics-and-traits.md:458`),
  refusé au niveau module (`ERR_QUALIFIED_FREE_FN`).
- **L12 — valeurs par défaut.** Refusées : `p : T = v` s'arrête au `=` (declarations.md:289). Pas d'argument optionnel.
- **L13 — arguments nommés.** Vérifiés, jamais réordonnés : `checker(cells: 1, size: 2)` est E0745 (tour.md:1344-1346).
- **L14 — `async fn` et son retour.** `async fn f() : i32` rend un `Future<i32>` : la signature écrit `T`, la valeur est un
  handle (tour.md:1652, SYNTHESE §1 point 7). Une forme `: Future<T>` n'est pas écrite nulle part.
- **L15 — annotation de paramètre.** `@noalias` précède le préfixe : `@noalias own x : T` (`functions.rs:241-245`). Un
  `@noalias` sur un scalaire n'est pas vérifié.

## 8. Recommandations de décision (sans trancher à la place de l'utilisateur)

1. Retenir `(A) => R` pour les types de fonction (construit), et retirer `fn(A) : R` de SYNTHESE R10 et Q15.
2. Garder la place `<suspension>` vide jusqu'à la décision sur `parks` ; si elle est retenue, la choisir entre annotation
   (`@wait(parks)` déjà construit) et mot de clause. Les deux ne peuvent pas coexister sans règle.
3. Trancher `static` nu contre `pub static` (fmt : ajouter `pub` ? ou interdire le nu ?), et `unsafe fn` (cible) contre
   `unsafe { }` (construit).
4. Trancher l'import externe : garder le bloc `extern "C" from { }` et interdire `extern "C" fn …;` nu hors bloc, ou l'inverse.
5. Décider `never` comme type du langage, avec la règle « le corps ne revient pas » et un code E, avant d'écrire
   `: never ! E` nulle part.
6. Écrire la règle de césure des signatures pour le fmt (L9).
7. Pour le primaire (Q9) : décider que `pub` dans une liste de paramètres devient un champ, ou le refuser.

## 9. Syntaxe cible (résumé des formes du snippet)

Le fichier `snippet.axle` contient une fonction par forme : libre, `pub`, `!` seul, paramètres `mut`/`own`/`_`/`@noalias`,
`Shared<T>`, trait et `impl Trait for Type`, classe avec receveurs `self`/`mut self`/`own self`, `pub static fn`,
`static fn`, génériques `<T : Float>`, types de fonction en paramètre et en retour, `extern "C"` import et export, bloc
`extern "C" from`, `unsafe { }`, `async fn` (retour `: T`, sans `parks`), annotations `@inline(always)` et `@heat(cold)`,
lambdas (trois formes), arguments nommés, et les formes **proposées** commentées (`unsafe fn`, `: never`, primaire de
classe). Il ne compile pas et n'a pas été lancé.
