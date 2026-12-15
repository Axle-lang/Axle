# Scratchpads — dix programmes dans la syntaxe cible

Chaque fichier applique les décisions de [`../SYNTHESE.md`](../SYNTHESE.md) à un domaine
différent. **Aucun ne compile avec le compilateur actuel** : c'est de la syntaxe proposée, et
chaque en-tête le dit. Les noms de stdlib inconnus sont marqués `(proposé)`.

Leur usage : on les lit pour juger si la syntaxe cible se lit et s'écrit bien à l'échelle, et
les endroits où le rédacteur a dû deviner une règle sont devenus les questions Q1 à Q22 de la
synthèse (§7 bis).

| # | Fichier | Domaine | Ce qu'il met à l'épreuve |
|---|---|---|---|
| 01 | [`01_ledger_comptes.axle`](01_ledger_comptes.axle) | Moteur de comptes | `exception` à message implicite, `own struct`, enum à charge nommée, `implements`, génériques bornés |
| 02 | [`02_analyse_logs_parallele.axle`](02_analyse_logs_parallele.axle) | Analyse de journaux parallèle | `spawn`/`thread`/`detach`, `Async::all(…).timeout(ms)`, `parks` en en-tête de fonction synchrone, `@vectorize(may)` |
| 03 | [`03_ingestion_capteurs.axle`](03_ingestion_capteurs.axle) | Pipeline de capteurs | R4 en conditions réelles : `own struct`, `Shared`, `own` aux appels, `copy`, `@local` |
| 04 | [`04_mixage_audio_simd.axle`](04_mixage_audio_simd.axle) | Mixage audio | `unsafe fn`, `@repr`, `@align`, `Mask<V>`, `@vectorize(must)`, `@overflow`, FFI |
| 05 | [`05_jeu_ecs_donjon.axle`](05_jeu_ecs_donjon.axle) | Jeu de donjon à composants | Enums à charge nommée, traits, `match` imbriqué, constructeur primaire |
| 06 | [`06_interpreteur_expressions.axle`](06_interpreteur_expressions.axle) | Lexer, parseur, évaluateur | `own enum` récursif, `never`, `fn(A) : R`, motifs, erreurs typées |
| 07 | [`07_serveur_http_async.axle`](07_serveur_http_async.axle) | Serveur HTTP asynchrone | Concurrence R5/R6, visibilité, middlewares en traits, arrêt propre |
| 08 | [`08_outil_cli_projet/`](08_outil_cli_projet/) | Mini-projet CLI en 20 fichiers | Modules, façades `mod.axle`, `pub(crate)`, `test`, `///`, `axle.toml` avec `edition` |
| 09 | [`09_bibliotheque_numerique.axle`](09_bibliotheque_numerique.axle) | Algèbre linéaire et statistiques | Conversions R2, bornes d'entiers, `@inline(must)`, génériques numériques |
| 10 | [`10_cache_cle_valeur.axle`](10_cache_cle_valeur.axle) | Magasin clé-valeur et cache LRU | Collection générique écrite à la main, itérateur, `T \| null`, `synchronized` |

## État après la seconde ronde

Les dix programmes ont été réalignés sur la [`SYNTHESE.md`](../SYNTHESE.md) corrigée : `parks`
est un modificateur d'en-tête et jamais dans `!`, `await f(x)` sans `async`, délai par
`.timeout(ms)`, `throw X(…)` sans `new`, `if` jamais en expression, type de fonction `(A) => R`.
Les noms absents de la stdlib et les formes non construites portent `// (proposé)`.

Deux fichiers ont des écarts connus, dits en en-tête de la synthèse :

- **`06`** : l'arbre de l'interpréteur est devenu un `trait Expr` et une `class` par nœud, parce
  qu'un `own enum` récursif n'est pas écrivable (E0001, E0789). `Value` reste un `own enum` plat.
- **`07`** : `readRequest`, `Server.run` et `reap` contiennent un `await` dans une boucle, ce que
  E0721 refuse aujourd'hui ; les corriger demande de restructurer le serveur.

## Limites

- Les tailles viennent de `wc -l`, pas de la qualité : un long fichier n'est pas un bon fichier.
- Un programme écrit par un agent n'est pas la preuve qu'une syntaxe est agréable ; c'est la
  preuve qu'elle s'écrit **sans impasse**, et la liste des impasses est la sortie utile.
- Les valeurs attendues des tests (messages d'erreur, positions de colonne) ont été calculées
  à la main, jamais exécutées.
