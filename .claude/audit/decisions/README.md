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
| `let` immuable par défaut, `const` local retiré | **construite** — livrée en 0.17.0 (CHANGELOG, **Breaking**) ; la réécriture des pages qui promettaient le contraire est faite elle aussi (`docs/src/language/tour.md`, `conventions.md`) | [`CHANGELOG.md`](../../../CHANGELOG.md) 0.17.0 | — |
| Constats de review refusés ou reportés — division flottante IEEE, glob `use x::*`, port dans le chemin de module, `>>>`, `pub(dir)`… | **tranchés**, chacun renvoyé à la page qui porte l'argument (`.claude/docs/`, `E0019`) | [`roadmap/features.md`](../../roadmap/features.md) §79 pour la visibilité de répertoire | — |
| Surface de syntaxe — le résidu du balayage de cohérence | **ouvert**, 3 propositions `PROP-XXX` (029, 047, 049) | [`roadmap/features.md`](../../roadmap/features.md) §15.5 | §15.5 |
| Surface langage — les neuf questions `D1`…`D9`, chacune avec ses réponses candidates et leur coût | **à trancher** | [`roadmap/features.md`](../../roadmap/features.md) §70…§79 | §70…§79 du ledger |
| Le mot de la propriété : `self` reste explicite (pas de `self` implicite), il n'y a **pas de mot `borrow`** (emprunter est le défaut, un mot de plus serait du bruit), et le marqueur `own x` au site d'appel est supprimé (`own` reste un contrat de paramètre) | **tranchée** — trois propositions de la revue de surface de novembre (`M-02`, `S-06`, le marqueur d'appel) sont refusées | [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md) ; [`../proposals/memory/ownership-contract.md`](../proposals/memory/ownership-contract.md) ; [`roadmap/features.md`](../../roadmap/features.md) §484 pour le marqueur encore accepté par le parseur | §484 |
| Les transitions de propriété sont des **verbes préfixes**, jamais des méthodes ni des appels : `share x`, `share new C()`, `unshare s`, `downgrade s`, `upgrade w` ; ils ne sont des verbes que devant un opérande | **construite** — livrée sous ces noms (la revue proposait `.intoOwned()`, `Shared::new`, `Shared::from`) | [`CHANGELOG.md`](../../../CHANGELOG.md) `[Unreleased]` ; [`.claude/docs/memory/ownership/transitions.md`](../../docs/memory/ownership/transitions.md) | — |
| Libérer à la main : `drop x;`, instruction préfixe ; `free` est retiré **sans alias déprécié** et n'est plus un mot-clé | **construite** | [`CHANGELOG.md`](../../../CHANGELOG.md) `[Unreleased]` ; [`.claude/docs/language/expressions-and-control-flow.md`](../../docs/language/expressions-and-control-flow.md) | — |
| Allouer un tampon : `new T[n]`, tranches mises à zéro ; `malloc` n'est plus un mot du langage, pas même dans la stdlib | **construite** | [`CHANGELOG.md`](../../../CHANGELOG.md) `[Unreleased]` ; [`.claude/docs/memory/tiers/dynamic-arrays.md`](../../docs/memory/tiers/dynamic-arrays.md) | — |
| Un champ possède ce que son type dit : les qualificatifs `own` / `shared` de champ sont refusés au parse. Un membre non marqué d'un `struct` ou d'un `enum` est **ouvert**, celui d'une `class` reste privé. Le `for` C-style est conservé | **construite** pour les deux premiers, **tranchée** pour le dernier | [`CHANGELOG.md`](../../../CHANGELOG.md) `[Unreleased]` | — |
| Les sept refus de surface : mot `borrow`, `self` implicite, références `&T` / `ref T`, `exception` fusionnée dans `class`, retrait de `new`, `let` mutable par défaut, suffixe `T?` | **refusées**, chacune avec sa raison | [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md) | — |
| Revue de syntaxe v0.23 — quatorze décisions `D1`…`D14` (`var`, `extends`/`implements`, `impl Trait for Type`, `==` strict, itération unique, `if` expression…), vérifiées contre le code : trois constats sont faux (paramètre classe déjà read-only, `ArrayList<Point>` accepté, bras de `match` en bloc qui rendent) | **ouvert** | [`2026-11-23-syntax-review-v0.23.md`](2026-11-23-syntax-review-v0.23.md) | — |
| Un décideur par fait dans les passes HIR — écriture (`ExprWrite::binding`), agrégat (`aggregate_flow`), ouverture d'un corps (`may_be_*_into_call_site`) ; ce qui reste ouvert (qui déclare quels locaux) | **construite** pour les trois, **ouvert** pour le reste | [`2026-11-18-deciders-hir-passes.md`](2026-11-18-deciders-hir-passes.md) | — |

La ligne « constats refusés ou reportés » ne recopie pas le détail : chaque refus est
renvoyé à la page qui porte l'argument, et une copie partielle ferait du registre la
source la moins complète des deux — exactement le piège qu'il est censé fermer.

## La règle qui fait entrer une fiche ici

Une décision mérite une fiche quand **la proposition survivrait à la décision** : un
catalogue la porte encore, un projet utilisateur la redemandera, une review la
re-listera. Une décision que personne ne peut re-proposer n'a pas besoin d'être défendue
par écrit — la page qui décrit le mécanisme suffit.
