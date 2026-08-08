# Revue externe — invalidation, dominance, god-object

> Retour reçu à la fin de L3, à traiter **après** la fin des lots en cours.
> Consigné ici plutôt qu'en mémoire de session : c'est le seul endroit qui
> survit à une coupure.

## Statut de chaque point au moment de la revue

| Point | Verdict | Où ça atterrit |
|---|---|---|
| 1. `invalidate()` est déclaratif donc facultatif | **Juste, et c'est le risque n°1** | L5 (le rapport sema l'avait sous `PC1`/`PC2`, moins bien formulé) |
| 2. Dominance syntaxique = famille de trous | **Juste ; le moteur existe déjà, l'adoption non** | L2 a livré `BuiltCfg`/`DomTree`/`DomFrontier`/`PostDomTree`/`LoopForest` ; L5 fait converger les 5 lowerings |
| 3a. `div_guard_safe` doit être un champ de nœud | **Déjà fait** | L3a a créé `DivFacts` boxé sur `HirArithBinary` ; L3b l'écrit |
| 3b. `Invalidates` est global au programme | **Neuf et exact** | à faire — voir ci-dessous |
| 3c. `HirProgram` mélange trois durées de vie | **Juste** | rejoint le constat « 35 faits hors du nœud » de l'audit |

## 1 — L'invalidation doit être exigée par le type

Le défaut n'est pas l'absence de groupes d'invalidation : ils existent, et
`Reason::invalidation_group()` est un match total, donc une raison ne peut pas
naître sans groupe. Le défaut est que **l'appel** à `invalidate()` reste à la
charge du pass.

L'incohérence, telle que la revue la formule : on refuse un `_ => None` parce
qu'il est silencieusement faux le temps d'un commit, et on accepte un
`invalidate()` oublié qui l'est jusqu'au prochain rapport de corruption.

Forme visée :

```rust
trait HirPass {
    /// Ce que ce pass détruit. Match total, comme `survives_renumbering`.
    fn invalidates(&self) -> Invalidates;
    fn run(&mut self, p: &mut HirProgram) -> Changed;
}
```

L'ordonnanceur applique `invalidate` après chaque `run` rendant `Changed::Yes`.
Le pass déclare, le driver exécute ; un pass neuf ne compile pas sans répondre.
Sous-produit gratuit : `--emit=pass-timings` et la détection de non-convergence.

## 2 — La famille de trous de dominance

Le trou déjà bouché à la main (`call_interface_facts`, traité « exactement
comme une garde dominante le serait ») n'est pas isolé. La forme la plus
courante en code défensif réel :

```
if (i >= arr.length) return;   // ou throw, ou break
arr[i] = 0;                    // sûr, et syntaxiquement hors du `if`
```

Le fait vient de la **terminaison du chemin alternatif** — une propriété du
graphe, pas de l'imbrication. Les autres membres, tous à venir :

- `break` / `continue` sortant d'une région gardée ;
- une garde dans un `try` dont le `catch` reprend la main ;
- convergence de deux branches établissant le même bound ;
- `&&` / `||` court-circuités (`if (i < n && arr[i] > 0)`) ;
- une garde dans un `defer` / `finally`.

Asymétrie de coût : chacun est soit une optimisation perdue (acceptable), soit,
mal rustiné, une **élision non fondée** (mémoire corrompue).

**Ce qui est déjà là** : le kernel porte `BuiltCfg`, `DomTree`, `DomFrontier`,
`PostDomTree`, `LoopForest`, avec les arêtes irréductibles rapportées plutôt
qu'absorbées. Le pas manquant est l'adoption (L5), pas la construction.

**Ce qui manque et que la revue apporte** : ces six formes comme **corpus de
tests**, chacune avec un sample qui tourne, pour que « la dominance est exacte »
cesse d'être une intention. À écrire avant l'adoption, pas après — un test écrit
après le fix ne prouve que le fix.

Sous-produit visé : `Invalidates::ControlFlow` devient **calculable** au lieu
d'être déclaré.

## 3 — `HirProgram`

**3b, le point neuf.** `Invalidates` est global au programme : un hoist dans une
fonction tue les faits `ControlFlow` de toutes les autres. Le mécanisme sélectif
redevient « jeter presque tout », c'est-à-dire précisément l'échec que sa propre
doc identifie et prétend éviter. À scoper au moins par `FunctionId`.

