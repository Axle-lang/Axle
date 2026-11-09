# `language/` — la surface que l'utilisateur écrit

| Fichier | Objet | Statut |
|---|---|---|
| [`syntax-propositions-ouvertes.md`](syntax-propositions-ouvertes.md) | les 3 `PROP-XXX` que le balayage de cohérence laisse ouvertes : séparateur de champ, sous-motifs de variant, `?.` sur index | description actionnable, aucune implémentation. Suivi ledger `§15.5` |
| [`inline-llvm-block.md`](inline-llvm-block.md) | `llvm<T>(…) { … }` : un bloc d'IR inline, là où la stdlib passe par libm / FFI | **viable, non exécuté** — rien du construit n'est dans l'arbre (pas de jeton `llvm`, pas de nœud HIR, pas de lowerer) |

Le registre des décisions ([`../../decisions/`](../../decisions/README.md)) garde ce qui a été
tranché et ne se rouvre pas ; ces deux plans sont ce qui est encore ouvert.

Deux autres sujets de surface ont leur dossier : [`../types-and-contracts/`](../types-and-contracts/README.md)
(types bornés, contrats) et [`../annotations/`](../annotations/README.md) (le moteur d'annotations).
