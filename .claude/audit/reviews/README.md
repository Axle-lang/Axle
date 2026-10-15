# `reviews/` — le langage vu depuis un projet qui s'en sert

Une review était écrite **depuis l'extérieur du compilateur** : quelqu'un avait écrit
des milliers de lignes d'Axle et racontait ce que ça lui avait coûté. C'est la seule
source du dossier `audit/` qui ne venait pas de la lecture de `crates/`, et c'est aussi
ce qui la rendait fragile : **la parole d'une review ne compte pas, le fichier qu'elle
cite compte.** Sur les 31 constats de la review vue depuis smalt, 11 étaient faux contre
la source du jour.

Une review est une photographie d'un état du langage, et la première qui a vécu ici n'a
laissé aucune fiche : quand tout son contenu a été trié, l'index suffisait à dire ce
qu'elle avait porté. Ce qui tenait est au ledger : les neuf questions de surface
`D1`…`D9` et les constats refusés en
[`roadmap/features.md`](../../roadmap/features.md) §70…§79, les propositions de syntaxe
en §15.5, la dette de doc en §17, les décisions d'API en `reference.md` §11.3.

**Une fiche reste aujourd'hui**, parce qu'elle porte ce qu'un ledger ne peut pas
porter : la mesure du coût dans une bibliothèque réelle (les boucles indexées, le
compte de marqueurs de visibilité), la démonstration par programme des contradictions
doc↔code, et la réconciliation de deux lectures indépendantes qui se contredisaient sur
le même dépôt. Elle vit dans neuf fichiers préfixés `LANGUAGE_REVIEW_*_2026-10-14.md` —
[`LANGUAGE_REVIEW_2026-10-14.md`](LANGUAGE_REVIEW_2026-10-14.md) est la synthèse, `01` à
`08` les annexes.

Ses constats encore ouverts sont montés au ledger au moment du dépôt —
[`roadmap/features.md`](../../roadmap/features.md) §292…§302 et
[`roadmap/docs.md`](../../roadmap/docs.md) §303. Le reste du corpus recoupait des entrées
existantes : §70…§79 (surface de langage), §15.5 (propositions de syntaxe), §17 (dette
de doc), §20 (non-signés), §38 (global mutable), §53 (blocs de doc), §71 (bloc porteur
de valeur), §73 (`static_assert`), §75 (warnings), §77 (§5.12), §112 (motifs de `match`),
§116 (`Iterator<T>`), §241 (traits réservés), §251 (label de boucle), §252/§281 (mots
réservés sans contexte), §253 (défauts de paramètre), §254 (découverte des modules),
§255 (sous-module en retard), §257 (chaînage et conversion).

La leçon qui survit : **le premier chantier d'une review est rarement dans le
compilateur.** Quand l'auteur d'un projet de cette taille ne trouve pas une
fonctionnalité qui existe, elle est absente du point de vue du produit, et le correctif
est dans [`docs/`](../../../docs/).
