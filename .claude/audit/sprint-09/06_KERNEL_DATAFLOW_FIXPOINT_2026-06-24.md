# Kernel de dataflow / point fixe — `axle_sema_dataflow`

> **Date** : 24 juin 2026
> **Rapport** : 06 / 06 — rapport **dédié** au troisième crate du kernel. Détaille le moteur de point fixe monotone générique, le recensement exact des analyses migrables (treillis + transfert par analyse, sourcés), et l'API de métriques.
> **Contrainte** : iso-sémantique. **Critique ici** : ces analyses sont des analyses de **sûreté** (l'ownership !) — un treillis migré doit accepter / rejeter exactement les mêmes programmes. Tout `compile_fail` reste rouge au même code `E0xxx`.

---

## Légende

```
  ⊥        élément bottom du treillis            ⊔   jonction (join / meet selon la direction)
  ◆        autorité unique                       ✗   réimplémentation maison (dette)
  CFG      graphe de flot de contrôle (intra-fn)  CG  graphe d'appel (inter-fn)
```

---

## 0. Pourquoi un crate dédié

Le rapport 01 §2 a recensé **≥ 7 analyses** qui réimplémentent chacune, à la main, un solveur de
point fixe monotone — sans moteur partagé. Ce n'est pas un détail : c'est le **cœur des analyses
de sûreté** d'Axle (ownership, definite-assignment, may-throw). Chaque réécriture est une
occasion de bug subtil (convergence ratée, jonction incorrecte) sur du code qui décide ce que le
compilateur accepte. Un moteur unique, testé une fois, supprime cette classe d'erreurs et
fournit gratuitement des métriques de convergence.

C'est le pilier le plus précieux du kernel — et le plus risqué à migrer. D'où ce rapport dédié.

---

## 1. Recensement sourcé des solveurs maison

| Analyse / check | Fichier:ligne | Graphe | Treillis (direction / jonction) | Rôle |
|---|---|---|---|---|
| `may_throw` | `hir_analyses/may_throw.rs:150` | **CG** | ensemble de fns may-throw / **union** | skip-poll codegen |
| `returns_owned_string` | `hir_analyses/returns_owned_string.rs` | CG | propagation transitive / union | owned-string prep |
| `subclass_closure` | `hir_analyses/subclass_closure.rs` | CG | clôture transitive / union | RTTI / vtables |
| `closeable_check` | `hir_checks/closeable_check.rs` | CG | propagation / union | E0xxx closeable |
| ownership flow | `hir_checks/ownership/flow/state.rs:80` | **CFG** | `State` / **meet** (treillis explicite) | ownership E05xx |
| `definite_assignment` | `hir_checks/flow/definite_assignment.rs:19` | CFG | ensembles assignés / **intersection** au join | E0xxx uninit |
| `double_await` | `hir_checks/double_await.rs` | CFG | état flow-sensitive / meet | E0xxx double-await |

Deux familles de graphe : **CG** (4 analyses, propagation inter-fonction par union) et **CFG**
(3 analyses, jonction intra-fonction par meet/intersection). Le moteur doit supporter les deux.

---

## 2. Le contrat du moteur

### 2.1 Les trois traits + le solveur

```rust
// crates/axle_sema_dataflow/src/lib.rs   (esquisse — la forme)

/// Treillis : valeur partiellement ordonnée avec un ⊥ et une jonction monotone.
pub trait Lattice: Clone + PartialEq {
    fn bottom() -> Self;
    /// Jonction. La DIRECTION (union pour « may », intersection pour « must »)
    /// est choisie par l'analyse via son treillis — le moteur ne tranche pas.
    fn join(self, other: Self) -> Self;
}

/// Graphe sur lequel itérer : CFG (successeurs) ou graphe d'appel (callers/callees).
pub trait Graph {
    type Node: Copy + Eq + core::hash::Hash;
    fn nodes(&self) -> &[Self::Node];
    fn neighbours(&self, n: Self::Node) -> &[Self::Node];   // succ (forward) ou pred (backward)
}

/// Fonction de transfert : effet d'un nœud sur l'état entrant.
pub trait Transfer {
    type Node: Copy + Eq + core::hash::Hash;
    type Lat: Lattice;
    fn apply(&self, node: Self::Node, input: &Self::Lat) -> Self::Lat;
}

/// Résout le point fixe monotone par worklist. Retourne l'état stable
/// par nœud + les métriques de convergence.
pub fn solve<G, T>(graph: &G, transfer: &T, direction: Direction) -> Solution<G::Node, T::Lat>
where G: Graph<Node = T::Node>, T: Transfer;

pub enum Direction { Forward, Backward }   // CFG forward (def-assign) / backward (liveness)

pub struct Solution<N, L> { pub states: HashMap<N, L>, pub metrics: Metrics }
```

### 2.2 Le solveur (mécanique, une seule fois)

```
fn solve(graph, transfer, direction) -> Solution
  ├─ init : state[n] = ⊥ pour tout n ; worklist = tous les nœuds
  ├─ tant que worklist non vide :
  │    n = worklist.pop()
  │    in  = ⊔ { state[p] | p ∈ entrants(n, direction) }      ← jonction (treillis)
  │    out = transfer.apply(n, in)                              ← politique de l'analyse
  │    si out ≠ state[n] : state[n] = out ; pousser sortants(n) dans worklist
  │    metrics.iterations += 1 ; metrics.revisits[n] += 1
  └─ retourner Solution { states, metrics }
```

Monotonie + treillis de hauteur finie ⇒ terminaison garantie (le moteur le documente comme
précondition ; un treillis non monotone est un bug d'analyse, pas du moteur).

---

## 3. Les analyses comme instances (politique fournie par `axle_sema`)

### 3.1 `may_throw` (CG, union)

```rust
// axle_sema/src/hir_analyses/lattices/may_throw.rs
struct MayThrow(HashSet<FunctionId>);
impl Lattice for MayThrow { fn bottom() { ∅ }  fn join(a, b) { a ∪ b } }     // « may » → union
struct MayThrowTransfer<'h> { hir: &'h HirProgram }
impl Transfer for MayThrowTransfer {
    fn apply(&self, fid, input) {
        // une fn may-throw si elle throw directement OU appelle une callee may-throw
        if throws_directly(self.hir, fid) || calls_a_may_throw(self.hir, fid, input) { input ∪ {fid} } else { input }
    }
}
// site d'appel :
let sol = solve(&call_graph, &MayThrowTransfer { hir }, Direction::Forward);
program.may_throw = sol.states…;   program.analyses_run.may_throw = true;   // via on_ran du Schedule
```

Le worklist `pop_front` de `may_throw.rs:150` **disparaît** dans `solve`.

### 3.2 ownership flow (CFG, meet)

```rust
// axle_sema/src/hir_analyses/lattices/ownership_flow.rs
// Le treillis EST le State::meet déjà écrit (state.rs:80) — on le déplace tel quel sous le trait :
impl Lattice for OwnershipState { fn bottom() { … }  fn join(a, b) { a.meet(&b) } }   // « must » → meet
```

Le `meet` existant (`state.rs:80`) est réutilisé **verbatim** comme `join` du treillis : la
sémantique d'ownership ne change pas d'un iota. Seule la **boucle** de point fixe est remplacée
par `solve`.

### 3.3 `definite_assignment` (CFG forward, intersection)

```rust
impl Lattice for AssignedSet { fn bottom() { univers }  fn join(a, b) { a ∩ b } }   // intersection au join
```

Le « keep the intersection at branch join » documenté à `definite_assignment.rs:19` devient le
`join` du treillis. Le transfert `apply` marque un local comme assigné.

### 3.4 Les autres

`returns_owned_string`, `subclass_closure`, `closeable_check`, `double_await` suivent le même
patron : leur logique de propagation reste (le `Transfer`), leur boucle disparaît (le `solve`).

---

## 4. L'API de métriques (demandée explicitement)

Un moteur unique expose, **par analyse**, ce qu'aucune boucle maison ne donne proprement :

```rust
pub struct Metrics {
    pub iterations: u64,                 // nb total d'évaluations de transfert
    pub revisits: HashMap<Node, u32>,    // nœuds re-visités (points chauds de convergence)
    pub converged_in: u32,               // nb de tours de worklist jusqu'à stabilité
    pub node_count: u32,
}
```

Couplé au `Profiler` de `axle_sema_pass` (timing par passe), on obtient un tableau de bord :
*coût temps × itérations × nœuds instables* par analyse. Utile pour repérer une analyse qui ne
converge pas vite (souvent le signe d'un treillis mal conçu) et pour piloter l'optimisation du
compilateur lui-même.

```
  ──▶ axle_sema_pass : combien de TEMPS par passe
  ──▶ axle_sema_dataflow : combien d'ITÉRATIONS / RE-VISITES par analyse de point fixe
       ⇒ une analyse lente ET très ré-itérée = treillis à revoir ; lente mais 1 tour = transfert coûteux.
```

---

## 5. Garde-fous de migration (le crate le plus risqué)

C'est une analyse de **sûreté** : la moindre erreur de jonction change ce qui est accepté.
Règles strictes :

1. **Migrer UNE analyse à la fois**, dans l'ordre de risque croissant :
   ```
     may_throw (CG, union, peu subtil)  ──▶  definite_assignment (CFG, intersection)
       ──▶  ownership_flow (CFG, meet, LE PLUS SUBTIL — en dernier)
   ```
2. **Réutiliser le treillis existant verbatim** (le `meet` de `state.rs:80` devient `join`) — ne
   pas réécrire la sémantique, seulement remplacer la boucle.
3. **Corpus de non-régression** : après chaque migration, tous les `compile_fail` d'ownership /
   uninit / async restent rouges **au même code `E0xxx`** ; tous les `compile_pass` restent
   verts. C'est le contrat de test (CONV-034). Un seul changement de couleur = reverte.
4. **Property-test du moteur** : un test générique vérifie que `solve` sur un treillis monotone
   de hauteur finie converge et est indépendant de l'ordre du worklist (déterminisme).

---

## 6. Arbre d'appel cible (dataflow dans la phase analyses)

```
fn run_analyses() ─▶ Schedule analyses [axle_sema_pass]
  ├─ may_throw         ─▶ solve(call_graph, MayThrowTransfer)        [axle_sema_dataflow]  on_ran: flip bit
  ├─ ownership (check) ─▶ solve(cfg, OwnershipTransfer)              [axle_sema_dataflow]
  ├─ definite_assign   ─▶ solve(cfg, AssignTransfer)                [axle_sema_dataflow]
  ├─ double_await · returns_owned_string · subclass_closure · closeable ─▶ solve(…)
  └─ (analyses non-flow : termination, purity, … restent de simples walks)   ← PAS de sur-abstraction

  ◆ axle_sema fournit : le graphe (CFG/CG construit depuis le HIR) + le treillis + le transfert.
  ◆ axle_sema_dataflow fournit : la boucle de point fixe + les métriques. ∅ HIR.
```

> **Mise en garde anti-sur-ingénierie** : toutes les analyses ne sont **pas** des points fixes.
> `termination`, `purity`, `main_signature`, etc. sont de simples walks en une passe — elles
> **restent** des walks, surtout pas forcées dans le moteur. Le moteur ne sert qu'aux ~7
> analyses réellement flow-sensitives / transitives. Sur-abstraire serait reproduire le défaut
> qu'on corrige.

---

## 7. Ce que `axle_sema_dataflow` ferme et ouvre

```
  FERME (dette supprimée)                          OUVRE (capacité nouvelle, sans feature)
  ─────────────────────────                        ──────────────────────────────────────
  ~7 boucles de point fixe maison ✗                ajouter une analyse flow-sensitive = écrire
  convergence/jonction recodées par analyse ✗        un treillis + un transfert (1 fichier lattices/)
  aucune métrique de convergence ✗                 métriques de convergence par analyse ✓
  bug de jonction = bug d'analyse silencieux ✗     moteur testé une fois, réutilisé partout ✓
```

---

## 8. Conclusion

`axle_sema_dataflow` est le pilier qui transforme « un sema bas niveau » d'idée en réalité
tractable : **non pas le sema entier** (qui porte l'identité d'Axle : *que signifie* l'ownership)
**mais son moteur de point fixe**, là où je vois ≥ 7 réimplémentations à la main aujourd'hui. Le
moteur connaît graphe / treillis / convergence / métriques ; `axle_sema` fournit le sens du
treillis. C'est le crate le plus précieux — et le plus risqué : migration une analyse à la fois,
treillis réutilisé verbatim, corpus `compile_fail` rouge au même code à chaque étape, le plus
subtil (ownership flow) en dernier. Et surtout : on n'y force que les ~7 analyses réellement
flow-sensitives, jamais les simples walks — sur-abstraire reproduirait le défaut qu'on corrige.
