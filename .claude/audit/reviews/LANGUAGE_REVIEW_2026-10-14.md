# Revue du langage Axle — ce qu'il reste à faire

Revue faite **du point de vue du développeur qui écrit du Axle tous les jours**. Le déclencheur est
[smalt](https://github.com/Axle-lang/smalt) — une bibliothèque de Axle (trois backends OS, un
rasteriseur logiciel, des déclarations `extern "C"`, des blocs `unsafe`, écrite sans binding) — mais
l'objet de la revue est **le langage**. Le critère, posé par l'auteur : *« aussi agréable que faire
du TS »*, avec du plus bas niveau là où il faut, et le très-bas-niveau confiné dans `unsafe`.

Ce fichier ne garde que ce qui reste à faire. Ce que le code a livré, ce que l'auteur a refusé et
ce qui était faux a été retiré (`git log`, et [`../decisions/surface-refusals-2026-11.md`](../decisions/surface-refusals-2026-11.md)).
Chaque action renvoie à l'entrée de ledger qui la porte.

## Fichiers

| Fichier | Contenu |
|---|---|
| [`01-syntaxe.md`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md) | Le tour de la syntaxe : ce qui coûte à écrire, ce qui piège. |
| [`02-nomenclature-et-chemins.md`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md) | Les mots-clés, les noms de la stdlib, les chemins à raccourcir. |
| [`03-ce-qui-manque.md`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) | Les manques classés par coût quotidien, chacun avec son bloqueur. |
| [`04-verbosite-et-redondance.md`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md) | Ce qui est sur-conçu, redondant, ou payé par l'utilisateur sans le concerner. |
| [`06-plan-actions.md`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) | Le plan : correctifs, chantiers, décisions. |
| [`08-exceptions.md`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) | Le modèle d'erreur : chaînage (`cause`) et conversion à la propagation. |

## Ce qui reste, par ordre bénéfice / coût

1. **La verbosité des maths.** Pas de surcharge d'opérateurs (`§77`, bloquée par `§5.12`) : `Vec3`
   s'écrit `a.plus(b).scaled(2.0)` au lieu de `(a + b) * 2.0`. C'est le plus gros écart avec la
   promesse « aussi agréable que TS » pour un langage de jeu.
2. **Pas de bloc porteur de valeur** (`§71`) : pas d'`if`-expression ni d'`unsafe`-expression ;
   le ternaire est le seul recours et il ne compose pas.
3. **La casse des renommages.** `Task<T>` + `.join()` → `Future<T>` + `await` en 0.16.0, `let`
   immuable en 0.17.0 : deux ruptures dans la même semaine, et rien n'outille la migration (`§499`).

### Vague A — correctifs, sans chantier

| Action | Entrée |
|---|---|
| Rendre `of` et `drop` contextuels | `§252`, `§281` |
| Un `assert` runtime et une primitive d'abandon hors de `ffi/` | `§497` |

### Vague B — les leviers de confort

| Action | Entrée |
|---|---|
| Surcharge d'opérateurs, **après** la détection d'ambiguïté | `§5.12`, `§77` |
| Bloc porteur de valeur → `if`-expression, `unsafe`-expression | `§71` |
| Motifs de tuple et de flottant dans `match` | `§112` |
| Constantes de type : `i32::MIN` au lieu de `math::i32Min()` | `§292` |
| `Thread` dans le prelude | `§300` |
| `Exception.cause` et la conversion à la propagation | `§257` |

### Vague C — décisions de design

| Sujet | Entrée |
|---|---|
| Un paramètre est réassignable, pas un `let` | [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) C1 |
| `drop()` nomme le destructeur, et `drop x;` libère : le même mot pour deux actes | `§297` |
| Polymorphisme sur `class` : pas de vtable, donc un signal au minimum | [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) C5 |
| Captures de lambda : scalaires et `Shared<T>`, rien d'autre | `§3.5` |
| Politique de rupture avant d'écrire la doc « v1 » | `§499` |
| `@upsert` : un mécanisme interne qui a fui dans la surface publique | `§298` |
| Familles d'erreurs « proches du bug » non vérifiées | `§301` |