**3c.** Trois durées de vie dans une struct : options de compilation
(`strict_error_model`, `is_stdlib_build`, `program_weak_free`), résultats
d'analyse, index. Découpage `HirProgram { model, config, analyses, indices }`.

**3a est en cours** — `DivFacts` est un champ de nœud boxé depuis L3a. Les tables
survivantes sont en double écriture le temps que les lecteurs basculent, et
disparaissent ensuite ; c'est de la dette datée, pas un choix.

## Cause racine à traiter séparément — `range/interp.rs`, bras `Defer`

**Rapporté par l'agent L5-A, pas encore revérifié par la session principale.**

Le bras `Defer` de `range/interp.rs` **jette l'effet d'environnement du corps
différé**, alors que l'écriture différée s'exécute réellement
(`defer { d = 0 }` + `continue` ⇒ `d == 0` après la boucle). L'invariant de
tête de boucle devient donc faux, et la narrowing du garde le transforme en ⊥
sur un chemin vivant.

C'est ce qui rend ⊥ **atteignable en code réel**, et non un artefact de code
mort — ce qui change la nature de la faute des trois lecteurs vacueux
(`is_nonneg`, `is_positive`, `fits_index`) de « élision perdue » à
« garde supprimée sur un chemin qui s'exécute ».

**Ce que le correctif L5-A ferme, et ce qu'il ne ferme pas** : il ferme
l'instance où l'intervalle faux est ⊥. Le même trou produit aussi des
intervalles **faux mais non-⊥** (`d ∈ [5,5]` cru contre `d == 0` réel), qui
mènent au même trap matériel par une cause distincte. Aucun refus de ⊥ ne les
attrape.

### Vérification par la session principale — la reproduction n'a PAS été reproduite

Le sample `l5a_contradictory_divisor_keeps_its_guard.axle` **trappe
correctement** (exit 1, message runtime) avec le correctif : ça, c'est établi
par exécution directe.

En revanche, **je n'ai pas réussi à le faire rougir sans le correctif**. Deux
tentatives, en remettant le lecteur vacueux :

- `positive_range::divisor_is_positive` → `Interval::is_positive()` : exit 1 ;
- `interval_proves_positive` (le point d'étranglement) → `interval.is_positive()`
  : exit 1.

Donc, dans l'arbre actuel, ce sample **n'est pas la garde de régression qu'il
prétend être** — quelque chose d'autre l'empêche déjà d'atteindre l'état
fautif. Deux candidats, non départagés : le refus de ⊥ posé en amont par
`carry`/`eval` sur d'autres sites, ou le changement de l'agent CFG qui a cessé
de minter un nœud pour le code mort (celui-ci était *entry-seedé*, donc porteur
de faits d'entrée sur un chemin non exécuté).

Ce que ça change, et ce que ça ne change pas :

- **Le correctif reste juste** : un prouveur ne doit jamais rendre « prouvé »
  sur un ensemble vide, indépendamment de l'atteignabilité.
- **Les codes de sortie annoncés par l'agent** (`0xC0000094`, `2`) n'ont pas
  été obtenus par `cargo` — il a dit ne pas l'avoir lancé. Ils viennent
  probablement du serveur MCP, qui exécute le binaire **release** et peut être
  périmé de plusieurs lots. À ne pas traiter comme mesurés.
- **Le statut de « miscompile vivant » est donc à considérer comme non
  établi**, jusqu'à ce que quelqu'un produise un programme qui rougit
  réellement sur l'arbre courant.

À faire, dans cet ordre :
1. Reconstruire une reproduction qui rougisse **sur l'arbre courant**, ou
   conclure que le trou `Defer` est le seul chemin restant et l'attaquer
   directement.
2. Corriger le bras `Defer` pour qu'il applique l'effet du corps différé.
   ⚠️ Ça **élargit la précision partout** — mesurer avant de conclure.
3. Un sample propre pour l'intervalle faux non-⊥, distinct de
   `l5a_contradictory_divisor_keeps_its_guard.axle`.

## Ordre d'exécution retenu

1. Finir les lots en cours (L3b → L7) sans dévier.
2. Écrire le corpus des six formes de dominance — **avant** l'adoption du CFG,
   pour qu'il soit vu rouge.
3. `HirPass::invalidates()` + application par l'ordonnanceur (avec L5).
4. Scoper `Invalidates` par `FunctionId`.
5. Découper `HirProgram`.
