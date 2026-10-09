# `reviews/` — le langage vu depuis un projet qui s'en sert

Une review était écrite **depuis l'extérieur du compilateur** : quelqu'un avait écrit
des milliers de lignes d'Axle et racontait ce que ça lui avait coûté. C'est la seule
source du dossier `audit/` qui ne venait pas de la lecture de `crates/`, et c'est aussi
ce qui la rendait fragile : **la parole d'une review ne compte pas, le fichier qu'elle
cite compte.** Sur les 31 constats de la review vue depuis smalt, 11 étaient faux contre
la source du jour.

**Aucune fiche ne reste ici.** Une review est une photographie d'un état du langage ;
l'état a bougé (le handle unique `Future<T>`, les génériques, les closures, les
collections), donc leurs constats sont morts ou déjà triés. Ce qui tenait est au ledger :
les neuf questions de surface `D1`…`D9` et les constats refusés en
[`roadmap/features.md`](../../roadmap/features.md) §70…§79, les propositions de syntaxe
en §15.5, la dette de doc en §17, les décisions d'API en `reference.md` §11.3.

La leçon qui survit : **le premier chantier d'une review est rarement dans le
compilateur.** Quand l'auteur d'un projet de cette taille ne trouve pas une
fonctionnalité qui existe, elle est absente du point de vue du produit, et le correctif
est dans [`docs/`](../../../docs/).
