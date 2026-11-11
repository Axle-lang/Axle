# Revue de langage RFC-AXLE-2026-11 — constats vérifiés et soucis relevés au traitement

Instantané du 9 novembre 2026, branche `languageReviewFixes`. Il consigne ce que la
vérification du rapport a établi contre le code, ce que les trois correctifs ont laissé
ouvert et les soucis rencontrés en route. Un constat encore ouvert appartient au ledger
(`.claude/roadmap/`) : les entrées déjà existantes sont citées, les autres sont à y
inscrire avec leur repro (section 6).

Méthode : chaque affirmation a été rejouée sur un compilateur construit à l'instant
(`axle run` / `axle check`), jamais déduite de la doc. Une ligne « non vérifié » le dit.

## 1. Sort des constats du rapport

| Constat | Verdict contre le code | Suite |
|---|---|---|
| I-03 division flottante par zéro | confirmé (abort runtime, rc=1) | **corrigé** : IEEE-754, commit `feat(arith)` |
| I-09 `const PAGE : i32 = 2 * 8;` refusé (E0720) | confirmé | **corrigé** : constantes calculées, commit `feat(globals)` |
| I-19 `panicMsg` ne termine pas le flux | confirmé (`x.value` refusé après `panicMsg`) | **corrigé** : commit `feat(flow)` |
| I-21 sens de `mut p` sur un struct | périmé : 0.20.0 écrit chez l'appelant (rc=2) | clos avant le traitement |
| I-02 `==` élargit ses opérandes | confirmé (`i64 == i32` vaut `true`, `u32 == i32` refusé) | **voulu** : élargir sans cast, comme Java |
| I-24 `std::math` | confirmé | **voulu** : `std::math` est la forme canonique |
| I-07 `throw new E()` refusé | confirmé | **voulu** : exception et classe sont dissociées (`surface-refusals-2026-11.md`) |
| I-08 visibilité par défaut d'un struct | confirmé | **voulu** : membres de struct ouverts au fichier (`d151510cb`) |
| I-05 `self` explicite | — | tranché (`.claude/audit/decisions/`) |
| I-20 `malloc`, I-22 `new shared` | — | livrés avant la revue (`new T[n]`, `share` / `unshare`) |
| I-14 enum récursif et payloads struct, tuple, tableau fixe | confirmé (E0001) | **ouvert**, §78 (section 3) |
| I-01 `==` à cinq sens | confirmé (struct : E0761) | **suspendu** (section 4) |
| I-04, I-06, I-10 à I-13, I-15 à I-18, I-23, I-25, I-26 | tous reproduits | écartés par consigne (cosmétique ou confort), restent au ledger |

## 2. Ce que les trois correctifs laissent ouvert

- **Flux « ne revient pas » (I-19).** Une fonction utilisateur qui enveloppe `panicMsg`
  (`fn die(m) { panicMsg(m); }`) n'est pas reconnue : son corps est inconnu quand ses
  appelants sont abaissés. Il faudrait une marque explicite (annotation ou type
  de retour). Non fait : l'auteur a limité le chantier aux symboles du runtime.
- **Identité de l'appelé.** Seul un symbole du catalogue `NEVER_RETURNS` compte ; un
  `fn exit` utilisateur est refusé (E0003, nom de prélude réservé).
- **Constantes (I-09).** `HirGlobal` ne porte pas de mutabilité : un global mutable
  importé d'une dépendance n'est pas refusé comme constante (les globaux mutables du
  même fichier le sont). Le prérequis « lire la valeur d'un `pub const` d'une dépendance
  à la passe 1 » est tenu par construction (une seule table de programme) mais n'a pas de
  sample multi-crate.
- **Division IEEE (I-03).** Sous `@float(fast)`, une division qui produit ±Inf ou NaN est
  indéfinie (`nnan` / `ninf`) : écrit dans les pages, pas gardé par un test.
