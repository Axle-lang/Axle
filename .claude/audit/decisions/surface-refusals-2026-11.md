# Surface du langage — les propositions refusées, et pourquoi

> Sept propositions revenaient dans les revues d'octobre et de novembre 2026 (la revue de
> `smalt`, sa lecture croisée, l'audit de la doc publique, la revue de surface). Chacune a été
> **refusée** par l'auteur. Un lecteur qui retrouve la proposition sans la décision refait le
> travail à l'envers : c'est ce qui rend cette fiche utile. Les propositions elles-mêmes ne sont
> plus dans `reviews/` ; seule la raison du refus survit ici.

| Proposition | Décision | Raison retenue |
|---|---|---|
| Un mot `borrow` pour le contrat par défaut d'un paramètre (`fn read(borrow p : Point)`) | **refusée** | Emprunter est le défaut : un mot qui écrit ce que l'absence de mot dit déjà est du bruit. Une API publique documente son contrat en prose, comme elle le fait pour le reste. |
| `self` implicite dans la déclaration d'une méthode | **refusée** — `self` reste écrit | Décision de l'auteur (6 nov. 2026). La revue la jugeait coûteuse en frappe pour une information nulle, et l'auteur a gardé la forme explicite : `mut self` et `own self` s'écrivent à la place de `self`, donc un receiver écrit partout garde un seul emplacement pour son contrat. |
| Une référence non possédante écrite dans un type (`&T`, `ref T`, champ ou paramètre) | **refusée** | La promesse d'Axle est une mémoire inférée, sans annotation de durée de vie ni vérificateur d'emprunts. Un type référence rouvre exactement cette surface. Un objet qu'un autre lit sans le posséder se partage par `Shared<T>` / `Weak<T>`, ou la structure est réorganisée pour qu'un seul le possède. |
| Fusionner `exception` dans `class` (`class NotFound : Exception`) | **refusée** | Le mot-clé séparé n'est pas une redondance : il **garantit** qu'une exception n'est pas une classe ordinaire (une `class` ne peut pas sous-classer `Exception`) et il ancre les contraintes du modèle d'erreur — pas de `@derive`, pas de paramètre de type, `!` obligatoire au constructeur. Le champ `cause` qui accompagnait la proposition est un manque réel et reste suivi seul (`§257`). |
| Retirer `new` (instanciation par fonction ou par type) | **refusée** | `new` dit qu'il y a une allocation, ce que la lecture d'un appel ordinaire ne dit pas. Voir [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §1 pour `MyClass::new()`. |
| `let` mutable par défaut, `const` pour l'immuable (revenir sur la 0.17) | **refusée** | Un `let` immuable alimente l'analyse de portée, qui n'existe que sur les immuables et élide des vérifications de bornes ; il attrape les réécritures accidentelles ; et c'est le sens que Rust, Swift et Kotlin ont convergé à donner au même geste. |
| Le suffixe `T?` pour le nullable | **refusée** — `T \| null` reste | Voir [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §2. |

## Ce que ces refus n'interdisent pas

- **`mut` sur un paramètre**, qui n'écrit pas chez l'appelant pour un `struct` valeur, **n'est pas** refusé :
  l'auteur a décidé qu'il écrira à travers, comme pour une `class`, et c'est `§474`.
- **Le marqueur `own x` au site d'appel** est supprimé ; `own` reste un contrat de paramètre
  (`../proposals/memory/ownership-contract.md`, `§484`).

## Sources

Ces refus étaient dispersés : le registre [`README.md`](README.md), le ledger (`§484`, `§474`), et les revues
d'octobre et de novembre 2026, dont la lecture croisée est supprimée — ses trois enseignements de méthode
sont dans [`../reviews/README.md`](../reviews/README.md).
