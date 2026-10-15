# Revue du langage Axle — syntaxe, confort, manques, incohérences

Revue faite **du point de vue du développeur qui écrit du Axle tous les jours**.
Le déclencheur est [smalt](https://github.com/Axle-lang/smalt) — une
bibliothèque de Axle (trois backends OS, un rasteriseur logiciel, des
déclarations `extern "C"`, des blocs `unsafe`, écrite sans binding) — mais
l'objet de la revue est **le langage**, pas la bibliothèque.

Le critère de jugement, posé par l'auteur du langage : *« aussi agréable que
faire du TS »*, avec du plus bas niveau là où il faut, et le très-bas-niveau
confiné dans `unsafe`.

---

## Fichiers

| Fichier | Contenu |
|---|---|
| [`01-syntaxe.md`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md) | Le tour complet de la syntaxe : ce qui est excellent, ce qui coûte à écrire, ce qui piège. Chaque point a un verdict. |
| [`02-nomenclature-et-chemins.md`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md) | Les mots-clés, les noms de la stdlib, les conventions de nommage, et les chemins à raccourcir. |
| [`03-ce-qui-manque.md`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) | Les manques classés par coût quotidien, chacun avec le bloqueur réel (mécanisme, pas opinion). |
| [`04-verbosite-et-redondance.md`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md) | Ce qui est sur-conçu, redondant, ou payé par l'utilisateur alors que ça ne le concerne pas. |
| [`05-incoherences-doc-code.md`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md) | Les endroits où la doc dit encore le contraire du compilateur — **vérifiés un par un**, avec le fichier et la ligne. |
| [`06-plan-actions.md`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) | Le plan des actions encore ouvertes : correctifs pas chers, chantiers sema, décisions de design. |
| [`07-lecture-croisee.md`](LANGUAGE_REVIEW_07_LECTURE_CROISEE_2026-10-14.md) | Lecture croisée avec une **seconde revue indépendante** : réconciliation des deux corpus smalt, tri de ses constats en vérifiés / périmés / à trancher, mes erreurs, mes désaccords de fond, et la fusion des deux plans. |
| [`08-exceptions.md`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) | Revue du **modèle d'erreur** — du runtime (transport de la faute, dispatch par `class_id`, placeholders stdlib) à l'API (`!`, `catch` en expression, `finally`, constructeurs qui jettent). Les deux manques de fond restants sont le **chaînage** (`cause`) et la **conversion à la propagation**. |

---

## Méthode et sources

Lu intégralement :

- `.claude/docs/language.md` + les pages de `.claude/docs/language/`
- `.claude/docs/north-star.md` (cible vs livré)
- `.claude/docs/stdlib/` (README, surface-convention, lang, core, io, text, numeric, time, sys, collections, concurrent) + `north-star`
- `docs/src/` (le tour, les conventions, le concept-index, le pattern-matching, les recipes, le getting-started)
- `CHANGELOG.md` — pour dater les renommages et les ruptures
- `.claude/roadmap/features.md` (le ledger des manques déjà identifiés, avec leurs bloqueurs mesurés)
- `tests/samples/`, `tests/programs/`

**Avertissements de méthode.**

1. **Le binaire `axle-mcp` peut être en retard sur l'arbre.** Toute affirmation
   de cette revue qui touche au comportement vient donc des **sources du
   compilateur** (AST, parser, sema) ou du corpus, jamais du binaire MCP.
2. **La doc interne, la doc publique et le code se contredisent par endroits.**
   Ces contradictions sont traitées comme un résultat de la revue, pas comme un
   bruit : elles ont leur propre fichier ([`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md)).
3. **Lire le code ne suffit pas.** Une partie des constats a été faite en
   **lançant le compilateur** sur des programmes jetables (jamais le MCP).

**Note de fraîcheur.** Cette revue est un instantané : plusieurs de ses constats
ont été **corrigés dans l'arbre depuis** (voir la mention « fait » dans chaque
fichier), et les fichiers ne conservent que ce qui reste **ouvert**.

---

## Verdict global

Axle a un noyau de design **nettement meilleur que celui de TS** sur les trois
points où TS souffre le plus, et c'est là qu'il faut regarder d'abord :

- **Les erreurs sont dans le type de retour.** `fn read(p : string) : Config !
  IOException, ParseException`, avec le `catch` en position d'expression. C'est
  `Result` sans la cérémonie `match Ok/Err`, sans marqueur au site d'appel (le
  `!` de la signature est le contrat), et sans la fuite d'une erreur non
  vérifiée — **aucune** exemption, même `RuntimeException`.
- **La mémoire est inférée, mais pas magique.** Trois préfixes (`own`, `mut`,
  rien) + un type (`Shared<T>`), quatre étages, et `defer` pour l'ad-hoc. On ne
  peut pas écrire de double-free sans écrire d'`unsafe`.
- **La valeur et la référence sont deux déclarations distinctes** (`struct` /
  `class`), au lieu d'être un attribut qu'on oublie. `enum` + `match` exhaustif,
  `struct { … }` avec défauts par champ et `..base`, args nommés — la couche
  « modéliser des données » est très au-dessus de TS.

Le problème n'est pas là. Le problème est **ailleurs, et il est quotidien** :

1. **Le confort s'arrête au premier conteneur.** `for (v of xs)` ne marche que
   sur un range et un tableau. Pas d'`Iterator<T>` implémentable ([`§116`]),
   donc dans smalt les boucles sur une collection s'écrivent
   `for (i of 0..xs.size())` + `xs.get(i) ?? 0`, et une `ArrayList` se parcourt
   avec un index. C'est le manque le plus coûteux du langage, et il touche le
   type le plus utilisé.
2. **La verbosité des maths.** Pas de surcharge d'opérateurs ([`§77`], bloqué
   par l'absence de détection d'ambiguïté, [`§5.12`]) : `Vec3` s'écrit
   `a.plus(b).scaled(2.0)` au lieu de `(a + b) * 2.0`. Pour un langage qui
   vise le jeu/le bas niveau, c'est le plus gros écart avec la promesse « aussi
   agréable que TS ».
3. **Pas de bloc porteur de valeur** ([`§71`]) : donc pas d'`if`-expression, pas
   d'`unsafe`-expression, pas de `let x = if (c) { a } else { b };`. Le ternaire
   `?:` est le seul recours, et il ne compose pas.
4. **La casse des renommages.** `Task<T>` + `.join()` → `Future<T>` + `await`
   en 0.16.0, `let` immuable en 0.17.0 : deux ruptures **dans la même semaine**,
   qui ont demandé la migration d'une bibliothèque vitrine entière. Elle a été
   faite, mais des sites ont été oubliés (le sous-module de smalt porte encore
   `let running = true; … running = false;`), et rien n'outille cette passe.

Et un défaut de surface qui subsiste : **le défaut de visibilité d'un membre de
`class` est la classe, pas le fichier**, ce qui fait écrire `pub(crate)` sur la
quasi-totalité des membres d'une bibliothèque découpée en modules.

> **Une seconde revue indépendante a été relue après coup** (un brief à tickets).
> Ses constats ont été vérifiés un par un et réconciliés dans
> [`07-lecture-croisee.md`](LANGUAGE_REVIEW_07_LECTURE_CROISEE_2026-10-14.md), y compris les endroits où je
> m'étais trompé.

**Corrigés depuis la rédaction** (ils ne sont donc plus comptés comme des
défauts) : le constructeur dérivé qui n'appelait pas `super(…)` (désormais
**E0777**), la méthode de `struct` qui devait être déclarée avant son appel
(résolution sur tout le corps), `println(unStruct)` et le motif de `struct` qui
sortaient en erreur interne de codegen (désormais **E0775** / **E0776**), le
`?` postfixe de propagation (retiré — voir [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#les-opérateurs)),
le modificateur `volatile` (retiré), `println(bool)` (affiche `true`/`false`),
et l'élargissement du *receiver gate* aux `f32`, `char` et aux non-signés.

---

## Les actions encore ouvertes

Classées par rapport bénéfice/coût. (Les correctifs de surface listés ci-dessus
sont faits ; cette liste ne garde que ce qui reste.)

### Vague A — correctifs, sans chantier

| # | Action | Fichier |
|---|---|---|
| 1 | Corriger les contradictions doc↔code encore ouvertes (`collections.md` « Reserved traits », `conventions.md:272`) | [`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md) |
| 2 | `const X : u32 = 7;` au niveau fichier : E0001 aujourd'hui ([`§20`]) | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 3 | Rendre `of` / `malloc` / `free` contextuels (mots réservés plats) | [`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md) |
| 4 | Un `assert` runtime + une primitive d'abandon hors du module `ffi/` | [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#les-chemins-à-raccourcir) |

### Vague B — les leviers de confort (jours)

| # | Action | Fichier |
|---|---|---|
| 5 | **Un protocole d'itération** (`Iterator<T>` implémentable + désucrage de `for`) — le plus gros gain de tout le lot | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 6 | Surcharge d'opérateurs, **après** avoir fermé la détection d'ambiguïté | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 7 | Bloc porteur de valeur → `if`-expression, `unsafe`-expression | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 8 | Motifs de tuple + de flottant dans `match` | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 9 | Constantes de type : `i32::MIN` au lieu de `math::i32Min()` | [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#les-chemins-à-raccourcir) |
| 10 | `Thread` dans le prelude (il est asymétrique avec `Future`) ; `ArrayList`/`HashMap` à discuter | [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#le-prelude) |
| 11 | `Exception.cause` + la conversion à la propagation (`!` qui se resserre) | [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) |

### Vague C — décisions de design (à trancher, pas à coder)

| # | Sujet | Fichier |
|---|---|---|
| 12 | `mut` porte deux sens (binding / propriété du paramètre) — à renommer ou à assumer explicitement | [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#letlet-mut-et-le-double-sens-de-mut) |
| 13 | `drop()` : le mot vient de Rust où il signifie « libérer », ici c'est un destructeur utilisateur | [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#drop-est-le-mauvais-mot) |
| 14 | Polymorphisme sur `class` : aujourd'hui **pas de vtable**, donc `is`/`!is` + `trait` sont les seuls recours | [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#classes-et-héritage) |
| 15 | Captures de lambda : scalaires par valeur + `Shared<T>`, rien d'autre | [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) |
| 16 | Politique de rupture : s'engager sur la stabilité de la surface avant d'écrire la doc « v1 » | [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#la-casse-des-renommages) |
| 17 | `@upsert` : mécanisme interne qui a fui dans la surface publique | [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#upsert--une-annotation-pour-une-sonde) |
| 18 | Familles d'erreurs « proches du bug » non-vérifiées (`IndexOutOfBounds`, `Arithmetic`, …) | [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) |

---

## Ce qu'il ne faut **pas** toucher

Pour éviter qu'une revue se lise comme « tout est à refaire » :

- `: R ! E1, E2` + `catch` en position d'expression. C'est le meilleur
  design du langage. La non-silence totale est chère (voir [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md)),
  mais c'est un pari assumé, pas un défaut.
- `defer` + `try (r : T = …)` + destructeurs synthétisés + `Closeable`/E0511.
- `struct` / `class` séparés, `..base`, les défauts par champ, le *field
  shorthand*, les args nommés.
- `match` exhaustif, `match type`, les or-patterns, la comparaison de `string`
  par contenu.
- Les annotations `@layout(packed)` / `extern "C" struct` / `sizeof` /
  `offsetof` / pointeurs de fonction C : c'est ce qui a permis à smalt d'exister
  sans un octet de C.
- Le système de ports (`axle.toml` + `crate::platform::sys_clock`) : aucune
  bibliothèque écrite en TS, Go ou Rust n'a ça d'aussi propre.
- `::` pour le statique, `.` pour l'instance. C'est inhabituel mais **cohérent**,
  et l'erreur E0027 est là pour l'apprendre.

---

## Source des identifiants `§N.M` cités

Ce sont les identifiants du ledger interne `.claude/roadmap/features.md`, cités
tels quels pour que chaque manque se rattache à l'entrée qui le porte déjà. La
revue n'ajoute pas d'entrées au ledger : elle regarde le langage depuis dehors.

*(Versée au dossier d'audit le 2026-10-14 : ses constats encore ouverts ont été portés
au ledger — [`features.md`](../../roadmap/features.md) §292…§302 et
[`docs.md`](../../roadmap/docs.md) §303. Le reste recoupait des entrées existantes ;
l'index [`reviews/README.md`](README.md) dit lesquelles.)*