- **Garde partagée.** `y /= 0` sur un entier compilait puis piégeait à l'exécution :
  corrigé dans le même commit que I-03 (un seul prédicat `reject_zero_divisor`).

## 3. I-14 — enum récursif : deux problèmes distincts

1. **Récursion directe** : `enum Expr { Num(f64), Add(Expr, Expr) }` est E0001, car l'enum
   est une union en ligne dimensionnée à sa plus grande variante. Le contournement existe
   et a été vérifié : `Add(Shared<Expr>, Shared<Expr>)` compile et s'exécute.
2. **Struct, tuple, `T[N]`, vecteur refusés en payload** (E0001) : ce n'est pas la taille
   mais le nettoyage à la sortie de portée (`DropEnumPayload`, indexé par le tag), qui
   ne sait libérer que scalaire, `string`, objet, `Shared` / `Weak` et `T[]`.

Aucun des deux n'est traité. Les trois voies du §78 (indirection automatique, diagnostic
dédié nommant `Shared<Inner>`, union récursive bornée) touchent la promesse « union en
ligne, jamais de tas » et attendent un choix d'architecture.

## 4. Égalité (I-01) : redéfinition proposée, suspendue

Proposition : `==` compare l'identité, `===` compare le contenu (une classe par `equals()`),
`!==` ajouté, `s == "lit"` refusé (E0794). Elle était liée au plan « struct par référence »,
abandonné : elle n'a **pas** été reconfirmée seule. Constats utiles à la reprise :

- `===` se lowere aujourd'hui vers le même `CmpOp::Eq` que `==` (`hir_builder/expr/binary/cmp.rs`) ;
  le contenu d'une chaîne est choisi en codegen d'après le type, pas d'après un fait stampé.
- `hashmap.axle` et `hashset.axle` comparent leurs clés avec `==` (6 et 3 sites) : ils
  dépendent du sens de `==` sur les chaînes.
- Environ 46 samples comparent une chaîne littérale avec `==` / `!=` (91 occurrences).
- Une comparaison de chaînes non littérale écrite `==` changerait de sens **en silence**.

## 5. Modèle des struct et des tableaux : incohérences relevées

Faits vérifiés (rc entre parenthèses) :

| Test | Résultat |
|---|---|
| `let mut b = a; b.x = 99; return a.x;` sur un struct | copie (rc=1) |
| même chose sur un `i32[]` | alias, même buffer (rc=9) |
| même chose sur un `i32[4]` | copie (rc=1) |
| `h.n = a;` puis `a.x`, champ `Node \| null` | `a` reste lisible (rc=7) |
| `h.n = a;` puis `a.x`, champ `Node` | **E0501** |
| `xs.add(a);` puis `a.x` (`ArrayList<Node>`) | **E0501** |
| `let s : Shared<Point> = share a;` (struct) | **E0789** |
| `let s : Shared<Node> = share a;` (classe) | compile, lecture par référence |

Soucis :

- **`T[]` référence, `T[N]` copie** : le comportement dépend de l'orthographe. Un gros `T[N]`
  copié à l'affectation pèse sur la pile ; seule l'affectation et le store de champ copient
  (un `T[N]` passé en paramètre l'est par pointeur). Un surplus de mémoire n'est **pas**
  démontré comme venant de là : non mesuré.
- **Un store de classe ne déplace pas partout** : dans un champ nullable il laisse `a`
  lisible, dans un champ non nul ou une collection il le déplace (E0501). Incohérence.
- **Message E0501 trompeur** : « consumed by an `own` argument » alors qu'il n'y a aucun
  argument `own` (c'est un store).
- **Un struct n'a pas un seul contrat de copie** (§507) : copie pour des scalaires, partage de
  buffer pour un `T[]`, co-possession pour une `string`. Non vérifié : qu'un buffer partagé
  entre deux copies ne mène pas à une double libération.
- **`Shared<Struct>` est refusé (E0789)**, alors que `share a` est annoncé comme la porte
  prévue pour partager un struct (§515). L'implémentation décrite (bloc partagé avec
  refcount, écriture à travers le handle) n'existe pas. Contournement : une `class`.
- **Un paramètre ordinaire de struct est passé par valeur** (agrégat), faute d'un
  passage par adresse inféré pour un paramètre lu mais jamais écrit ni stocké. Pour un
  gros struct, les seules issues écrites aujourd'hui sont `mut` (qui autorise l'écriture) ou
  une `class`.
