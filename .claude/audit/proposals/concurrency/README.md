# `concurrency/` — tâches, threads natifs, canaux

| Fichier | Objet | Statut |
|---|---|---|
| [`axle-concurrence-spec.md`](axle-concurrence-spec.md) | tâches avec pile, un seul `Task<T>`, un seul `await`, `Chan<T>` fermé par comptage de senders, `async fn` retiré | **en partie construit, sous d'autres noms** : les tâches avec pile, le verbe `await`, le CAS entier et `swap` des atomiques, `synchronized` à clé obligatoire existent ; la poignée s'appelle `Future<T>`, `async fn` reste, le délai est `.timeout`. `Chan<T>` à senders comptés, `TaskGroup`, `Task::any`, annulation coopérative, superviseur de porteurs, `Thread` à priorité/épinglage, non |
| [`native-thread.md`](native-thread.md) | ce que la classe `Thread` laisse ouvert : la porte d'abandon, le trou des graines de `thread_locality` sur les globales, les limites | la classe, ses entrées runtime et ses samples sont en place ; reste `Thread` seule classe-handle sans `__release` (`§130`) |

**Lire la spec avec le registre des décisions à côté** : [`../../decisions/README.md`](../../decisions/README.md)
dit que **le code fait foi** sur les trois points où la spec diverge de ce qui est construit.

## Ce qui les relie à `resource-audit/`

Une tâche a une pile (1 MiB réservés), un frame de coroutine et des blocs d'arguments : ce sont les
trois portes que la staticlib n'avait pas comptées. Le pic concurrent d'un programme est la **somme**
des tâches vivantes, et l'analyse statique le borne ainsi. Le détail est dans
[`../resource-audit/02-mesure-dynamique.md`](../resource-audit/02-mesure-dynamique.md) (M1) et
[`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md) (règles `spawn` / `await`).
