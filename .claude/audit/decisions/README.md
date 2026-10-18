# `decisions/` — ce qui est tranché, et ne se rouvre pas

Une fiche ici répond à **une** question : *pourquoi cette proposition-là a été refusée,
ou retenue dans l'autre sens ?* Elle existe parce qu'un lecteur qui retrouve la
proposition sans la décision refait le travail à l'envers — le ledger portait encore
« adopter `T?` » comme une entrée P0 ouverte alors que la question était tranchée en
gardant `T | null`.

## Le registre

**La plupart des lignes pointent ailleurs, et c'est voulu** : une décision assez grosse
pour porter sa propre spec reste avec sa spec, une décision déjà écrite dans
`.claude/docs/` y reste. Le registre ne les rapatrie pas — il les rend trouvables par
quelqu'un qui ne sait pas qu'elles existent, ce qu'aucune des pages ne peut faire pour
les autres.

| Sujet | Statut | Où vit l'argument | Où vit le travail |
|---|---|---|---|
| Instanciation : `new X()` contre `MyClass::new()` | **tranchée** — `new` reste | [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §1 | — |
| Nullable : `T \| null` contre le suffixe `T?` | **tranchée** — `T \| null` reste | [`axle-syntax-coherence-audit.md`](axle-syntax-coherence-audit.md) §2 | — |
| Modèle de concurrence — un seul handle `Future<T>`, un seul verbe `await`, `Thread` comme second handle | **construite** — la spec qui conçut ce modèle proposait `Task<T>`, `async fn` retiré et `.within` pour le délai ; le langage a tranché l'inverse sur ces trois points, et c'est le code qui fait foi | [`../../docs/concurrency/README.md`](../../docs/concurrency/README.md) | — |
| `let` immuable par défaut, `const` local retiré | **construite** — livrée en 0.17.0 (CHANGELOG, **Breaking**), sur le plan de la fiche ci-contre ; la réécriture des pages qui promettaient le contraire est faite elle aussi (worktree `docs/src/language/tour.md`, `conventions.md`) | [`../design/language/remove-const-plan.md`](../design/language/remove-const-plan.md) §0 | — |
| Constats de review refusés ou reportés — division flottante IEEE, glob `use x::*`, port dans le chemin de module, `>>>`, `pub(dir)`… | **tranchés**, chacun renvoyé à la page qui porte l'argument (`.claude/docs/`, `E0019`) | [`roadmap/features.md`](../../roadmap/features.md) §79 pour la visibilité de répertoire | — |
| Surface de syntaxe — le résidu du balayage de cohérence | **ouvert**, 5 propositions `PROP-XXX` | [`roadmap/features.md`](../../roadmap/features.md) §15.5 | §15.5 |
| Surface langage — les neuf questions `D1`…`D9`, chacune avec ses réponses candidates et leur coût | **à trancher** | [`roadmap/features.md`](../../roadmap/features.md) §70…§79 | §70…§79 du ledger |
| Référence non possédante dans un champ ou un paramètre (`&T` / `ref T`, à la Rust) | **refusée** — Axle n'aura pas de références empruntées écrites dans les types : un objet qu'un autre lit sans le posséder se partage par `Shared<T>` / `Weak<T>`, ou la structure se réorganise pour qu'un seul le possède | ici | — |

La ligne « constats refusés ou reportés » ne recopie pas le détail : chaque refus est
renvoyé à la page qui porte l'argument, et une copie partielle ferait du registre la
source la moins complète des deux — exactement le piège qu'il est censé fermer.

## La règle qui fait entrer une fiche ici

Une décision mérite une fiche quand **la proposition survivrait à la décision** : un
catalogue la porte encore, un projet utilisateur la redemandera, une review la
re-listera. Une décision que personne ne peut re-proposer n'a pas besoin d'être défendue
par écrit — la page qui décrit le mécanisme suffit.