- **Pas de référence non possédante** (`&T`, `ref T` refusés, voir `surface-refusals-2026-11.md`) :
  une référence stockée, renvoyée ou capturée redonnerait un pointeur dangling sans durée de
  vie. Une référence de seconde classe (paramètres et locaux seulement) serait sûre ; non
  construite, non décidée.
- **Apprentissage** : un nouveau venu rencontre « les objets sont des références, les
  enregistrements sont des valeurs » comme en C#, Swift ou Go. La copie d'un struct qui contient
  un tableau ou une chaîne est le point où la règle cesse d'être lisible.

Décision du 9 novembre 2026 : **un `struct` reste une valeur copiée à l'affectation, une `class`
une référence.** Le plan « struct par référence » a été spécifié puis abandonné avant tout code.
Une règle qui interdirait la copie d'un struct possédant une ressource a été écartée parce
qu'elle interdit : la piste retenue est une règle de copie uniforme (champs en ligne copiés,
handles partagés), à tester contre la double libération.

## 6. Dette de vérification et d'outillage

- `AXLE_SAMPLE_FILTER=globals cargo test -p axle_cli --test integration` n'a rien filtré
  (544 tests joués) : le garde de non-vacuité décrit en mémoire ne s'est pas manifesté.
- Six samples `control_flow/` n'ont pas d'en-tête `EXPECTED_EXIT` (`defer_println`,
  `defer_with_throw`, `synchronized_body`, `synchronized_early_return`, `try_catch_basic`,
  `try_catch_polymorphic_runtime`) : leur code de sortie n'est pas tenu.
- `cargo check --workspace --all-targets` émet 44 avertissements (dont 6 `unused`), identiques
  sur les quatre commits de code : non examinés ligne à ligne.
- `axle_fmt::bin_sym` est une seconde table des symboles d'opérateurs, doublon de
  `BinaryOp::symbol`.
- Des agents d'implémentation ont rapporté des modifications qu'ils n'avaient pas faites
  (fichiers de `drop_insertion` annoncés, absents du diff) : un rapport d'agent se vérifie contre
  `git diff`, jamais sur parole.
- Sans compilateur, trois passes d'agents ont écrit du Rust à l'aveugle ; chacune a produit au
  moins une régression que seul le run complet a vue (pin de schéma, lint
  `hir-fact-call-in-codegen`, un sample de constantes plus permissif que le langage).

## 7. À inscrire au ledger (non fait ici)

Entrées à créer avec un id neuf et un repro, selon `.claude/roadmap/README.md` :

1. un store de classe dans un champ nullable ne déplace pas (repro ci-dessus, rc=7) ;
2. le message E0501 d'un store parle d'un argument `own` ;
3. `T[]` alias contre `T[N]` copie (documenter ou unifier) ;
4. un paramètre ordinaire de struct passé par valeur : passage par adresse inféré ;
5. un global mutable importé d'une dépendance n'est pas refusé comme constante ;
6. une fonction qui enveloppe `panicMsg` n'est pas reconnue comme ne revenant pas ;
7. `AXLE_SAMPLE_FILTER` sans effet constaté, six samples sans `EXPECTED_EXIT`, doublon
   `axle_fmt::bin_sym`.

Déjà au ledger : §78 (enum récursif), §507 (copie d'un struct qui possède une ressource),
§515 (`share` d'un struct), §474 / §524 à §527 (paramètre `mut`).
