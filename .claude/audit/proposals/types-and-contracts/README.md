# `types-and-contracts/` — dire ce qu'une valeur peut être, et le prouver

| Fichier | Objet | Statut |
|---|---|---|
| [`range-types-and-multidimensional-iteration.md`](range-types-and-multidimensional-iteration.md) | bornes dans les types primitifs, analyse numérique et relationnelle interprocédurale, `for` à pas et multidimensionnel, `Vector` / `Matrix` / `Tensor` | **proposition, rien n'est construit** ; recoupe les analyses bounds / relational existantes ; trois décisions de surface à prendre (bornes contre génériques, `for` multidimensionnel, génériques const). Suivi ledger `§485` |
| [`refinement-contracts.md`](refinement-contracts.md) | contrats de raffinement `@requires` / `@ensures` / `@effect` / `@non_null_when` | **viable, non exécuté** — aucune surface de contrat n'existe ; la moitié *inférence* de la même machinerie existe (`axle_sema_kernel::relational`, les domaines) |

Les deux plans partent de la même observation : l'analyse relationnelle **infère** déjà des faits
(`i < n ≤ size`) que l'utilisateur ne peut ni **déclarer** ni **exiger**. Le premier propose de les
mettre dans les types, le second dans des contrats de fonction. Le choix entre les deux surfaces est
une décision de langage, à prendre avant d'en exécuter un.

## Ce qui les relie à `resource-audit/`

Un contrat `@requires(n <= 1000)` est exactement un `assume` permanent : il borne un symbole que
l'analyse de coût ne sait pas borner (`UnboundedInput`). Si l'un de ces plans est exécuté,
l'analyse de ressources n'a plus besoin de `assume` pour les fonctions qui le portent
([`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md)).
