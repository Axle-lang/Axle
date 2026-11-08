# `reviews/` — le langage vu depuis un projet qui s'en sert

Une review était écrite **depuis l'extérieur du compilateur** : quelqu'un avait écrit des milliers de
lignes d'Axle et racontait ce que ça lui avait coûté. C'est la seule source du dossier `audit/` qui ne
venait pas de la lecture de `crates/`, et c'est aussi ce qui la rendait fragile : **la parole d'une
review ne compte pas, le fichier qu'elle cite compte.** Sur les 31 constats de la review vue depuis
smalt, 11 étaient faux contre la source du jour.

Ce dossier ne garde que **ce qui reste à faire**. Ce que le code a livré disparaît du fichier
(`git log`) ; ce que l'auteur a refusé vit dans [`../decisions/`](../decisions/) ; ce qui est faux
est retiré. Un constat ouvert a son entrée de ledger, et ce qu'une entrée ne peut pas porter — la
mesure du coût dans une bibliothèque réelle, la démonstration par programme d'une incohérence —
reste ici.

## Ce qui est ici

| Fichier | Date | Ce que c'est |
|---|---|---|
| [`LANGUAGE_REVIEW_2026-10-14.md`](LANGUAGE_REVIEW_2026-10-14.md) | 14 oct. | la synthèse de la première revue et ses actions encore ouvertes |
| `LANGUAGE_REVIEW_01` … `04`, `06`, `08` | 14 oct. | les annexes : syntaxe, nomenclature, manques, verbosité, plan d'actions, exceptions |
| [`LANGUAGE_REVIEW_2026-11-03.pdf`](LANGUAGE_REVIEW_2026-11-03.pdf) | 3 nov. | la RFC-AXLE-2026-11, un audit statique de la doc publique (`I-01`…`I-26`). **Source** de `§472`, dont le tableau est sa version lisible : un PDF ne se relit pas par recherche |
| [`axle-surface-syntax-review-2026-11.md`](axle-surface-syntax-review-2026-11.md) | 5 nov. | la revue longue de la surface (constats `M-`, `S-`, `X-`, `A-`, `L-`), rejouée sur le binaire |
| [`axle-api-incoherences-2026-11.md`](axle-api-incoherences-2026-11.md) | 5 nov. | la version courte, par l'exemple : une paire de bouts de code par fiche |

Les annexes du 14 octobre ont été purgées de leurs constats livrés (itération, traits génériques) et
revérifiées sur leurs points périssables ; le reste n'a pas été rejoué phrase par phrase.

## Où vont les constats

Chaque constat sort par une porte et une seule (le chemin est décrit dans [`../README.md`](../README.md)) :

- **le ledger**, pour ce qui est ouvert : [`roadmap/features.md`](../../roadmap/features.md)
  `§70…§79`, `§292…§302` (première revue), `§472` (la RFC), `§483…§488` (surface mémoire),
  `§497…§499` (assert et abandon, `dyn Trait`, politique de rupture), `§507…§513` (move au store, optimisations non locales, getter qui fuit, bas niveau, concurrence, cohérence
  stdlib, alias de type) ; [`roadmap/docs.md`](../../roadmap/docs.md) `§514` ; [`roadmap/bugs.md`](../../roadmap/bugs.md) `§474` (`mut` sur un paramètre
  valeur) ;
- **[`../decisions/`](../decisions/)**, pour ce qui est tranché et ne se rouvre pas, dont
  [`surface-refusals-2026-11.md`](../decisions/surface-refusals-2026-11.md) (les sept propositions
  refusées) ;
- **[`../proposals/`](../proposals/)**, pour ce qui est conçu et pas construit ;
- **`git log`**, pour ce qui est livré.

Tous les constats ouverts ont une entrée de ledger, groupée ou propre ; `§514` (docs.md) porte les règles
que la doc n'écrit pas. Ne pas supprimer un constat d'ici sans vérifier qu'il y est.

## La leçon qui survit

**Le premier chantier d'une review est rarement dans le compilateur.** Quand l'auteur d'un projet de
cette taille ne trouve pas une fonctionnalité qui existe, elle est absente du point de vue du produit,
et le correctif est dans [`docs/`](../../../docs/). Et la seconde : une source qui n'est pas le
compilateur, même multipliée par deux, ne le remplace pas — `@derive` sur un `struct` fut jugé
« accepté et ignoré » par trois sources, le binaire le refuse (`E0012`). Et la troisième : deux
lectures indépendantes d'un même corpus peuvent se contredire parce qu'elles n'ont pas lu le même
arbre (un site déployé contre des sources, un sous-module en retard contre le dépôt) ; la mesure
d'un constat porte l'arbre qu'elle a lu.
