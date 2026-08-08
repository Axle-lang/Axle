# `axle_sema_kernel` — moteurs sous-pilotés, moteurs incomplets

> Ledger de reprise. Branche `enrichssment`. Audit **lecture seule** :
> aucun fichier de `crates/`, `tools/`, `tests/` n'a été touché.
> Approfondissement de `.claude/roadmap/responsibility-audit.md` §P4.

---

## Périmètre & méthode

### Ce qui a été lu, ligne à ligne

Les 22 fichiers de `crates/2-sema/axle_sema_kernel/src/` (~9 500 lignes dont
~3 700 de production, le reste étant les modules de test), plus le `README.md` du
crate et son `Cargo.toml`. Chemins absolus :

```
axle\crates\2-sema\axle_sema_kernel\src\
  lib.rs                       79   (prod 79)
  pass.rs                     381   (prod 148)
  scope.rs                    306   (prod 155)
  bounds.rs                   352   (prod 350)
  bounds/tests.rs            1102   (100 % test)
  graph/mod.rs                 15
  graph/cfg.rs                243   (prod 145)
  graph/structured.rs         414   (prod 230)
  graph/dominators.rs         465   (prod 208)
  dataflow/mod.rs             845   (prod 240)
  dataflow/lattice.rs         692   (prod 331)
  dataflow/forward.rs         451   (prod 316)
  dataflow/gfp.rs             260   (prod  86)
  dataflow/loop_invariant.rs  327   (prod 148)
  interval/mod.rs             939   (prod 288)
  interval/transfers.rs       329   (prod 329, pas de module de test)
  relational/mod.rs           217   (prod 215)
  relational/keys.rs          247   (prod 132)
  relational/zone.rs          718   (prod 359)
  relational/summary.rs       340   (prod 121)
  relational/interproc.rs     159   (prod  57)
  relational/tests.rs         646   (100 % test)
```

### Comment `axle_sema` pilote le kernel — mesure

58 fichiers de `axle_sema/src` référencent le kernel. Le comptage d'occurrences
par symbole exporté donne la photographie du **sous-pilotage** :

| Symbole kernel | Usages dans `axle_sema` |
|---|---|
| `verdict`, `propagate`, `discharge` | 59 / 45 / 44 |
| `Lifted`, `ScopeStack`, `Schedule` | 32 / 28 / 21 |
| `widen_thresholds`, `MapLattice` | 13 / 11 |
| `DomTree`, `intersect`, `meet_all`, `BlockId` | 9 / 8 / 8 / 7 |
| `close_over`, `iterate_to_fixpoint`, `back_edge_targets` | 5 / 5 / 5 |
| `shifted_edges`, `scale_bound`, `meet_pinned`, `forward_dataflow_widened`, `in_state_from`, `EdgeKind`, `Obligation`, `assume_verify_loop_invariants`, `dominators` | 2–4 |
| `eliminate_key`, `grow_fixpoint`, `lower_edges`, `nodes_on_cycle`, `refine_greatest_fixpoint`, `widen_pinned` | 2 |
| **`StructuredCfg`** | **0** |
| **`KeyIntern`** | **0** |
| **`pin_pairs`** | **0** (utilisé seulement *via* `meet_pinned`) |
| **`solve_interprocedural`** | **0** |
| **`forward_dataflow_converged`** | **0** |
| **`instantiate_into`** | **0** |

Cinq moteurs publics du kernel — dont deux (`StructuredCfg`, `KeyIntern`) écrits
précisément pour supprimer une duplication côté sema — **ne sont appelés par
personne**. Ils sont exercés uniquement par leurs propres tests. C'est la
définition opérationnelle du sous-pilotage.

### Thèse d'entrée, confirmée

Le kernel est un **moteur sain, testé, documenté au-delà de la moyenne du
dépôt** — le niveau des invariants écrits dans les `//!` et la présence de tests
de propriété par oracle brute-force (dominance, GFP, `query_diff`, `discharge`)
le placent au-dessus de tout le reste de `crates/`.

Mais il est **incomplet en trois points structurels** :

1. **Le contrat d'entrée du graphe n'est pas tenu par le constructeur.**
   `CfgGraph::push` accepte n'importe quel index de prédécesseur sans le
   valider, alors que trois moteurs kernel (`forward_dataflow_converged`,
   `forward_dataflow_widened`, `DomTree::from_preds`) indexent ces prédécesseurs
   **sans garde**. Le crate se dit « infaillible par construction » (`cfg.rs:26`)
   et l'est pour `add_edge` mais pas pour `push`.
2. **Deux erreurs sont silencieusement avalées** dans le seul moteur qui aurait
   dû les faire remonter (`StructuredCfg::jump` / `close_loop`), et l'effet du
   drop est *anti-conservateur* : une arête de retour perdue rend une boucle
   indistinguable d'un code droit.
3. **Le kernel offre l'algèbre mais pas les assembleurs.** Sema construit quatre
   fois à la main le même walk `HIR structuré → CfgGraph` (avec des commentaires
   qui demandent de « garder les quatre en phase »), trois preuves de
   non-négativité arithmétiquement différentes, deux fixpoints faits main, et
   une seconde fonction `meet_all` homonyme de celle du kernel.

Chaque affirmation ci-dessous porte son `fichier:ligne`.

---

## Cartographie du kernel (API par API, cas dégénérés)

Légende de la colonne **Verdict** :

- ✅ traité **et** testé
- ⚠️ traité mais non testé (ou testé indirectement)
- ❌ non traité — comportement faux, panique, ou silence
- 📄 traité par contrat écrit seulement (le kernel délègue au caller)

---

### `lib.rs` — surface publique

7 modules `pub` (`bounds`, `dataflow`, `graph`, `interval`, `pass`,
`relational`, `scope`), `#![forbid(unsafe_code)]` (`lib.rs:69`), et un seul
re-export racine : `Lattice`, `MapLattice` (`lib.rs:79`).

**Observation.** `Lifted` n'est pas re-exporté à la racine alors qu'il est le
type le plus utilisé du module `lattice` côté sema (32 occurrences). Asymétrie
mineure de surface (P2).

---

### `pass.rs` — l'ordonnanceur de passes

| API | Rôle | Entrée / sortie | Cas dégénérés | Verdict |
|---|---|---|---|---|
| `PassEntry<U,S,C>` (`:31`) | une passe : `label`, `requires`, `gate`, `run`, `on_ran` | — | `run`/`gate`/`on_ran` sont des `fn` pointers, pas des closures : aucune capture possible | ✅ |
| `always<C>` (`:45`), `no_hook<U>` (`:50`) | gate/hook neutres | — | — | ✅ |
| `Schedule::try_new` (`:109`) | **seul** constructeur ; valide l'ordre | `Vec<PassEntry>` → `Result<Self, OrderError>` | table vide ✅ (`:197`) ; `requires` déclaré plus tard ✅ (`:216`) ; `requires` inexistant ✅ (`:243`) ; auto-`requires` ✅ (`:263`) ; cycle mutuel ✅ (`:283`) ; label dupliqué ✅ (`:312`) | ✅ |
| `Schedule::run` (`:132`) | exécute dans l'ordre déclaré, timing niveau 2 | `&mut U`, `&mut S`, `&C`, `Option<&Profiler>` | gate `false` ⇒ ni `run` ni `on_ran` ✅ (`:336`) ; un échantillon de profil par passe exécutée ✅ (`:358`) | ✅ |
| `Schedule::labels` (`:144`) | ordre d'exécution, pour épingler la séquence | — | ✅ (`:210`) | ✅ |
| `OrderError` (`:66`) + `Display` (`:84`) | 2 variantes, message nommant les labels | — | ✅ (`:371`) | ✅ |

**Trous.**

- **P2 — la vérification `requires` est *positionnelle*, pas transitive.** Un
  `requires` est satisfait dès que le label apparaît *plus tôt dans le
  vecteur*, quel que soit son `gate`. Une passe A gatée sur `opts.x` et une
  passe B qui `requires: &["A"]` mais gatée sur rien : dans une configuration
  où `x = false`, B tourne sans que A ait tourné, et `try_new` a dit OK. Le
  LSP (`for_lsp()`, qui coupe `inline_trivial`) est exactement ce profil.
  **Non traité, non testé.**
- **P2 — pas de compteur d'exécution ni d'API « cette passe a-t-elle
  tourné ? ».** Le hook `on_ran` existe pour retourner un bit sur `U`, donc
  chaque consommateur réimplémente le bit. `assert_analyses_ran` côté sema
  vérifie ces bits ; le kernel pourrait les fournir.
- **P2 — pas de `Schedule::run` faillible.** `run: fn(&mut U, &mut S)` ne peut
  pas échouer ; un `bail` de passe passe forcément par le sink `S`. Contrat
  acceptable, à écrire explicitement.

---

### `scope.rs` — la pile de portées

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `ScopeStack::new` / `default` (`:42`,`:35`) | pile non vide, une frame racine | ✅ (`:161`,`:167`) | ✅ |
| `push` (`:50`) / `pop` (`:56`) | frame imbriquée ; **la racine ne se dépop jamais** | `pop` déséquilibré ⇒ reste à la racine ✅ (`:223`) | ✅ |
| `insert` (`:64`) | lie dans la frame interne | `frames` non vide par construction, `if let Some` défensif (`:66`) | ✅ |
| `get<Q>` (`:76`) / `get_mut` (`:88`) | recherche interne → externe (shadowing) | absent ⇒ `None` ✅ (`:251`) ; sonde empruntée `&str` sur `K = String` ✅ (`:281`) | ✅ |
| `contains` (`:97`) / `top_contains<Q>` (`:136`) | présence toutes frames / frame de tête | ✅ (`:257`) | ✅ |
| `remove_all` (`:106`) | efface dans **toutes** les frames | clé absente ⇒ no-op ✅ (`:231`) ; efface une liaison externe depuis une frame interne ✅ (`:210`) | ✅ |
| `retain` (`:124`) | efface par prédicat `(K,V)` sur toutes les frames | ✅ (`:292`) | ✅ |
| `depth` (`:114`), `iter` (`:151`) | profondeur ; itération interne→externe | `iter` yield la liaison masquante avant la masquée ✅ (`:269`) | ✅ |

**Trous.**

- **P2 — `get_mut` n'est pas `Borrow`-générique** alors que `get` et
  `top_contains` le sont (`:88` contre `:76` / `:136`). Asymétrie de surface :
  un consommateur `ScopeStack<String, _>` doit allouer pour muter.
- **P2 — pas de `push_scoped` RAII.** L'appariement `push`/`pop` est laissé au
  walker ; c'est exactement la discipline qu'un moteur doit rendre
  impossible à casser. Un garde `ScopeGuard<'_, K, V>` (Drop = `pop`) tiendrait
  l'invariant à la place du consommateur.
- **P2 — `iter` peut yield deux fois la même clé** (la masquante et la
  masquée). Documenté (`:151`) et testé (`:269`), mais aucun `iter_visible()`
  qui déduplique n'existe ; tout consommateur qui veut « l'environnement
  effectif » le réécrira.
- **Non-trou.** `frames` ne peut jamais être vide : `new` seed une racine, `pop`
  garde `len > 1`. Aucune indexation nue. Aucun panic possible.

**28 usages côté sema** (`hir_builder/scope.rs`, `type_scope.rs`,
`null_scope.rs`, `bounds/scope.rs`) : le moteur le mieux piloté du kernel.

---

### `graph/cfg.rs` — l'accumulateur de prédécesseurs

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `CfgGraph::new` / `default` (`:58`,`:51`) | graphe vide | `node_count == 0`, `preds` vide ✅ (`:151`) | ✅ |
| `node_count` (`:67`) | nombre de nœuds | — | ✅ |
| **`push(payload, entry_preds)` (`:73`)** | ajoute un nœud avec ses in-arêtes | **`entry_preds` n'est PAS validé** — un index hors borne est copié tel quel | **❌ P0-1** |
| `add_edge(from, node)` (`:88`) | arête supplémentaire (arête de retour) | `node` hors borne ⇒ `Err(EdgeNodeOutOfRange)`, graphe inchangé ✅ (`:193`) ; **`from` n'est pas validé** | ⚠️ |
| `preds` (`:103`) | vue prédécesseurs | ✅ | ✅ |
| `succ` (`:113`) | transposée matérialisée ; **filtre `from < n`** (`:119`) | graphe vide ⇒ vide ✅ (`:228`) ; doublons conservés ✅ (`:234`) | ✅ |
| `nodes` / `nodes_mut` (`:127`,`:136`) | payloads, alignés par index ; `nodes_mut` ne peut pas grossir | ✅ (`:158`) | ✅ |
| `into_parts` (`:141`) | consomme en `(preds, payloads)` | ✅ (`:180`) | ✅ |
| `CfgError` (`:29`) + `Display` (`:39`) | 1 variante | jamais testé en `Display` | ⚠️ |

**Le trou central du crate.** Le module se dit explicitement infaillible :

> « Returned rather than panicked: the kernel is infallible, so a caller bug (an
> edge to a not-yet-pushed node) surfaces as a value the caller handles, never a
> process abort. » — `cfg.rs:25-28`

C'est vrai pour `add_edge` (`node`) et **faux pour tout le reste** :

- `push` copie `entry_preds` sans regarder (`cfg.rs:75` : `self.preds.push(entry_preds.to_vec())`);
- `add_edge` ne valide que `node`, jamais `from` (`cfg.rs:88-99`);
- `succ()` masque le problème en filtrant `from < n` (`cfg.rs:119`), ce qui rend
  le bug **invisible** par cette voie — mais `preds()` ne filtre rien et c'est
  `preds()` que consomment les trois moteurs suivants.

La docstring de `dominators.rs:25-27` déclare pourtant le contrat comme *acquis* :

> « Predecessor ids must be `< preds.len()` (the `CfgGraph` contract), so no query
> can index out of range. »

Ce contrat n'est tenu par **aucun** constructeur. Voir §Audit de sûreté P0-1.

---

### `graph/structured.rs` — la discipline de lowering structuré

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `LoopFrame` (`:47`), `Jump` (`:57`), `NoEnclosingLoop` (`:68`) | les types de la pile de boucles | — | ✅ |
| `StructuredCfg::new`/`default` (`:92`,`:85`) | builder vide | — | ✅ |
| `push` (`:102`) / `add_edge` (`:110`) | délégations à `CfgGraph` | hérite de P0-1 | ❌ |
| `open_loop(header, exit_join)` (`:120`) | ouvre une frame ; **les deux ids sont séparés exprès** (le `break` doit contourner l'assomption `¬c`) | **ni `header` ni `exit_join` n'est validé contre `node_count`** | **❌ P0-7** |
| `close_frame` (`:129`) | dépile ; `None` hors boucle | hors boucle ⇒ `None` ✅ (`:317`) | ✅ |
| `innermost_loop` (`:134`) / `loop_depth` (`:139`) | lecture de la pile | ✅ (`:317`) | ✅ |
| **`jump(jump, frontier)` (`:150`)** | câble la frontière vers header/exit_join | hors boucle ⇒ `Err(NoEnclosingLoop)`, graphe intact ✅ (`:296`) ; frontière vide ⇒ `Ok(vec![])` ✅ (`:384`) ; **`add_edge` en échec ⇒ `let _ =` silencieux (`:161`)** | **❌ P0-7** |
| **`close_loop(header, body_exits)` (`:173`)** | câble l'arête de retour | `body_exits` vide ⇒ pas d'arête, header non-widening ✅ (`:394`) ; **`add_edge` en échec ⇒ `let _ =` silencieux (`:175`)** | **❌ P0-7** |
| `record_exit` (`:182`) / `record_exits` (`:190`) / `exits` (`:198`) | ensemble des nœuds terminaux, dédupliqué, ordre de première vue | ✅ (`:371`) ; **dédup en `Vec::contains` ⇒ O(n²)** | ⚠️ P2 |
| `preds` / `nodes` / `nodes_mut` / `node_count` / `graph` (`:203`–`:226`) | accesseurs | ✅ (`:403`) | ✅ |

**Trous.**

- **P0-7** — `jump` (`:161`) et `close_loop` (`:175`) écrivent
  `let _ = self.graph.add_edge(...)`. Le commentaire justificatif (`:159-160`)
  dit « `target` came from a `push`, so it is in range by construction » — mais
  **rien dans `open_loop` ne l'exige ni ne le vérifie**. La conséquence n'est pas
  symétrique : une arête perdue *retire* une contrainte de merge. Dans une
  must-analysis, moins de merges = plus de faits « prouvés ». Une arête de retour
  perdue transforme une boucle en code droit : l'invariant de boucle est vérifié
  sur une seule itération, `back_edge_targets` ne voit plus le header, le
  widening ne se déclenche plus, et `discharge` élide un check dont la borne
  n'est pas tenue à la deuxième itération. C'est le chemin le plus court entre
  un bug d'appelant et un OOB.
- **P1 — `record_exit` (`:183`) est en `Vec::contains`.** O(n²) sur le nombre de
  sorties. Un corps avec beaucoup de `return` (générés, par exemple, par une
  passe de lowering) le paie quadratiquement.
- **P1 — aucun consommateur.** `StructuredCfg` = **0 usage** dans `axle_sema`
  (mesure §Périmètre), alors que 4 sites y réimplémentent sa discipline
  (§Moteurs manquants M1).
- **P2 — `close_frame` n'est pas apparié structurellement à `open_loop`.**
  Rien n'empêche d'oublier un `close_frame` ; la pile fuit et le `break` suivant
  cible la mauvaise boucle. Même remarque que `ScopeStack` : c'est un candidat
  RAII.

---

### `graph/dominators.rs` — l'arbre de dominance

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `BlockId(pub u32)` (`:33`) | newtype d'index dense (CONV-016) | champ `pub`, donc fabricable hors borne — mais toutes les lectures sont `.get()` | ✅ |
| **`DomTree::from_preds(preds, entry)` (`:60`)** | Cooper–Harvey–Kennedy sur RPO | graphe vide ⇒ inerte ✅ (`:294`) ; `entry >= n` ⇒ inerte ✅ (`:63`) ; bloc non atteignable ⇒ `idom = None`, `reachable = false` ✅ (`:275`) ; irréductible (2 entrées) ✅ (`:301`) ; arêtes de retour imbriquées, convergence multi-tours ✅ (`:331`) ; chaîne de 5000 blocs, DFS itératif ✅ (`:355`) ; **prédécesseur hors borne ⇒ `idom[p]` panique (`:93`)** | **❌ P0-4** |
| `idom` (`:123`) | `.get().flatten()` — sûr hors borne | ✅ | ✅ |
| `reachable` (`:128`) | `.get().unwrap_or(false)` — sûr | ✅ | ✅ |
| `dominates(a,b)` (`:135`) | remontée de la chaîne idom | réflexif ✅ ; `b` non atteignable ⇒ dominé par lui seul ✅ ; **terminaison** : la chaîne monte strictement et finit à l'entrée (`idom = None`) | ✅ |
| `invert` (`:154`) | transposée ; **filtre `p < n`** (`:157`) | ✅ | ✅ |
| `postorder_from` (`:169`) | DFS **itératif** (pas de récursion) | ✅ (`:355`, N = 5000) | ✅ |
| `intersect` (`:197`) | remontée des deux doigts CHK | terminaison argumentée (`:195-196`) ; les deux doigts sont atteignables donc `idom` défini | ⚠️ (correct mais non testé isolément) |

**Qualité remarquable.** Deux tests de propriété par oracle indépendant
« supprimer un nœud déconnecte-t-il la cible ? » sur **tous** les digraphes à 3
puis 4 nœuds (`:456`, `:461`) — soit 2⁹ + 2¹⁶ graphes. C'est le standard que le
reste du kernel devrait atteindre.

**Le trou.** `invert` filtre `p < n` (`:157`) mais la boucle de point fixe ne
filtre pas : `for &p in &preds[b] { if idom[p] == UNDEF { continue; } }`
(`dominators.rs:92-93`). `idom` a exactement `n` éléments ; `p >= n` ⇒ **panic
d'indexation**. Le filtre dans `invert` masque la moitié du problème et rend le
bug non-déterministe selon le contenu du graphe (si le nœud hors borne n'est
jamais atteint par le RPO, aucune panique ; sinon, panique). Voir P0-4.

---

### `dataflow/mod.rs` — les moteurs de point fixe (famille ensembliste)

| API | Rôle | Complexité | Cas dégénérés | Verdict |
|---|---|---|---|---|
| `grow_fixpoint(candidates, admits)` (`:72`) | plus petit point fixe d'un prédicat d'appartenance | `O(n²)` appels d'`admits` (n tours × n candidats) | candidats vides ✅ (`:246`) ; `admits` toujours faux ✅ (`:252`) ; chaîne transitive ✅ (`:264`) ; **prédicat non monotone : termine quand même** ✅ (`:305`) ; ordre-indépendance sous monotonie ✅ (`:321`, `:778`) | ✅ |
| `propagate(seeds, successors)` (`:111`) | atteignabilité par worklist | `O(V + E)` | pas de graine ⇒ `successors` jamais appelé ✅ (`:351`) ; cycle ✅ (`:293`) ; retour vers une graine ✅ (`:376`) ; **ids inventés hors univers : acceptés verbatim** ✅ (`:362`, documenté `:105-110`) ; propriété contre BFS sur tous les digraphes à 3 nœuds ✅ (`:768`) | 📄 |
| `nodes_on_cycle(succ)` (`:155`) | nœuds sur un cycle dirigé | **`O(V·(V+E))`** — un DFS par nœud (documenté `:152-154`) | auto-boucle ✅ (`:388`) ; 3-cycle ✅ (`:395`) ; chaîne acyclique ✅ (`:402`) ; graphe mixte ✅ (`:409`) ; graphe vide ✅ (`:417`) ; propriété contre oracle d'atteignabilité ✅ (`:755`) ; **arête hors borne ⇒ `succ[n]` panique (`:165`,`:172`)** | **❌ P0-5** |
| `Fixpoint<S>` (`:183`) | `state` / `iterations` / `converged` | — | ✅ |
| `iterate_to_fixpoint(init, max_iters, step)` (`:216`) | point fixe borné sur un treillis quelconque | `max_iters` tours | `max_iters == 0` ⇒ 0 tour, état initial, `converged = false` ✅ (`:485`) ; plafond atteint ⇒ dernier élargissement ✅ (`:434`) ; pas idempotent ⇒ 1 tour ✅ (`:445`) ; égalité de valeur entière ✅ (`:465`) | ✅ |

**Trous.**

- **P0-5** — `reaches_self` (`dataflow/mod.rs:164-176`) indexe `succ[start]`
  (`:165`) et `succ[n]` (`:172`) nus. Le contrat est écrit (`:146-150`) mais rien
  ne l'applique : c'est le seul moteur du crate qui documente une précondition
  d'indexation *sans* la traiter par `.get()`.
- **P1 — `propagate` peut ne pas terminer.** L'ensemble grossit sans borne
  supérieure ; un `successors` qui produit indéfiniment de nouveaux ids (ce que
  le contrat autorise explicitement, `:105-110`, et que le test `:362` confirme)
  boucle. Le kernel n'offre **aucune** variante bornée. Aucun consommateur actuel
  n'est concerné (les 45 usages sema bornent tous via un `map.get`), mais un
  moteur infaillible ne s'appuie pas sur la discipline de l'appelant.
- **P1 — `grow_fixpoint` n'a pas de plafond de tours** contrairement à
  `iterate_to_fixpoint`. La terminaison est structurelle (ensemble append-only
  borné par `candidates`), donc pas de boucle infinie — mais le coût est `O(n²)`
  appels d'`admits`, et `admits` côté sema (`termination/mod.rs`,
  `returns_owned_string.rs`) fait un walk HIR. Le coût réel est `O(n² · |body|)`.
  Aucune API worklist (l'équivalent de `propagate` avec prédicat) n'existe.
- **P2 — `nodes_on_cycle` en `O(V·(V+E))`.** Une décomposition en composantes
  fortement connexes (Tarjan itératif) donne `O(V+E)`, et fournirait *en plus*
  les SCC — ce dont un moteur de résumé interprocédural a besoin (§M7).

---

### `dataflow/forward.rs` — le solveur de flot avant

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `EdgeKind` (`:28`) + `admits` (`:39`) | `All` / `Back` (`pred >= node`) / `Entry` (`pred < node`) | auto-boucle = arête de retour ✅ (`:399`) | ✅ |
| `meet_all(states)` (`:51`) | `fold(S::bottom(), join)` | slice vide ⇒ `S::bottom()` ✅ (`:338`) ; **faux pour un `S` dont `bottom()` n'est pas ⊥** (cf. `MapLattice`, §P1-6) | ⚠️ |
| `in_state` (`:58`) / `in_state_from` (`:77`) | état entrant, sélection d'arêtes | `All` + aucun préd ⇒ `entry` ✅ (`:355`) ; `Entry` vide ⇒ `entry` ✅ (`:432`) ; **`Back` vide ⇒ ⊥ et jamais `entry`** ✅ (`:414`) — la propriété qui fait qu'une preuve co-inductive est une preuve ; **préd hors borne ⇒ ignoré, pas de panique** ✅ (`:444`, via `.get(p)` `:89`) | ✅ |
| `forward_dataflow` (`:134`) | Jacobi sur `iterate_to_fixpoint` | chaîne linéaire ✅ (`:508`) ; diamant ✅ (`:516`) ; arête de retour ✅ (`:538`) ; plafond atteint ⇒ dernier tour complet ✅ (`:559`) ; graphe vide ✅ (`:710`) ; plusieurs nœuds sans préd ⇒ tous seedés `entry` ✅ (`:701`) ; **préd hors borne ⇒ `cur[p]` panique (`:176`)** | **❌ P0-2** |
| `forward_dataflow_converged` (`:155`) | idem + drapeau `converged` | ✅ (`:580`) ; **0 usage sema** | ❌ (sous-piloté) |
| `back_edge_targets(preds)` (`:192`) | `∃p ≥ node` — dérivé, jamais deviné | ✅ (`:604`) | ✅ |
| `forward_dataflow_widened` (`:245`) | Gauss–Seidel + widening différé | converge sur un compteur non borné ✅ (`:626`) ; identique au solve simple quand rien ne se relâche ✅ (`:669`) ; **préd hors borne ⇒ `state[p]` panique (`:289`)** | **❌ P0-3** |

**Incohérence de garde, à l'intérieur du même fichier.** `in_state_from`
utilise `out.get(p)` (`:89`) et documente précisément pourquoi
(« A predecessor with no out-state recorded contributes nothing rather than
panicking », `:74-76`). Les deux solveurs du même fichier font `cur[p].clone()`
(`:176`) et `state[p].clone()` (`:289`). La *même* entrée malformée est
absorbée par une fonction et fait planter le compilateur par les deux autres.

**Trou de conception (P1).** `forward_dataflow_widened` prend **9 paramètres**
(`#[allow(clippy::too_many_arguments)]`, `:244`). C'est un `XxxPlan` /
`XxxSpec` manquant (CONV-014) : `preds`, `entry`, `init`, `widen_at`,
`widen_delay`, `meet`, `widen`, `transfer`, `max_iters`. Le risque d'inversion
est réel entre `entry` et `init` (même type `S`) et entre `widen_delay` et
`max_iters` (deux `u32` adjacents dans un ordre non évident).

---

### `dataflow/lattice.rs` — l'interface de treillis

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `trait Lattice` (`:39`) | `bottom` / `top` / `join` / `le` / `widen` (défaut = `join`) | borne `Clone + PartialEq` seulement ; non object-safe (assumé, `:36-38`) | ✅ |
| `impl Lattice for Interval` (`:67`) | ré-expose l'algèbre inhérente | grille exhaustive : les ops du trait == les ops inhérentes ✅ (`:368`) ; `widen ⊒ join` ✅ (`:379`) | ✅ |
| `MapLattice<K,V>` (`:115`) | environnement `K → V`, **absent = ⊤**, ⊤ jamais stocké | `set(⊤)` supprime ✅ (`:449`) ; `get` absent = ⊤ ✅ (`:459`) ; `join` = intersection ✅ (`:465`) ; paire joignant à ⊤ droppée ✅ (`:481`) ; `widen` vers ⊤ droppé ✅ (`:494`) ; clé absente du vieux non reportée ✅ (`:508`) ; propriétés : borne sup + canonicité + monotonie + terminaison en ≤6 pas ✅ (`:518`–`:588`) | ✅ |
| **`MapLattice::bottom()` (`:224`)** | **renvoie ⊤** (la carte vide) | documenté (`:216-223`) : « This domain has **no representable ⊥** » | **❌ P1-6** |
| `Lifted<L>` (`:265`) | le ⊥-lift de l'atteignabilité | `Unreached` est l'**identité** du join ✅ (`:624`) ; commutatif/associatif/majorant ✅ (`:632`) ; `Unreached ≠ Facts(⊥)` et `Unreached ⊑ Facts(⊥)` ✅ (`:650`) ; `widen` sur-approxime, première atteinte prend la valeur ✅ (`:666`) ; `bottom`/`top`/accesseurs ✅ (`:683`) | ✅ |

**Le piège P1-6, en détail.** `MapLattice::bottom()` renvoie la carte vide,
c'est-à-dire ⊤. La conséquence directe :

```
meet_all::<MapLattice<K,V>>(&[a])                    // forward.rs:52
  = MapLattice::bottom().join(&a)
  = ⊤.join(&a)
  = { k | k ∈ ⊤.map ∩ a.map }                        // lattice.rs:166-174
  = ∅                                                 // ⊤.map est vide
  = ⊤
```

Donc `meet_all` d'un singleton `MapLattice` **perd toutes les contraintes**.
Idem pour `in_state` / `in_state_from` génériques appelés avec un `Dbc` nu.

Aujourd'hui c'est inoffensif : `axle_sema` n'appelle jamais ces moteurs sur un
`Dbc` nu, toujours sur `Lifted<Dbc>` (`relational/flow.rs:63`,
`whole_program.rs:176/188/199`), et `Lifted::bottom() = Unreached` est un vrai ⊥
qui est l'identité du join. Le lift *sauve* le moteur. Mais :

- la signature `meet_all<S: Lattice>` accepte le `Dbc` nu et compile ;
- la docstring de `meet_all` (`forward.rs:49-53`) affirme « `Lattice::bottom`,
  **which is its identity** » — ce qui est **faux** pour `MapLattice` ;
- aucun test ne pose la question `meet_all(&[a]) == a`.

`MapLattice` ne satisfait pas le contrat du trait qu'il implémente. Soit le
trait sépare `bottom()` (obligatoire, = identité du join) d'une famille sans ⊥,
soit `MapLattice` ne doit pas implémenter `Lattice` directement et seul
`Lifted<MapLattice<..>>` le doit. La deuxième option est celle que l'usage réel
a déjà choisie sans que le type l'exprime.

---

### `interval/mod.rs` + `interval/transfers.rs` — le domaine d'intervalles

**Cœur (`mod.rs`).**

| API | Cas dégénérés | Verdict |
|---|---|---|
| `NEG_INF`/`POS_INF` = `i128::MIN`/`MAX` (`:20`,`:22`) | sentinelles ; `NEG_INF.abs()` déborderait ⇒ `abs_sat` court-circuite (`:254`) ✅ (`:494`) | ✅ |
| `top`/`empty`/`constant`/`range`/`nonneg_upto` (`:38`–`:66`) | `range(lo>hi)` ⇒ `Empty` ✅ ; `nonneg_upto(-1)` ⇒ `Empty` ✅ (`:540`) | ✅ |
| `is_empty`/`is_nonneg`/`is_positive`/`excludes_zero`/`excludes_neg_one`/`fits_index` (`:71`–`:116`) | **⊥ est vacuously vrai partout** — cohérent, mais c'est la lecture que `bounds.rs` refuse ; ✅ (`:352`,`:305`) | ✅ |
| `le`/`join`/`meet` (`:119`,`:130`,`:143`) | ⊥ absorbant/neutre ✅ (`:456`) ; meet disjoint ⇒ ⊥ ✅ (`:376`) ; propriétés sur grille exhaustive ✅ (`:695`) | ✅ |
| `widen` (`:156`) | borne mobile ⇒ ∓∞ ✅ (`:384`) ; borne stable préservée ✅ (`:392`) ; `widen ⊒ join` + chaîne stabilisée en ≤4 pas sur toute la grille ✅ (`:712`) | ✅ |
| `widen_thresholds` (`:179`) | échelle vide == `widen` ✅ (`:422`) ; pas de seuil couvrant ⇒ ∓∞ ✅ (`:415`) ; snap sur le landmark de modulo ✅ (`:404`) ; échelle non triée acceptée | ✅ |
| `sat_add`/`sat_sub`/`sat_neg`/`sat_mul` (`:210`–`:243`) | `−∞ + +∞` indéterminé ⇒ `−∞` (sur-approx) ✅ (`:516`) ; `0·∞ = 0` ✅ (`:505`) ; `sat_neg(i128::MIN)` ⇒ `+∞` (pas de wrap) ✅ (`:494`) | ✅ |
| `mag_bound`/`abs_sat`/`sat_shr`/`all_ones_cover` (`:248`–`:285`) | shift saturé à 127 ✅ ; `all_ones_cover` ⇒ `+∞` au-delà du bit 127 ⚠️ (non testé directement) | ⚠️ |

**Transferts (`transfers.rs`).**

| API | Cas dégénérés | Verdict |
|---|---|---|
| `narrow` (`:18`) | ne réélargit jamais un point fini ✅ (`:750`) ; `⊒ meet` et `⊑ self` sur toute la grille ✅ (`:891`) | ✅ |
| `narrow_lt/le/gt/ge/eq/ne` (`:34`–`:102`) | `ne` ne pèle qu'un singleton en bordure ✅ (`:790`) ; propriété de solidité (aucun témoin perdu) sur toute la grille ✅ (`:881`) | ✅ |
| `add`/`sub`/`neg`/`mul` (`:108`–`:145`) | solidité + monotonie sur grille ✅ (`:641`,`:695`) | ✅ |
| `and_mask` (`:151`) | masque négatif ⇒ ⊤ ✅ (`:300`) | ✅ |
| `rem_const` (`:165`) | `c == 0` ⇒ ⊤ ✅ (`:535`) ; **`c == ±∞`** ⇒ `[0,+∞)` ou ⊤ (`:176-182`) ⚠️ non testé ; dividende signé ⇒ symétrique ✅ (`:322`) | ⚠️ |
| `rem_by` (`:199`) | diviseur constant ⇒ défère ✅ (`:343`) ; dividende ≥ 0 ⇒ `[0,hi]` ✅ (`:327`) ; sinon ⊤ ✅ (`:337`) ; solidité (y≠0) ✅ (`:658`) | ✅ |
| `shl_const` (`:216`) | shift ≥ 127 ⇒ seul 0 reste 0 ✅ (`:524`) | ✅ |
| `div` (`:239`) | table de signes 4 cas ✅ (`:809`) ; solidité (y≠0) ✅ (`:908`) | ✅ |
| `shr` (`:265`) | plancher vers −∞ ✅ (`:828`) ; solidité ✅ (`:908`) | ✅ |
| `bitor_mask` (`:277`) / `bitxor` (`:297`) | bit de signe ⇒ ⊤ ✅ (`:836`,`:844`) ; solidité ✅ (`:929`) | ✅ |

**Le trou (P1-1).** `Interval::Range { lo, hi }` est un **variant public à
champs publics** (`mod.rs:33`), et l'invariant `lo <= hi` est purement
documentaire. Les tests du kernel construisent d'ailleurs des `Interval::Range`
directement (`lattice.rs:486`, `interval/mod.rs:561`). Un
`Interval::Range { lo: 5, hi: 3 }` fabriqué par un consommateur :

- `is_empty()` ⇒ `false` (alors qu'il ne dénote aucune valeur) ;
- `is_nonneg()` ⇒ `true` ; `fits_index(4)` ⇒ `true` (5 ≥ 0 et 3 < 4) ;
- `bounds::diff_ub` (`bounds.rs:313`) lit `hi = 3`, `lo = 5` et calcule
  `h - l = -2`, une borne **fausse et tighter que la réalité**.

Le module `bounds` a construit toute une argumentation (`bounds.rs:47-52`,
`:126-144`) pour refuser la lecture vacueuse de `Interval::Empty` — mais
`Interval::Empty` est la forme *normalisée* d'un croisement, atteinte par
`Interval::range`. La forme **non normalisée**, elle, passe au travers. Il y a
deux représentations du « rien » et une seule est gardée. Le constructeur
`range` est correct ; c'est l'existence d'un chemin qui le contourne qui est le
défaut.

---

### `relational/*` — le domaine des bornes de différence

**`relational/mod.rs`.**

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `DiffKey { hi, lo }` (`:54`) + `new` (`:63`) | clé de contrainte `hi − lo ≤ c` | champs `pub` ; `Ord` dérivé (déterminisme du `BTreeMap`) | ✅ |
| `MaxBound(pub i128)` + `impl Lattice` (`:79`,`:81`) | ⊤ = `POS_INF`, **⊥ = `NEG_INF`** ; join = max ; widen ⇒ ⊤ en un pas | ✅ (`tests.rs:16`,`:22`,`:27`) | ✅ |
| `Dbc = MapLattice<DiffKey, MaxBound>` (`:119`) | l'environnement épars | hérite du piège `bottom() = ⊤` (§P1-6) | ⚠️ |
| `query_diff(dbc, hi, lo, max_hops)` (`:137`) | plus court chemin borné en sauts | `hi == lo` ⇒ 0 ✅ (`tests.rs:79`) ; paire non connectée ⇒ `POS_INF` ✅ (`:68`) ; plafond de sauts ne fait que relever ✅ (`:85`,`:412`) ; **cycle négatif : termine** ✅ (`:434`) ; propriété contre brute-force sur tous les petits DAG ✅ (`:249`) | ⚠️ |
| `relax_from(dbc, lo, max_hops)` (`:168`) | **une** relaxation Bellman–Ford ⇒ toute la ligne | clé isolée ⇒ n'atteint qu'elle-même ✅ (`:623`) ; respecte le plafond ✅ (`:632`) ; identique aux requêtes par paire ✅ (`:546`) ; **écriture différée** (tampon `pending`) pour que « k tours = ≤ k arêtes » soit exact ✅ (documenté `:159-167`) | ✅ |
| `row_bound(row, hi)` (`:212`) | lecture de ligne ; **ne spécialise PAS `hi == lo`** (documenté `:209-211`) | ⚠️ non testé pour le cas cycle-négatif-sur-la-source | ⚠️ |

**`relational/keys.rs` — `KeyIntern<T>`.** Complet et propre : sentinelle
réservée en 0 ✅ (`:147`), interning idempotent en ordre de première vue ✅
(`:159`), **cap qui refuse au lieu d'évincer** ✅ (`:171`), cap 0 ⇒ la sentinelle
existe quand même ✅ (`:189`), `get` ne consomme pas de capacité ✅ (`:196`),
`term` round-trip et clé non mintée ⇒ `None` ✅ (`:203`), `keys_where` en ordre
croissant ✅ (`:212`), reproductibilité ✅ (`:229`). **Verdict : ✅ sur tous les
cas dégénérés — et 0 consommateur** (§M4).

**`relational/zone.rs` — les transferts.**

| API | Cas dégénérés | Verdict |
|---|---|---|
| `tighten` (`:45`) | ne desserre jamais ✅ (`tests.rs:138`) ; `tighten` vers ⊤ = no-op ✅ (`:461`) | ✅ |
| `tighten_all` (`:61`) | indépendant de l'ordre du lot ✅ (`:370`) ; lot vide = identité ✅ (`:396`) | ✅ |
| `forget_keys` (`:72`) | liste vide ⇒ retour immédiat ✅ (`:449`) ; ne fait que desserrer ✅ (`tests.rs:148`) ; **`keys.contains` en `Vec` ⇒ O(E·K)** | ⚠️ P2 |
| `eliminate_key` (`:103`) | préserve la borne transitive là où `forget` la perd ✅ (`tests.rs:184`) ; auto-arêtes exclues ✅ ; `x == y` sauté ✅ (`:121`) ; propriété sur tous les petits DAG ✅ (`tests.rs:205`) ; **coût `O(deg_in · deg_out)`, pas de garde d'explosion** | ⚠️ |
| `shifted_edges` (`:135`) | modélise `x := x + c` ✅ (`tests.rs:168`) ; **sature près du sommet, ne wrappe pas** ✅ (`:371`) ; delta négatif ✅ (`:399`) ; auto-boucle ignorée ✅ (`:384`) | ✅ |
| `lower_edges` (`:161`) | ne garde que le côté subtrahende ✅ (`:405`) ; auto-arête et clé absente ✅ (`:422`) | ✅ |
| **`scale_bound` (`:215`)** | refuse une base possiblement négative ✅ (`:455`) ; refuse une base sans plafond ✅ (`:468`) ; refuse un plafond trop haut pour le multiplicateur ✅ (`:483`) ; budget de sauts séparé ✅ (`:502`) ; **`k == 0` ⇒ division par zéro (`:230`) — `debug_assert!` compilé hors release** | **❌ P0-6** |
| `pin_pairs` (`:267`) | rectangle vide ⇒ identité ✅ (`:612`) ; ne fixe qu'une borne prouvée ≤ 0 ✅ (`:569`) ; ne change aucune réponse non plafonnée ✅ (`:590`) ; **0 usage direct côté sema** | ⚠️ |
| `meet_pinned` (`:302`) | < 2 états atteints ou rectangle vide ⇒ `meet_all` ✅ (`:654`) ; garde la relation que le meet nu perd ✅ (`:622`) ; entrée vide ⇒ `Unreached` ✅ (`:666`) | ✅ |
| `widen_pinned` (`:342`) | `pinned` vide == `widen` ✅ (`:701`) ; réaffirme l'arête que le widen jette ✅ (`:670`) ; `Unreached` reste `Unreached` ✅ | ✅ |

**`relational/summary.rs`.** `summarize` (`:34`) une relaxation par clé
d'interface ✅ (`:132`,`:150`) ; `rename` (`:56`) garde la borne la plus serrée
quand deux formels collapsent, drope une clé absente de la map ✅ (`:170`) ;
`tighten_into` (`:77`) ne desserre jamais ✅ (`:186`) ; `close_over` (`:92`) rend
une relation transitive accessible en un saut ✅ (`:241`) ; `instantiate_into`
(`:103`) ✅ (`:203`, **0 usage sema**) ; `intersect` (`:115`) entrée vide ⇒ ⊤ ✅
(`:327`), ne garde que le commun au plus lâche ✅ (`:298`).

**`relational/interproc.rs`.** `solve_interprocedural` (`:46`) : 0 procédure ⇒
vide ✅ (`:69`) ; propage une postcondition ✅ (`:75`) ; itère vraiment (appelant
avant appelé) ✅ (`:103`) ; **non-convergence ⇒ `None`, rejet sain** ✅ (`:122`) ;
cycle de récursion ✅ (`:141`). **0 usage sema** — le seul moteur
interprocédural du kernel est mort (§M7).

---

### `bounds.rs` — l'obligation de preuve

| API | Rôle | Cas dégénérés | Verdict |
|---|---|---|---|
| `Intervals = BTreeMap<u32, Interval>` (`:60`) | store par terme, absent = ⊤ | ✅ | ✅ |
| `Bound` (`:64`) / `Index` (`:80`) / `Obligation` (`:111`) / `Stores` (`:120`) / `Verdict` (`:157`) | la question posée une fois | ✅ | ✅ |
| `discharge` (`:188`) / `verdict` (`:194`) | `0 ≤ index < bound` | halves séparées ✅ (`tests.rs:1058`) ; composition intervalles×relationnel dans les deux sens ✅ (`:31`,`:73`) ; refus quand une moitié manque ✅ (`:53`,`:97`) ; offsets ± ✅ (`:186`,`:219`) ; index décalé (3 termes) ✅ (`:257`,`:285`,`:312`) ; **propriétés de solidité exhaustives** sur tous les stores à 2 arêtes ✅ (`:611`,`:674`,`:715`) ; monotonie en information ✅ (`:817`) ; plus de sauts ⇒ prouve plus ✅ (`:861`) | ✅ |
| `upper_holds` (`:208`) / `lower_holds` (`:244`) | les deux moitiés | argumentation wrap-safety écrite (`:224-243`) | ✅ |
| `index_ub` (`:256`) / `sum_ub` (`:283`) | split d'une somme à travers κ0 | un addend non borné ⇒ `POS_INF` ✅ (`:420`) ; annulation du shift ✅ (`:434`) ; min des deux splits ✅ (`:450`) ; oracle brute-force ✅ (`:492`) | ✅ |
| **`diff_ub` (`:306`)** | min des deux stores | `hi == lo` ⇒ 0 ✅ (`:387`) ; ni l'un ni l'autre ⇒ `POS_INF` ✅ (`:396`) ; **`Interval::Empty` ⇒ `POS_INF`, refus explicite de la lecture vacueuse** ✅ (`:311-312`, testé `:890`,`:999`,`:1023`) ; **mais la même lecture vacueuse est ACCEPTÉE côté relationnel** | **❌ P0-8** |
| `bound_of` (`:326`) | κ0 = `[0,0]`, clé non suivie = ⊤ | ✅ (`:405`) | ✅ |
| `add` (`:336`) / `sub` (`:347`) | `POS_INF` domine ; saturant sinon | ✅ (`:420`) | ✅ |

**L'asymétrie P0-8, en détail.** `diff_ub` (`bounds.rs:306-322`) fait :

```rust
let relational = query_diff(s.diffs, hi, lo, max_hops);       // :310
let from_intervals = match (bound_of(s, hi), bound_of(s, lo)) {
    (Interval::Empty, _) | (_, Interval::Empty) => POS_INF,   // :312  ← refus
    ...
};
relational.min(from_intervals)                                 // :321
```

Le côté intervalles refuse ⊥ explicitement, avec un paragraphe entier de
justification (`bounds.rs:47-52` et `:126-144`) : « Trading an optimisation worth
nothing against a silent unguarded write is not a trade ». Le côté relationnel
n'a **aucun** refus symétrique. Or le `Dbc` a exactement le même ⊥ :

- `MaxBound::bottom() = MaxBound(NEG_INF)` (`relational/mod.rs:83-85`) est
  **stockable** — `MapLattice::set` ne drope que `V::top()` (`lattice.rs:143`) ;
- un **cycle négatif** dans le graphe de contraintes fait descendre `dist` par
  saturation à chaque tour (`relational/mod.rs:185`), et le test qui existe
  (`tests.rs:434`) ne vérifie que la **terminaison**, pas ce que la réponse
  autorise en aval ;
- une réponse `relational` très négative (ou `NEG_INF`) rend
  `upper_holds` (`bounds.rs:213`) et `lower_holds` (`:251`) vrais pour
  **n'importe quelle** obligation nommant la clé. `discharge` ⇒ `true` ⇒ le check
  est élidé.

Pourquoi les tests de propriété ne l'attrapent pas : `prop_discharge_is_sound_*`
(`bounds/tests.rs:611`, `:674`, `:715`) quantifie sur les **valuations qui
satisfont le store**. Un store infaisable (cycle négatif) n'a aucune valuation,
donc l'assertion « aucune valuation permise ne met l'accès hors bornes » est
**vacuement vraie**. L'oracle est structurellement aveugle au cas exact que
`bounds.rs` a pris la peine de refuser du côté intervalles.

Aucun chemin actuel de `axle_sema` ne produit `MaxBound(NEG_INF)` (les seeds
viennent de `i64` bornés, `scale_bound` stocke `-c` fini, `eliminate_key` sature
depuis des valeurs finies). Le risque est donc **latent, pas actif** — mais c'est
précisément la définition d'un trou de moteur : la garde est absente, pas
inutile.

---

## Audit de sûreté (P0)

Récapitulatif priorisé. Chaque entrée : le fait, le fichier:ligne, la
conséquence, et le correctif minimal.

---

### P0-1 — `CfgGraph::push` n'applique pas le contrat que trois moteurs supposent acquis

**Fait.** `crates/2-sema/axle_sema_kernel/src/graph/cfg.rs:73-78`

```rust
pub fn push(&mut self, payload: N, entry_preds: &[usize]) -> usize {
    let id = self.nodes.len();
    self.preds.push(entry_preds.to_vec());   // aucune validation
    self.nodes.push(payload);
    id
}
```

`add_edge` valide `node` (`:89`) mais pas `from` (`:90`). `succ()` filtre
`from < n` (`:119`) — donc masque le problème sur *sa* voie et **uniquement**
sur celle-là. `preds()` (`:103`) rend le vecteur brut, et c'est `preds()` que
consomment `forward_dataflow*` et `DomTree::from_preds`.

**Contrat écrit ailleurs comme s'il était tenu.**
`graph/dominators.rs:25-27` : « Predecessor ids must be `< preds.len()` (the
`CfgGraph` contract), so no query can index out of range. »
`dataflow/mod.rs:146-150` : « Every index in `succ[n]` MUST be `< succ.len()`. »

**Conséquence.** Un builder sema qui fabrique un index (ou qui `push` un nœud
en référençant un id calculé plutôt que rendu par un `push` antérieur) fait
planter le compilateur — sans diagnostic, sans span, avec un message
d'indexation Rust. C'est un `panic` en production, ce que CONV-023 interdit.

**Correctif minimal.** `push` renvoie `Result<usize, CfgError>` et valide
`entry_preds` contre `self.nodes.len()` ; `add_edge` valide aussi `from`. Le
coût est une boucle sur une liste de 1 à 3 éléments par nœud. Voir §M1 pour la
version qui rend la question sans objet.

---

### P0-2 — `forward_dataflow_converged` panique sur un prédécesseur hors borne

**Fait.** `dataflow/forward.rs:176`

```rust
let pred_outs: Vec<S> = preds[node].iter().map(|&p| cur[p].clone()).collect();
```

`cur` a `preds.len()` éléments. `p >= preds.len()` ⇒ panic d'indexation.

**Incohérence interne.** Le même fichier documente et implémente la garde dans
`in_state_from` (`:89`, `out.get(p)`) avec la justification écrite
(`:74-76`). Deux fonctions du même module traitent la même entrée malformée de
deux façons opposées.

**Correctif.** `cur.get(p).cloned()` + `filter_map`, exactement comme `:89`.

---

### P0-3 — `forward_dataflow_widened` panique sur un prédécesseur hors borne

**Fait.** `dataflow/forward.rs:289`

```rust
let pred_outs: Vec<(usize, S)> =
    preds[node].iter().map(|&p| (p, state[p].clone())).collect();
```

Même défaut que P0-2, dans le solveur que la passe `relational` utilise
réellement (`hir_analyses/relational/flow.rs:293-317`). C'est donc le chemin
chaud du compilateur.

**Correctif.** Idem P0-2.

---

### P0-4 — `DomTree::from_preds` panique sur un prédécesseur hors borne

**Fait.** `graph/dominators.rs:92-93`

```rust
for &p in &preds[b] {
    if idom[p] == UNDEF {   // idom a exactement n éléments
        continue;
    }
```

`invert` (`:157`) filtre `p < n` ; la boucle de point fixe **ne filtre pas**.
Le résultat est non déterministe : si le nœud fautif n'est pas dans le RPO, rien
ne se passe ; s'il y est, panique.

**Correctif.** `idom.get(p).copied().unwrap_or(UNDEF)`, ou un pré-filtrage de
`preds` en tête de `from_preds` (à faire une fois, pas par tour de point fixe).

---

### P0-5 — `nodes_on_cycle` / `reaches_self` panique sur une arête hors borne

**Fait.** `dataflow/mod.rs:165` et `:172`

```rust
let mut stack: Vec<usize> = succ[start].clone();   // :165
...
stack.extend(succ[n].iter().copied());             // :172
```

`start` est borné par le `filter` de `nodes_on_cycle` (`:157`), mais `n` vient
du contenu de `succ` et n'est jamais vérifié.

**Correctif.** `succ.get(n).into_iter().flatten()`.

---

### P0-6 — `scale_bound` : division par zéro en release

**Fait.** `relational/zone.rs:224-230`

```rust
debug_assert!(k >= 1, "scale_bound: k must be >= 1, got {k}");   // :224
debug_assert!(c >= 0, "scale_bound: c must be >= 0, got {c}");   // :225
...
let headroom = (i64::MAX as i128 - c) / k;                        // :230
```

En build release, `debug_assert!` est compilé hors code. `k == 0` ⇒ **panic
`attempt to divide by zero`**. Le doc-comment `# Panics` (`:210-214`) annonce le
`debug_assert` mais pas la division.

**Statut d'exploitabilité.** Le seul appelant
(`hir_analyses/relational/consume.rs:113`) reçoit `k` de
`decompose::product_operand` → `scaled_term`, qui filtre `(k >= 1)`
(`decompose.rs:108`,`:113`). Non déclenchable **aujourd'hui**. Mais c'est le
motif exact que le CLAUDE.md documente comme payé par un vrai bug :
« tenu en phase par un `debug_assert!` — donc rien en release ».

**Correctif.** `scale_bound` renvoie `ScaleOutcome::InvalidScaling { k, c }`
(nouvelle variante) au lieu de `debug_assert` + division nue. Le type de sortie
existe déjà et est déjà consommé (`relational/trace.rs`) : le coût est d'une
variante et d'un arm.

---

### P0-7 — `StructuredCfg` avale l'échec d'arête, et l'échec est anti-conservateur

**Fait.** `graph/structured.rs:158-162` et `:173-177`

```rust
for &from in frontier {
    // `target` came from a `push`, so it is in range by construction;
    let _ = self.graph.add_edge(from, target);      // :161
}
...
pub fn close_loop(&mut self, header: usize, body_exits: &[usize]) {
    for &from in body_exits {
        let _ = self.graph.add_edge(from, header);  // :175
    }
}
```

La justification (`:159-160`) invoque une propriété que rien n'établit :
`open_loop(header, exit_join)` (`:120-122`) ne valide **ni** `header` **ni**
`exit_join` contre `node_count()`.

**Pourquoi c'est le pire des huit.** La direction du « conservatisme » n'est pas
neutre. Une arête absente = un prédécesseur en moins = un `meet` en moins. Dans
une **must-analysis** (ce que sont `relational`, `bounds_redundancy`,
`drop_insertion/local_flow`), moins de merges ⇒ un état *plus précis* ⇒ **plus**
de faits prouvés. Concrètement, une arête de retour perdue par `close_loop` :

1. le header n'est plus détecté par `back_edge_targets` (`forward.rs:196`,
   test `pred >= node`) ;
2. `forward_dataflow_widened` ne widen plus à ce nœud
   (`forward.rs:295`, `widen_at.get(node)`) ;
3. `in_state_from(.., EdgeKind::Back)` (`forward.rs:77`) renvoie ⊥ — et le
   moteur co-inductif lit ⊥ comme « l'étape inductive n'établit rien », ce qui
   **drope** le candidat (fail-closed, bon) ;
4. mais `in_state(.., All)` au header ne voit que le chemin d'entrée : la borne
   du pré-loop est réputée tenir à **toutes** les itérations.

Le point 4 est le chemin vers l'élision d'un check dont la borne casse à la
deuxième itération.

**Correctif.** `jump` et `close_loop` renvoient `Result<_, CfgError>` ;
`open_loop` valide ses deux ids et renvoie `Result<(), CfgError>`. Un builder qui
ne peut pas câbler une arête doit **bailer la fonction entière** (le mode
d'échec que ses trois sœurs sema pratiquent déjà, cf. `relational/cfg.rs:20-23`).

---

### P0-8 — Asymétrie ⊥ : la lecture vacueuse est refusée côté intervalles, acceptée côté relationnel

**Fait.** `bounds.rs:311-321` (détaillé §Cartographie/`bounds.rs`).
`MaxBound(NEG_INF)` est stockable (`relational/mod.rs:83`, `lattice.rs:143`), et
un cycle négatif fait descendre `relax_from` par saturation
(`relational/mod.rs:185`). Une seule arête ⊥ sur la clé `base` d'un index
décharge **toutes** les obligations la nommant.

**Pourquoi les tests ne l'attrapent pas.** Les trois propriétés de solidité
(`bounds/tests.rs:611`,`:674`,`:715`) quantifient sur les valuations satisfaisant
le store — vide pour un store infaisable, donc vraies vacuement. Le test de cycle
négatif (`relational/tests.rs:434-447`) n'assert que la terminaison, et le dit :
« what matters is termination, not a specific value ».

**Correctif.** Deux options, la première préférable :

1. `diff_ub` refuse aussi le côté relationnel : `if relational == NEG_INF { POS_INF }`
   — et, plus largement, `query_diff` renvoie un `Option<i128>` / un
   `DiffBound { Proven(i128), Infeasible, Unproven }` pour que « infaisable »
   ne soit pas confondu avec « très serré ».
2. `relax_from` détecte le cycle négatif (un tour supplémentaire qui améliore
   encore ⇒ cycle) et le signale.

L'option 1 est locale, sans coût, et aligne les deux moitiés de `bounds.rs` sur
l'argumentation déjà écrite (`bounds.rs:47-52`).

---

### Récapitulatif P1

| Id | Fait | Fichier:ligne |
|---|---|---|
| **P1-1** | `Interval::Range` public : l'invariant `lo <= hi` n'est pas tenu par le type ⇒ un ⊥ non normalisé produit une borne **fausse et plus serrée** dans `diff_ub` | `interval/mod.rs:33`, exploité en `bounds.rs:313` |
| **P1-2** | `propagate` n'a aucune borne : un `successors` productif indéfiniment boucle (comportement documenté et testé comme **voulu**) | `dataflow/mod.rs:111-131`, test `:362` |
| **P1-3** | `grow_fixpoint` sans plafond de tours ni worklist : `O(n²)` appels d'`admits`, et `admits` fait un walk HIR chez les deux consommateurs | `dataflow/mod.rs:72-90` |
| **P1-4** | Pas de type d'erreur kernel unifié : `CfgError`, `OrderError`, `NoEnclosingLoop`, `ScaleOutcome`, plus deux `let _ =` | 4 types + `structured.rs:161`,`:175` |
| **P1-5** | `MapLattice::bottom()` renvoie ⊤ : `meet_all(&[a]) == ⊤`, pas `a`. Le contrat de `Lattice` (`bottom` = identité du `join`) est violé, et `meet_all` le documente pourtant comme acquis | `lattice.rs:224`, `forward.rs:49-53` |
| **P1-6** | `forward_dataflow_widened` : 9 paramètres positionnels, deux paires de même type inversables (`entry`/`init`, `widen_delay`/`max_iters`) — CONV-014 | `forward.rs:244-261` |
| **P1-7** | `Schedule::try_new` valide l'ordre **positionnel** mais ignore les `gate` : une passe gatée off satisfait quand même un `requires` | `pass.rs:109-127` |
| **P1-8** | `StructuredCfg::record_exit` dédup en `Vec::contains` ⇒ O(n²) | `structured.rs:183` |
| **P1-9** | `interval/transfers.rs` (329 lignes de production) **n'a aucun module de test** ; ses transferts sont couverts uniquement depuis `interval/mod.rs` | `interval/transfers.rs` |

---

## Moteurs manquants

Neuf moteurs. Pour chacun : le problème résolu, l'**API Rust complète** (agnostique L0), les invariants, les sites sema adoptants, le plan de migration.

Convention transverse pour tous : **aucun `panic` possible**, tout échec est une
valeur d'un type d'erreur du kernel (§M9).

---

### M1 — `graph::build` : un unique constructeur `structure → CfgGraph`, agnostique

**Problème.** Quatre walks structurés distincts assemblent le même graphe
(`if` / `while` / bloc imbriqué / `break` / `continue` / `return`), chacun avec
son propre payload, et trois d'entre eux portent un commentaire demandant qu'on
les « garde en phase » à la main :

| Site | Payload | Chemin |
|---|---|---|
| bornes relationnelles | `Payload` (arêtes assumées, écritures, accès) | `crates/2-sema/axle_sema/src/hir_analyses/relational/cfg.rs:52-70` |
| réclamation locale | `NodeEffect` (defs / escapes / store) | `crates/2-sema/axle_sema/src/hir_passes/drop_insertion/local_cfg.rs:37-60` |
| redondance de bornes | `Access` (base, index affine, nœud) | `crates/2-sema/axle_sema/src/hir_analyses/bounds_redundancy/scan.rs:31-36` |
| lowering async | segments d'états | `crates/2-sema/axle_sema/src/hir_passes/async_lowering/segments.rs:30` |

Les commentaires « keep in step » : `local_cfg.rs:22-25`, `scan.rs:33-36`,
`relational/cfg.rs:25-28`. Une discipline de synchronisation manuelle est
exactement ce qu'un moteur doit supprimer.

`StructuredCfg` existe déjà et **résout la moitié du problème** (la pile de
boucles, `break`/`continue`, les sorties) — mais **personne ne l'appelle** : 0
usage. Ce qui lui manque pour être adoptable, c'est le **pilote de descente** :
la discipline de frontière (`Vec<usize>` entrant → `Vec<usize>` sortant) et le
câblage `if`/`while`, qui est ce que les quatre sites réécrivent réellement.

**API proposée** — `crates/2-sema/axle_sema_kernel/src/graph/build.rs` (nouveau) :

```rust
//! Le pilote de descente structurée : le caller décrit *la forme* d'une
//! construction, le kernel câble le graphe et rend la frontière suivante.

use crate::graph::cfg::CfgError;
use crate::graph::structured::{Jump, StructuredCfg};

/// L'ensemble des nœuds où le contrôle peut se trouver après une construction.
/// Vide = rien ne passe (un terminateur vient d'être émis).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frontier(Vec<usize>);

impl Frontier {
    /// La frontière d'entrée d'un corps : aucun nœud avant le premier.
    pub fn entry() -> Self { Frontier(Vec::new()) }
    /// La frontière réduite à un nœud unique (le cas linéaire).
    pub fn at(node: usize) -> Self { Frontier(vec![node]) }
    /// L'union de plusieurs frontières (les deux bras d'un `if`).
    pub fn union(parts: &[Frontier]) -> Self { /* dédupliqué, ordre stable */ }
    /// `true` quand aucun chemin ne parvient ici (code mort).
    pub fn is_dead(&self) -> bool { self.0.is_empty() }
    /// Les nœuds, pour un caller qui doit les enregistrer comme sorties.
    pub fn nodes(&self) -> &[usize] { &self.0 }
}

/// La forme d'une construction, telle que le caller la décrit. Le kernel ne
/// sait pas ce qu'est un `if` de l'Axle — il sait câbler cette forme.
pub enum Shape<'a, N> {
    /// Un nœud simple : une instruction, une condition.
    Leaf { payload: N },
    /// Un branchement : un nœud de condition, puis deux sous-frontières à
    /// joindre. Chaque bras est construit par le caller entre `open` et `close`.
    Branch { cond: N, then_payload: Option<N>, else_payload: Option<N> },
    /// Une boucle : header, nœud d'assomption `garde vraie`, nœud d'assomption
    /// `garde fausse`, et le **join de sortie distinct** (cf. structured.rs).
    Loop { header: N, guard_true: N, guard_false: N, exit_join: N },
    /// Un saut : `break` / `continue` vers la boucle englobante.
    Jump(Jump),
    /// Un terminateur sans successeur (`return` / `throw`).
    Terminator { payload: N },
    /// Une construction que le caller ne modélise pas : le graphe est
    /// abandonné (le kernel ne devine pas de forme par défaut).
    Unmodellable { reason: &'a str },
}

/// Le résultat d'un pas de descente.
pub enum Step {
    /// Le contrôle continue depuis cette frontière.
    Continues(Frontier),
    /// Rien ne passe (terminateur ou saut).
    Terminated,
}

/// Le builder piloté. `N` est le payload du caller.
pub struct StructuredBuilder<N> {
    cfg: StructuredCfg<N>,
}

impl<N> StructuredBuilder<N> {
    pub fn new() -> Self;

    /// Câble une forme depuis `incoming` et rend la frontière suivante.
    ///
    /// # Errors
    /// [`CfgError::EdgeNodeOutOfRange`] jamais : tous les ids sont mintés ici.
    /// [`CfgError::JumpOutsideLoop`] quand un `Jump` n'a pas de boucle
    /// englobante. [`CfgError::Unmodellable`] pour `Shape::Unmodellable`.
    pub fn step(&mut self, incoming: &Frontier, shape: Shape<'_, N>)
        -> Result<Step, CfgError>;

    /// Ouvre une boucle : rend `(header, guard_true_frontier, frame)`. Le
    /// caller construit le corps depuis `guard_true_frontier`, puis
    /// [`close_loop_with`].
    pub fn open_loop(&mut self, incoming: &Frontier, header: N,
                     guard_true: N, guard_false: N, exit_join: N)
        -> Result<LoopHandle, CfgError>;

    /// Ferme la boucle : câble l'arête de retour depuis la frontière du corps,
    /// dépile la frame, et rend la frontière post-boucle (le join de sortie).
    ///
    /// # Errors
    /// Propage l'échec d'arête au lieu de l'avaler (cf. P0-7).
    pub fn close_loop_with(&mut self, h: LoopHandle, body_exit: &Frontier)
        -> Result<Frontier, CfgError>;

    /// Ouvre un branchement : rend les deux frontières de bras.
    pub fn open_branch(&mut self, incoming: &Frontier, cond: N)
        -> Result<(Frontier, Frontier), CfgError>;

    /// Ferme un branchement : joint les deux frontières de bras.
    pub fn close_branch(&mut self, then_f: &Frontier, else_f: &Frontier, join: N)
        -> Result<Frontier, CfgError>;

    /// Enregistre une frontière comme terminale (les nœuds de sortie).
    pub fn record_exits(&mut self, f: &Frontier);

    /// Termine : rend `(preds, payloads, exits)`, prêts pour
    /// [`crate::dataflow`] et [`crate::graph::dominators`].
    pub fn finish(self) -> BuiltCfg<N>;
}

/// Un CFG terminé, dont les prédécesseurs sont **garantis en borne**.
pub struct BuiltCfg<N> {
    preds: Vec<Vec<usize>>,
    nodes: Vec<N>,
    exits: Vec<usize>,
}

impl<N> BuiltCfg<N> {
    pub fn preds(&self) -> &[Vec<usize>];
    pub fn nodes(&self) -> &[N];
    pub fn nodes_mut(&mut self) -> &mut [N];
    pub fn exits(&self) -> &[usize];
    /// Les cibles d'arête de retour, dérivées structurellement.
    pub fn widen_at(&self) -> Vec<bool>;
    /// L'arbre de dominance, construit une fois.
    pub fn dominators(&self, entry: BlockId) -> DomTree;
}

pub struct LoopHandle { header: usize, exit_join: usize, depth: usize }
```

**Invariants garantis par le type.**

1. Tout index de prédécesseur de `BuiltCfg::preds()` est `< preds.len()` — parce
   que tous les ids sont mintés par le builder et jamais reçus du caller
   (répond à P0-1, P0-2, P0-3, P0-4, P0-5 **en amont**).
2. Un `break` atterrit toujours sur le join de sortie et **jamais** sur le nœud
   d'assomption `garde fausse` (la propriété que `structured.rs:28-40` a
   documentée et qu'aucun des quatre sites sema ne teste).
3. Un échec de câblage remonte en `Result` — pas de `let _ =` (répond à P0-7).
4. `LoopHandle` porte `depth` : `close_loop_with` refuse une fermeture qui ne
   correspond pas à la profondeur ouverte (l'appariement `open`/`close` devient
   une erreur de type, pas une discipline).

**Sites adoptants.**

- `crates/2-sema/axle_sema/src/hir_analyses/relational/cfg.rs` (`Payload`)
- `crates/2-sema/axle_sema/src/hir_passes/drop_insertion/local_cfg.rs` (`NodeEffect`)
- `crates/2-sema/axle_sema/src/hir_analyses/bounds_redundancy/scan.rs` (`Access`)
- `crates/2-sema/axle_sema/src/hir_passes/async_lowering/segments.rs` (segments)

**Plan de migration.** (a) écrire `build.rs` + ses tests de propriété ; (b)
migrer `local_cfg.rs` en premier (le plus petit payload, le plus petit
périmètre) et vérifier que la suite d'intégration reste verte ; (c)
`bounds_redundancy/scan.rs` ; (d) `relational/cfg.rs` (le plus gros, le plus
critique — à faire avec les samples `compile_pass` de bornes en garde) ;
(e) `async_lowering/segments.rs` en dernier (sa forme est la plus éloignée) ;
(f) supprimer les trois commentaires « keep in step », qui n'ont plus d'objet.

---

### M2 — `bounds::prove` : un unique prouveur de non-négativité / d'intervalles

**Problème.** Trois preuves de non-négativité coexistent, arithmétiquement
différentes, aucune ne lisant l'autre (§P4 de l'audit racine, vérifié) :

| Prouveur | Nature | Stampé sur |
|---|---|---|
| `index_signedness::nonneg::compute_nonneg_locals` | syntaxique | `HirFunction::nonneg_locals` |
| `hir_analyses::range` | intervalles via le kernel | `HirProgram::nonneg_values` |
| `relational::nonneg::nonneg_locals` | point fixe propre | interne |

Et le kernel a **déjà** l'endroit où les trois devraient se rencontrer :
`bounds::Stores` (`bounds.rs:120-148`), qui compose intervalle **et**
relationnel sur un espace de clés partagé, par le primitif `diff_ub`
(`bounds.rs:306`). Mais `Stores::intervals` **est toujours vide côté sema**
(`relational/mod.rs:236`, confirmé §P4) : la moitié « intervalles » du kernel
n'est exercée que par ses 29 tests.

Le moteur manquant n'est donc pas un troisième prouveur — c'est **l'adaptateur
qui remplit `Stores::intervals`** et le contrat qui interdit un quatrième
prouveur.

**API proposée** — extension de `bounds.rs`, plus un module
`bounds/facts.rs` :

```rust
/// Un fait par terme, dans le vocabulaire du kernel, avec sa provenance
/// **opaque** : le kernel ne sait pas ce qu'est une passe Axle, il transporte
/// un `u16` que le caller interprète.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TermFact {
    /// L'intervalle prouvé pour ce terme.
    pub interval: Interval,
    /// L'étiquette opaque de la source qui l'a prouvé.
    pub source: SourceTag,
}

/// Une étiquette de provenance opaque (le caller mappe ses passes dessus).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SourceTag(pub u16);

/// Le collecteur de faits par terme : plusieurs sources déposent, le
/// collecteur **rencontre** (meet) — un terme borné par deux sources garde
/// l'intersection, ce qu'aucune source seule ne conclut.
#[derive(Clone, Debug, Default)]
pub struct FactStore {
    facts: BTreeMap<u32, TermFact>,
}

impl FactStore {
    pub fn new() -> Self;

    /// Dépose `interval` pour `key`, en **intersectant** avec ce qui est déjà
    /// su. Ne desserre jamais : deux sources qui prouvent chacune la moitié
    /// d'un encadrement en produisent l'encadrement complet.
    ///
    /// Un `Interval::Empty` résultant est **conservé tel quel** dans le store
    /// (l'information « ces deux sources se contredisent » est réelle) mais
    /// [`Stores`] le lit comme *non prouvé*, cf. `bounds.rs:126-144`.
    pub fn meet_in(&mut self, key: u32, interval: Interval, source: SourceTag);

    /// Le fait courant pour `key`, ou ⊤.
    pub fn get(&self, key: u32) -> Interval;

    /// La source qui a produit la borne courante — pour un diagnostic
    /// « pourquoi ce check n'est pas éliminé ».
    pub fn source_of(&self, key: u32) -> Option<SourceTag>;

    /// La vue [`Intervals`] que [`Stores`] consomme.
    pub fn intervals(&self) -> &Intervals;

    /// Les clés dont la borne est contradictoire — l'entrée du diagnostic
    /// « deux passes se contredisent », qui est un bug de compilateur.
    pub fn contradictions(&self) -> Vec<(u32, SourceTag)>;
}

/// La question de non-négativité, posée **une seule fois**, sur les deux
/// stores. Remplace les trois prouveurs par un lecteur.
pub fn is_nonneg(key: u32, s: Stores<'_>, max_hops: u32) -> bool {
    // κ0 − key ≤ 0, décidé par `diff_ub` — donc par les DEUX stores.
    diff_ub_pub(s, SENTINEL_KEY, key, max_hops) <= 0
}

/// La borne supérieure prouvée pour un terme, ou `POS_INF`.
pub fn upper_of(key: u32, s: Stores<'_>, max_hops: u32) -> i128;
```

**Invariants.**

- `meet_in` ne desserre jamais (`Interval::meet`) ⇒ l'ordre de dépôt des
  sources n'a aucune influence sur le résultat (testable par propriété).
- `is_nonneg` est **exactement** `diff_ub(κ0, key) ≤ 0` — la même primitive que
  `lower_holds` (`bounds.rs:245`). Un seul chemin arithmétique, donc pas de
  divergence possible entre « non négatif » et « obligation déchargée ».
- ⊥ est stocké mais jamais lu comme preuve (`bounds.rs:311-312` inchangé).

**Sites adoptants.**

- `crates/2-sema/axle_sema/src/hir_analyses/relational/mod.rs:236` (le
  `Stores::intervals` vide) — devient le point d'alimentation ;
- `crates/2-sema/axle_sema/src/hir_analyses/range/` — dépose ses intervalles
  au lieu de stamper un booléen à part ;
- `crates/2-sema/axle_sema/src/hir_analyses/index_signedness/nonneg.rs` —
  devient un *dépôt* syntaxique (`[0, +∞)` sur les clés qu'il reconnaît) au lieu
  d'un prouveur ;
- `crates/2-sema/axle_sema/src/hir_analyses/relational/positivity.rs` et
  `nonneg_params.rs` — lecteurs.

**Plan.** (a) `FactStore` + tests ; (b) alimenter `Stores::intervals` depuis
`range` seul, mesurer combien de checks supplémentaires tombent ;
(c) convertir `index_signedness::nonneg` en dépôt ; (d) supprimer
`relational::nonneg`, qui devient une lecture ; (e) un test d'invariant sema qui
**échoue** si un quatrième prouveur apparaît (grep de `fn .*nonneg` hors du
lecteur).

---

### M3 — `dataflow::worklist` : un moteur de point fixe à terminaison **prouvée**

**Problème.** Les moteurs actuels ont trois régimes de terminaison différents et
aucun ne *vérifie* la monotonie :

| Moteur | Terminaison | Monotonie |
|---|---|---|
| `grow_fixpoint` (`dataflow/mod.rs:72`) | structurelle (ensemble append-only) | contrat écrit, **non vérifiée** |
| `propagate` (`:111`) | **aucune** si `successors` invente sans fin | sans objet |
| `iterate_to_fixpoint` (`:216`) | plafond `max_iters` | contrat écrit, **non vérifiée** |
| `forward_dataflow*` (`forward.rs`) | plafond, ou widening | contrat écrit, **non vérifiée** |
| `refine_greatest_fixpoint*` (`gfp.rs:48`) | structurelle (ensemble décroissant) | contrat écrit, **non vérifiée** |

Et trois fixpoints restent faits main côté sema (§P4, vérifié) :
`hir_passes/escape/collector/mod.rs:204` (`seal`),
`hir_analyses/relational/nonneg.rs:51`,
`hir_passes/inline_trivial/mod.rs:88` (plafond `MAX_ITERATIONS = 3` codé en dur).

**API proposée** — `dataflow/worklist.rs` (nouveau) :

```rust
/// Un moteur de point fixe **à borne prouvée** : le caller déclare la hauteur
/// du treillis, le kernel garantit la convergence et le **vérifie en debug**.
pub struct FixpointSpec {
    /// Hauteur du treillis par nœud. La borne de tours est
    /// `nodes * height + 1` — un fait, pas un réglage.
    pub lattice_height: u32,
    /// Plafond de latence, indépendant de la correction. `None` = la borne
    /// théorique. Dépasser ce plafond est un **échec** (`Capped`), jamais un
    /// résultat.
    pub latency_cap: Option<u32>,
    /// Nombre de tours avant que le widening n'entre en jeu.
    pub widen_delay: u32,
}

/// Ce qu'un solve rend, sans ambiguïté sur ce qu'on peut en croire.
pub enum Solved<S> {
    /// Point fixe atteint : chaque nœud a été recalculé sans changer.
    Converged { state: S, rounds: u32 },
    /// Le plafond de latence a été atteint. L'état est le dernier tour
    /// **complet** ; une must-analysis doit le jeter.
    Capped { state: S, rounds: u32 },
    /// Une violation de monotonie a été détectée (debug uniquement).
    NonMonotone { node: usize, round: u32 },
}

impl<S> Solved<S> {
    /// L'état seulement si on a le droit de le croire.
    pub fn trusted(self) -> Option<S>;
}

/// Point fixe par **worklist** sur un CFG : seuls les nœuds dont un
/// prédécesseur a changé sont recalculés. Remplace l'itération chaotique
/// `0..n` par tour, qui recalcule tout à chaque fois.
///
/// # Terminaison
/// Prouvée : chaque nœud entre dans la worklist au plus
/// `lattice_height + 1` fois (une entrée = une montée stricte dans le
/// treillis, plus la confirmation), donc `≤ n · (h + 1)` recalculs.
///
/// # Vérification de monotonie (debug)
/// En build debug, chaque `transfer` est vérifié : `in ⊑ in'` doit impliquer
/// `transfer(n, in) ⊑ transfer(n, in')` sur les états effectivement observés,
/// et `next ⊒ prev` à chaque réécriture. Une violation rend
/// [`Solved::NonMonotone`] au lieu de boucler — le mode d'échec qu'aucun
/// moteur actuel ne peut distinguer d'un plafond atteint.
pub fn solve_forward<S, M, W, T>(
    cfg: &BuiltCfg<impl Sized>,          // M1 : prédécesseurs garantis en borne
    plan: &ForwardPlan<S, M, W, T>,
) -> Solved<Vec<S>>
where
    S: Lattice,
    M: Fn(usize, &[(usize, S)]) -> S,
    W: Fn(usize, &S, &S) -> S,
    T: Fn(usize, &S) -> S;

/// Le param-object qui remplace les 9 positionnels de
/// `forward_dataflow_widened` (CONV-014).
pub struct ForwardPlan<S, M, W, T> {
    pub entry: S,
    pub init: S,
    pub meet: M,
    pub widen: W,
    pub transfer: T,
    pub spec: FixpointSpec,
}

/// Point fixe ensembliste par worklist, avec **univers borné** — la variante
/// de `propagate` dont la terminaison ne dépend pas de l'appelant.
///
/// Un id hors de `universe` est **ignoré**, pas propagé. Termine en
/// `O(|universe| + arêtes)` quoi que rende `successors`.
pub fn propagate_bounded<F, I>(
    universe: usize,
    seeds: impl IntoIterator<Item = u32>,
    successors: F,
) -> Vec<bool>
where
    F: FnMut(u32) -> I,
    I: IntoIterator<Item = u32>;

/// `grow_fixpoint` en worklist : au lieu de rescanner tous les candidats à
/// chaque tour, ne re-teste que ceux dont une dépendance vient d'entrer.
/// `depends_on(c)` déclare de quels autres candidats `c` dépend.
///
/// `O(candidats + arêtes de dépendance)` appels d'`admits`, contre `O(n²)`.
pub fn grow_worklist<D, A, I>(
    candidates: &[u32],
    depends_on: D,
    admits: A,
) -> HashSet<u32>
where
    D: Fn(u32) -> I,
    I: IntoIterator<Item = u32>,
    A: FnMut(u32, &HashSet<u32>) -> bool;
```

**Invariants.** Terminaison prouvée par la borne `n·(h+1)` et non par un plafond
choisi ; monotonie vérifiée en debug ; `Capped` et `NonMonotone` sont des
**variantes distinctes** — aujourd'hui un `converged == false` peut signifier
« treillis trop haut » ou « transfer non monotone » et rien ne les sépare.

**Sites adoptants.** `relational/flow.rs:293-317` (le solve chaud) ;
`drop_insertion/local_flow.rs:94` ; `escape/collector/mod.rs:204` ;
`relational/nonneg.rs:51` ; `inline_trivial/mod.rs:88` ;
`hir_analyses/termination/mod.rs` et `returns_owned_string.rs` (via
`grow_worklist`) ; `escape/arena/escape.rs` et `thread_locality/seed.rs` et
`subclass_closure.rs` (via `propagate_bounded`).

---

### M4 — `relational::KeyIntern` : le piloter (0 usage aujourd'hui)

**Problème.** `KeyIntern<T>` (`relational/keys.rs`) est complet, testé sur tous
ses cas dégénérés (cap 0, refus au lieu d'éviction, déterminisme
inter-exécutions) — et **jamais appelé**. `axle_sema` maintient son propre
`KeyMap` (`hir_analyses/relational/terms.rs`), qui doit re-tenir les mêmes trois
propriétés : sentinelle en 0, cap conservateur, itération déterministe.

**API.** Aucune à écrire — l'API existe. Ce qui manque est l'adaptateur côté
sema et **la garantie qu'aucun autre interning ne réapparaît**.

Une seule addition utile côté kernel :

```rust
impl<T: Clone + Eq + Hash> KeyIntern<T> {
    /// Le nombre de clés restantes avant le cap — pour qu'un caller décide
    /// d'abandonner *avant* de bâtir un état à moitié keyé.
    pub fn remaining(&self) -> usize;

    /// Intern un lot, en tout ou rien : si le lot ne rentre pas, **rien**
    /// n'est interné. Un état partiellement keyé est la source d'une relation
    /// asymétrique (un terme relaté, son pair non) que le caller ne détecte
    /// pas — la refuser en bloc est la lecture conservatrice.
    pub fn intern_all(&mut self, ts: &[T]) -> Option<Vec<u32>>;
}
```

**Sites adoptants.** `hir_analyses/relational/terms.rs` (`KeyMap`) —
substitution directe, `T = Term`.

---

### M5 — `graph::dominance` : compléter l'oracle (frontières, post-dominance, boucles naturelles)

**Problème.** `DomTree` répond `idom` / `dominates` / `reachable`. Il manque
tout ce qu'une analyse de flot demande ensuite, et que chaque consommateur
réécrira :

- **frontière de dominance** — où un φ est nécessaire, où un fait cesse d'être
  garanti ;
- **post-dominance** — « B s'exécute-t-il toujours après A ? », la question
  duale, indispensable pour placer un drop / un cleanup ;
- **boucles naturelles** — l'ensemble des nœuds d'une boucle à partir de son
  arête de retour, ce que `back_edge_targets` (`forward.rs:192`) ne donne que
  header par header ;
- **ordre de dominance** — un parcours de l'arbre, pour propager un fait vers
  le bas sans re-remonter la chaîne à chaque `dominates` (aujourd'hui `O(profondeur)`
  par requête, `dominators.rs:142-149`).

**API proposée** — extension de `graph/dominators.rs`, éclaté en
`graph/dominance/{tree,frontier,loops,post}.rs` (§Découpage) :

```rust
impl DomTree {
    /// Les enfants immédiats de `b` dans l'arbre — l'arête descendante que
    /// `idom` ne donne que remontante. Construit une fois, `O(n)`.
    pub fn children(&self, b: BlockId) -> &[BlockId];

    /// Parcours préfixe de l'arbre depuis l'entrée : chaque nœud est visité
    /// après son dominateur immédiat. La forme d'une propagation descendante.
    pub fn preorder(&self) -> impl Iterator<Item = BlockId> + '_;

    /// Profondeur dans l'arbre. `dominates` en O(1) via (préordre, postordre)
    /// au lieu de la remontée en O(profondeur).
    pub fn depth(&self, b: BlockId) -> u32;
}

/// La frontière de dominance : `df[b]` = les blocs que `b` domine sans
/// dominer tous leurs prédécesseurs — les points où un fait prouvé en `b`
/// cesse d'être garanti.
pub struct DomFrontier { df: Vec<Vec<BlockId>> }

impl DomFrontier {
    /// Cytron et al., `O(arêtes + |DF|)`.
    pub fn of(preds: &[Vec<usize>], tree: &DomTree) -> DomFrontier;
    pub fn of_block(&self, b: BlockId) -> &[BlockId];
    /// La frontière itérée d'un ensemble — les points de φ d'un ensemble de
    /// définitions.
    pub fn iterated(&self, defs: &[BlockId]) -> Vec<BlockId>;
}

/// L'arbre de **post**-dominance : `A` post-domine `B` quand tout chemin de
/// `B` vers une sortie passe par `A`. Construit en appliquant [`DomTree`] au
/// graphe inversé, avec une sortie virtuelle unique quand il y en a plusieurs.
///
/// Une fonction sans sortie atteignable (boucle infinie) a un post-dom-tree
/// **vide** : `post_dominates` rend `false` partout sauf la réflexivité — la
/// lecture conservatrice (« on ne sait pas ce qui s'exécute après »).
pub struct PostDomTree { inner: DomTree }

impl PostDomTree {
    pub fn from_preds(preds: &[Vec<usize>], exits: &[BlockId]) -> PostDomTree;
    pub fn ipdom(&self, b: BlockId) -> Option<BlockId>;
    pub fn post_dominates(&self, a: BlockId, b: BlockId) -> bool;
}

/// Une boucle naturelle : son header et son corps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NaturalLoop {
    pub header: BlockId,
    /// Les latches (les sources des arêtes de retour vers `header`).
    pub latches: Vec<BlockId>,
    /// Tout le corps, header inclus, en ordre croissant.
    pub body: Vec<BlockId>,
    /// La boucle englobante, `None` au niveau le plus externe.
    pub parent: Option<usize>,
}

/// L'arbre des boucles naturelles, dérivé des arêtes de retour dominées.
pub struct LoopForest { loops: Vec<NaturalLoop> }

impl LoopForest {
    /// # Irréductibilité
    /// Une arête de retour dont la cible ne domine pas la source n'appartient
    /// à aucune boucle naturelle (CFG irréductible). Elle est **rapportée**
    /// dans `irreducible_edges`, jamais silencieusement ignorée : un caller
    /// qui veut rester sain doit abandonner la fonction.
    pub fn of(preds: &[Vec<usize>], tree: &DomTree) -> LoopForest;
    pub fn loops(&self) -> &[NaturalLoop];
    pub fn innermost_containing(&self, b: BlockId) -> Option<&NaturalLoop>;
    pub fn irreducible_edges(&self) -> &[(BlockId, BlockId)];
    /// Profondeur d'imbrication de `b` (0 = hors boucle).
    pub fn depth_of(&self, b: BlockId) -> u32;
}
```

**Invariants.** `DomFrontier::of` exige un `DomTree` construit sur les **mêmes**
`preds` (typage par le passage de la référence) ; `PostDomTree` sans sortie
atteignable est inerte et le dit ; `LoopForest` **rapporte** l'irréductibilité au
lieu de la traiter comme une boucle.

**Sites adoptants.** `hir_analyses/bounds_dom/` (dominance déjà utilisée, 9
usages de `DomTree`) ; `hir_passes/licm/invariance.rs` (LoopDeps, §M6) ;
`hir_passes/drop_insertion` (post-dominance : « ce drop couvre-t-il toutes les
sorties ? ») ; `hir_passes/auto_vectorize` (profondeur de boucle).

---

### M6 — `dataflow::region` : régions structurées et invariance de boucle, une fois

**Problème.** L'invariance de boucle est calculée **deux fois**, avec deux
définitions (§P4, vérifié) : `hir_passes/licm/invariance.rs:40` (`LoopDeps`) et
`loop_invariant_divisor.rs:33`. Le kernel a `assume_verify_loop_invariants`
(`dataflow/loop_invariant.rs:101`, la version co-inductive, 3 usages) mais rien
pour la question *syntaxique* et bien plus fréquente : « cette valeur est-elle
inchangée sur toute la boucle ? ».

**API proposée** — `dataflow/region.rs` (nouveau) :

```rust
/// Une **région** du CFG : un sous-ensemble de nœuds à entrée unique. Une
/// boucle naturelle en est une ; un `if`/`else` aussi.
#[derive(Clone, Debug)]
pub struct Region {
    pub entry: usize,
    /// Les nœuds de la région, en ordre croissant.
    pub nodes: Vec<usize>,
    /// Les nœuds hors région atteints depuis elle.
    pub exits: Vec<usize>,
}

/// La question d'invariance, posée une seule fois, agnostique du langage.
///
/// `writes(node)` déclare les **entités** (des `u32` opaques) qu'un nœud
/// écrit. Une entité est invariante sur la région quand aucun nœud de la
/// région ne l'écrit. `depends_on(entity)` la ferme transitivement : une
/// valeur dérivée d'une entité écrite est écrite aussi.
///
/// # Conservatisme, dans quel sens
/// Une entité que `writes` **omet** est déclarée invariante, ce qui autorise
/// un hoist illégal. `writes` doit donc sur-déclarer, jamais sous-déclarer —
/// c'est la direction que le caller doit tenir, et elle est écrite ici parce
/// que c'est le seul endroit où le lecteur la verra.
pub fn invariant_entities<W, D, I, J>(
    region: &Region,
    entity_count: usize,
    writes: W,
    depends_on: D,
) -> Vec<bool>
where
    W: Fn(usize) -> I,
    I: IntoIterator<Item = u32>,
    D: Fn(u32) -> J,
    J: IntoIterator<Item = u32>;

/// Les régions d'un CFG, dérivées de son arbre de boucles et de son arbre de
/// dominance : une région par boucle naturelle, plus une région par
/// branchement à join unique.
pub fn regions_of(preds: &[Vec<usize>], tree: &DomTree, loops: &LoopForest)
    -> Vec<Region>;

/// « Ce nœud s'exécute-t-il à chaque itération de la région ? » — la question
/// qu'un hoist doit poser avant de déplacer une opération faillible
/// (division, accès indexé). Un nœud sous un `if` interne à la boucle ne
/// s'exécute pas à chaque itération, et hoister sa division introduit une
/// division par zéro qui n'existait pas.
///
/// Répond par la **post-dominance à l'intérieur de la région** : le nœud
/// post-domine le header au sein de la région.
pub fn executes_every_iteration(
    region: &Region, node: usize, pdt: &PostDomTree,
) -> bool;
```

**Invariants.** `invariant_entities` ferme transitivement par `depends_on` — le
défaut classique (une entité invariante dont la dépendance est écrite) est
impossible par construction ; `executes_every_iteration` est la garde que le
LICM doit poser et qui n'est écrite nulle part aujourd'hui.

**Sites adoptants.** `hir_passes/licm/invariance.rs` ;
`hir_passes/loop_invariant_divisor.rs` ; `hir_passes/auto_vectorize/legality` ;
`hir_analyses/relational/invariant.rs` (qui pourrait déléguer sa moitié
syntaxique).

---

### M7 — `interproc` : piloter le moteur de résumé (0 usage) et l'ordonnancer par SCC

**Problème.** `solve_interprocedural` (`relational/interproc.rs:46`) est
complet, correct, testé (récursion mutuelle incluse, `:141`) et **jamais
appelé**. `axle_sema` conduit son propre fixpoint inter-procédural dans
`hir_analyses/relational/whole_program.rs`. Par ailleurs, le moteur actuel
recalcule **toutes** les procédures à chaque tour (`interproc.rs:53`), là où
l'ordonnancement correct est : condenser le graphe d'appels en SCC, résoudre en
ordre topologique inverse, et n'itérer que **dans** chaque SCC.

**API proposée** — `interproc/mod.rs` (module racine, promu hors de
`relational/` parce que le mécanisme n'est pas spécifique au domaine des
différences) :

```rust
/// Le graphe d'appels, en indices opaques. `callees[p]` = ce que `p` appelle.
pub struct CallGraph { callees: Vec<Vec<usize>> }

impl CallGraph {
    pub fn from_callees(callees: Vec<Vec<usize>>) -> Result<Self, KernelError>;
    /// Les composantes fortement connexes, en **ordre topologique inverse**
    /// (les feuilles d'abord) — l'ordre dans lequel un résumé doit être
    /// calculé. Tarjan itératif, `O(V + E)`.
    pub fn sccs(&self) -> Vec<Vec<usize>>;
    /// Les procédures récursives (SCC de taille > 1, ou auto-appel).
    pub fn recursive(&self) -> Vec<bool>;
}

/// Ce qu'un solve interprocédural rend, par procédure.
pub enum SummaryOutcome<S> {
    Converged(Vec<S>),
    /// Une SCC n'a pas convergé. Les procédures **hors** de cette SCC gardent
    /// leur résumé (elles ne dépendent pas d'elle) ; celles dedans, et celles
    /// qui en dépendent, sont remises à ⊤. Le rejet est ciblé, pas global —
    /// aujourd'hui `solve_interprocedural` jette **tout** (`:55`).
    Partial { summaries: Vec<S>, discarded: Vec<usize> },
}

/// Le solve par SCC.
///
/// # Terminaison
/// Chaque SCC est itérée au plus `max_rounds_per_scc` fois ; il y a au plus
/// `n` SCC ; donc `≤ n · max_rounds_per_scc` appels de `transfer`. Une SCC
/// d'un seul élément non récursif converge en **un** tour, ce qui est le cas
/// de la grande majorité d'un programme réel.
pub fn solve_by_scc<S, F>(
    cg: &CallGraph,
    max_rounds_per_scc: u32,
    bottom: impl Fn() -> S,
    transfer: F,
) -> SummaryOutcome<S>
where
    S: Clone + PartialEq,
    F: Fn(usize, &[S]) -> S;
```

**Invariants.** L'ordonnancement par SCC ne change pas le point fixe (théorème
standard du fixpoint chaotique) mais change le **coût** : une chaîne d'appels
profonde converge en un passage au lieu de `profondeur` tours globaux. Le rejet
partiel est plus précis que le rejet global actuel et strictement aussi sain.

**Sites adoptants.** `hir_analyses/relational/whole_program.rs` ;
`hir_analyses/call_graph.rs` (qui construit déjà le graphe) ;
`hir_analyses/may_throw.rs` (aujourd'hui `propagate` sur les arêtes inverses —
correct, mais l'ordre SCC lui donnerait la récursivité gratuitement) ;
`hir_analyses/termination/` (qui a besoin de `recursive()`).

---

### M8 — `provenance` : un fait proven porte qui l'a prouvé

**Problème.** Le kernel rend des booléens et des `i128`. Quand `discharge` rend
`false`, l'appelant ne sait pas **quelle** moitié a manqué (il a `Verdict`, bien)
ni **pourquoi** (quel store, quel chemin, quel plafond). Côté HIR, `Stamped<T>`
existe déjà (`crates/0-base/axle_hir/src/stamp.rs`, §P1 de l'audit racine) mais
**aucun champ ne le porte** — et le kernel, qui est la source des faits, n'a
aucune notion de provenance.

**API proposée** — `provenance.rs` (nouveau, racine du crate) :

```rust
/// Pourquoi une réponse vaut ce qu'elle vaut — en vocabulaire **kernel**,
/// donc sans aucune notion Axle. Le caller mappe ses passes sur `SourceTag`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// Prouvé par le store d'intervalles, sur cette clé.
    Interval { key: u32, source: SourceTag },
    /// Prouvé par le store relationnel, en `hops` sauts.
    Relational { hops: u32 },
    /// Les deux stores ensemble : ni l'un ni l'autre ne suffisait.
    Composed,
    /// Non prouvé : aucun store ne borne la paire.
    Unbounded { hi: u32, lo: u32 },
    /// Non prouvé : le budget de sauts a été épuisé avant d'atteindre la cible
    /// — la réponse aurait pu être différente avec un budget plus large.
    HopBudgetExhausted { hi: u32, lo: u32, budget: u32 },
    /// Non prouvé : l'état est contradictoire (⊥) et le kernel refuse la
    /// décharge vacueuse (cf. P0-8).
    RefusedVacuous { key: u32 },
    /// Non prouvé : le solve n'a pas convergé.
    SolveCapped { rounds: u32 },
}

/// Une valeur avec sa justification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Proven<T> { pub value: T, pub why: Why }

impl<T> Proven<T> {
    pub fn value(&self) -> &T;
    pub fn why(&self) -> Why;
    /// Compose deux justifications : `Composed` quand elles diffèrent.
    pub fn compose<U, V>(self, other: Proven<U>, f: impl FnOnce(T, U) -> V) -> Proven<V>;
}

/// La version traçante de [`crate::bounds::verdict`]. La version booléenne
/// reste, implémentée par-dessus, pour que le chemin chaud ne paie rien.
pub fn verdict_traced(o: &Obligation, s: Stores<'_>, max_hops: u32)
    -> (Verdict, Why, Why);   // (verdict, why_upper, why_lower)
```

**Pourquoi c'est un moteur et pas du confort.** `HopBudgetExhausted` distingué
d'`Unbounded` change ce qu'un consommateur peut faire : le premier justifie de
relancer avec un budget plus large sur *cette* obligation, le second dit que
c'est inutile. Aujourd'hui les deux rendent `POS_INF` et sont indiscernables
(`relational/mod.rs:137`, `bounds.rs:306`). De même `SolveCapped` contre
`RefusedVacuous` : un est un problème de latence, l'autre un état mort.

**Sites adoptants.** `hir_analyses/relational/trace.rs` (qui trace déjà les
`ScaleOutcome` et les `Verdict` — il recevrait la vraie information au lieu de la
reconstruire) ; les diagnostics « ce check n'a pas pu être éliminé parce que… » ;
et le `Stamped<T>` du HIR, qui obtiendrait enfin une `Reason` calculée plutôt que
choisie.

---

### M9 — `KernelError` : un type d'erreur, zéro `panic`, zéro `let _ =`

**Problème.** Quatre types d'échec sans parenté (`CfgError` `cfg.rs:29`,
`OrderError` `pass.rs:66`, `NoEnclosingLoop` `structured.rs:68`, `ScaleOutcome`
`zone.rs:172`), deux erreurs avalées (`structured.rs:161`, `:175`), cinq
indexations nues qui paniquent (P0-2..P0-6), et un `debug_assert` qui devient une
division par zéro en release (P0-6). Le crate affirme être infaillible
(`cfg.rs:26`) sans qu'aucun type ne le porte.

**API proposée** — `error.rs` (nouveau, racine) :

```rust
/// Toute façon dont une opération du kernel peut refuser. Un seul type, parce
/// qu'un caller qui compose plusieurs moteurs doit pouvoir propager par `?`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum KernelError {
    /// Un index de nœud hors de `[0, node_count)`.
    NodeOutOfRange { node: usize, node_count: usize, op: &'static str },
    /// Un saut sans boucle englobante.
    JumpOutsideLoop { jump: Jump },
    /// Une fermeture de boucle qui ne correspond pas à l'ouverture.
    LoopFrameMismatch { expected_depth: usize, actual_depth: usize },
    /// Un `requires` non satisfait dans une table de passes.
    ScheduleMissingRequire { pass: &'static str, missing: &'static str },
    /// Un label de passe déclaré deux fois.
    ScheduleDuplicateLabel { label: &'static str },
    /// Un paramètre hors du domaine où la relation tient (`k < 1`, `c < 0`
    /// pour une mise à l'échelle affine).
    OutOfDomain { what: &'static str, got: i128 },
    /// Un état de contrainte contradictoire, refusé plutôt que lu comme une
    /// preuve vacueuse (cf. P0-8).
    ContradictoryState { key: u32 },
    /// Un solve qui n'a pas atteint son point fixe dans le budget.
    NotConverged { rounds: u32, budget: u32 },
    /// Une violation de monotonie détectée en debug.
    NonMonotone { node: usize, round: u32 },
}

impl std::fmt::Display for KernelError { /* message via `msg::*` */ }
impl std::error::Error for KernelError {}

/// Les messages, centralisés — le pendant kernel de
/// `axle_codegen::error::msg` (CONV-008).
pub mod msg {
    pub const NODE_OUT_OF_RANGE: &str = "…";
    pub const JUMP_OUTSIDE_LOOP: &str = "…";
    // …
}
```

Et les constantes, aujourd'hui inexistantes côté kernel (chaque plafond est un
argument d'appel) :

```rust
/// Les valeurs par défaut que le kernel **recommande**, en un endroit, pour
/// qu'un caller n'ait pas à en inventer.
pub mod defaults {
    /// Budget de sauts d'une requête de différence : au-delà, l'ajout de
    /// précision est marginal et le coût linéaire.
    pub const DIFF_MAX_HOPS: u32 = 8;
    /// Tours avant que le widening n'entre en jeu.
    pub const WIDEN_DELAY: u32 = 16;
    /// Sentinelle « pas de dominateur calculé » (aujourd'hui `UNDEF`,
    /// `dominators.rs:53`, privé).
    pub const NO_IDOM: usize = usize::MAX;
}
```

**Invariants.** Après M9 : `grep -n 'let _ =' src/` du kernel rend zéro ;
`grep -nE '\[[a-z_]+\]' ` sur les indexations de slice ne rend que des accès
prouvés en borne par le type (`BuiltCfg`) ; `debug_assert!` n'est plus la seule
défense d'aucune précondition.

---

## Schéma d'architecture cible

```
╔══════════════════════════════════════════════════════════════════════════════╗
║  L2  axle_sema  —  LA POLITIQUE : quoi analyser, dans quel ordre,            ║
║                    ce qu'un fait veut dire                                   ║
╚══════════════════════════════════════════════════════════════════════════════╝
   │
   │  ADAPTATEURS (côté sema, minces — traduisent HIR ↔ vocabulaire kernel)
   │  ┌──────────────────┬──────────────────┬──────────────────┐
   │  │ HirStmt/Expr     │ Term → u32       │ pass label       │
   │  │  → Shape<N>      │  (KeyIntern<T>)  │  → PassEntry     │
   │  └────────┬─────────┴────────┬─────────┴────────┬─────────┘
   ▼           ▼                  ▼                  ▼
╔══════════════════════════════════════════════════════════════════════════════╗
║  L0  axle_sema_kernel  —  LE MÉCANISME : agnostique, infaillible, testé      ║
╠══════════════════════════════════════════════════════════════════════════════╣
║                                                                              ║
║  ┌── ORDONNANCEMENT ─────────────────────────────────────────────┐          ║
║  │  pass::Schedule ──try_new──▶ ordre validé ──run──▶ passes      │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
║                                                                              ║
║  ┌── CONSTRUCTION DE GRAPHE ─────────────────────────────────────┐           ║
║  │                                                                │          ║
║  │   ★M1  graph::build::StructuredBuilder<N>                     │          ║
║  │          │  step(Frontier, Shape<N>) -> Result<Step>          │          ║
║  │          │  open_loop / close_loop_with  (Result, pas `let _`) │          ║
║  │          ▼                                                     │          ║
║  │        graph::structured::StructuredCfg<N>   (pile de boucles) │          ║
║  │          ▼                                                     │          ║
║  │        graph::cfg::CfgGraph<N>               (preds + payload) │          ║
║  │          ▼                                                     │          ║
║  │        BuiltCfg<N>  ◀── INVARIANT : tout pred < node_count     │          ║
║  │          │                                                     │          ║
║  │          ├──▶ ★M5 dominance::DomTree ─▶ DomFrontier            │          ║
║  │          │                            ─▶ PostDomTree            │          ║
║  │          │                            ─▶ LoopForest             │          ║
║  │          └──▶ ★M6 region::regions_of ─▶ invariant_entities      │          ║
║  │                                       ─▶ executes_every_iter    │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
║                                                                              ║
║  ┌── POINTS FIXES ───────────────────────────────────────────────┐           ║
║  │  ★M3 worklist::solve_forward(BuiltCfg, ForwardPlan)            │          ║
║  │        └─▶ Solved::{Converged | Capped | NonMonotone}          │          ║
║  │  ★M3 worklist::propagate_bounded   (univers borné)             │          ║
║  │  ★M3 worklist::grow_worklist       (O(V+E) au lieu de O(n²))   │          ║
║  │      gfp::refine_greatest_fixpoint{,_batch}                    │          ║
║  │      loop_invariant::assume_verify_loop_invariants             │          ║
║  │  ★M7 interproc::solve_by_scc(CallGraph)                        │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
║           │ générique sur                                                    ║
║           ▼                                                                  ║
║  ┌── TREILLIS & DOMAINES ────────────────────────────────────────┐           ║
║  │  lattice::Lattice   (bottom = identité du join — À TENIR, P1-5)│          ║
║  │  lattice::Lifted<L> (le ⊥ d'atteignabilité)                    │          ║
║  │  lattice::MapLattice<K,V> (canonique-⊤, BTreeMap déterministe) │          ║
║  │                                                                │          ║
║  │  interval::Interval  ── constructeur privatisé (P1-1)          │          ║
║  │  relational::Dbc = MapLattice<DiffKey, MaxBound>               │          ║
║  │      ├─ relax_from / query_diff  (Bellman–Ford hop-capé)       │          ║
║  │      ├─ zone::{tighten,forget,eliminate,shift,pin,scale}       │          ║
║  │      └─ summary::{summarize,rename,tighten_into,close_over}    │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
║           │ les deux ensemble                                                ║
║           ▼                                                                  ║
║  ┌── LA QUESTION, POSÉE UNE FOIS ────────────────────────────────┐           ║
║  │  bounds::discharge / verdict   (0 ≤ index < bound)              │          ║
║  │       ▲                      ▲                                  │          ║
║  │       │ diff_ub = min(       │                                  │          ║
║  │       │   relational,        │  ★M2 FactStore alimente          │          ║
║  │       │   intervalles )      │      Stores::intervals            │          ║
║  │  ★M8  └─▶ Proven<T> { value, why }                             │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
║                                                                              ║
║  ┌── TRANSVERSE ─────────────────────────────────────────────────┐           ║
║  │  ★M9 error::KernelError   (un type, `?`-propageable)           │          ║
║  │  ★M9 error::msg::*        (messages centralisés)               │          ║
║  │  ★M9 defaults::*          (les plafonds recommandés)           │          ║
║  │      scope::ScopeStack<K,V>  (+ ScopeGuard RAII)               │          ║
║  │  ★M4 relational::KeyIntern<T>  (+ intern_all tout-ou-rien)     │          ║
║  └────────────────────────────────────────────────────────────────┘          ║
╚══════════════════════════════════════════════════════════════════════════════╝

LÉGENDE
  ★Mn        moteur à créer ou à compléter (voir §Moteurs manquants)
  ──▶        « alimente » / « produit »
  ◀──        invariant garanti par le type à cet endroit
  │ générique sur   le moteur du dessus ne connaît pas le domaine du dessous
  ADAPTATEUR côté sema : la seule couche qui connaît le HIR
```

**Direction des dépendances.** Toutes les flèches descendent. Aucun type L0 ne
nomme un type Axle (R-09, gate `tools/watchdogs/check_l0_purity.sh`). Les
nouvelles API respectent cette contrainte **par construction** : `Shape<N>` est
générique sur le payload, `SourceTag`/`Why` sont des étiquettes opaques,
`CallGraph` est un `Vec<Vec<usize>>`, `Region` un ensemble d'indices. Aucune
n'importe `HirProgram`.

---

## Plan algorithmique

Arbre d'appel complet de la cible, chaque cas nommé. Ce que sema appelle est
préfixé `sema:` ; tout le reste est kernel.

```
sema: analyze_with_opts(program, opts)
│
├─ 1. sema: SemaPipeline (étages 0..6)
│  └─ pass::Schedule::try_new(entries)                      → Result<_, KernelError>
│     ├─ CAS: table vide                                    → Ok (schedule inerte)
│     ├─ CAS: `requires` déclaré plus tard                  → Err(ScheduleMissingRequire)
│     ├─ CAS: `requires` inexistant                         → Err(ScheduleMissingRequire)
│     ├─ CAS: auto-`requires`                               → Err(ScheduleMissingRequire)
│     ├─ CAS: cycle mutuel a↔b                              → Err(ScheduleMissingRequire) sur a
│     ├─ CAS: label dupliqué                                → Err(ScheduleDuplicateLabel)
│     └─ CAS: ★NOUVEAU `requires` sur une passe gatée off   → Err(ScheduleGatedRequire)   [P1-7]
│     └─ Schedule::run(unit, sink, ctx, prof)
│        ├─ CAS: gate false                                 → passe ET hook sautés
│        └─ CAS: gate true                                  → timed(label, 2) puis on_ran
│
├─ 2. POUR CHAQUE fonction : construction du CFG            [★M1]
│  └─ graph::build::StructuredBuilder::<Payload>::new()
│     │
│     ├─ sema: descente du corps, frontière = Frontier::entry()
│     │  │
│     │  ├─ Shape::Leaf { payload }
│     │  │  └─ builder.step(&f, Leaf)                       → Ok(Continues(Frontier::at(id)))
│     │  │
│     │  ├─ Shape::Branch
│     │  │  ├─ builder.open_branch(&f, cond)                → Ok((then_f, else_f))
│     │  │  ├─ sema: descente du bras then                  → then_out
│     │  │  ├─ sema: descente du bras else                  → else_out
│     │  │  └─ builder.close_branch(&then_out, &else_out, join)
│     │  │     ├─ CAS: les deux bras vivants                → Frontier::union
│     │  │     ├─ CAS: un bras mort (return)                → l'autre seul
│     │  │     └─ CAS: les deux morts                       → Ok(Continues(dead)) [is_dead]
│     │  │
│     │  ├─ Shape::Loop
│     │  │  ├─ builder.open_loop(&f, header, g_true, g_false, exit_join)
│     │  │  │  ├─ CAS: un id hors borne                     → IMPOSSIBLE (mintés ici)
│     │  │  │  └─ → Ok(LoopHandle { header, exit_join, depth })
│     │  │  │     INVARIANT: exit_join ≠ g_false            [break ne porte pas ¬c]
│     │  │  ├─ sema: descente du corps depuis g_true        → body_out
│     │  │  └─ builder.close_loop_with(handle, &body_out)
│     │  │     ├─ CAS: body_out vide (corps qui return)     → pas d'arête de retour,
│     │  │     │                                              header non-widening
│     │  │     ├─ CAS: profondeur ≠ celle du handle         → Err(LoopFrameMismatch)  [P0-7]
│     │  │     └─ CAS: nominal                              → Ok(Frontier::at(exit_join))
│     │  │
│     │  ├─ Shape::Jump(Break|Continue)
│     │  │  ├─ CAS: pas de boucle englobante                → Err(JumpOutsideLoop)   [P0-7]
│     │  │  │      sema: BAILE LA FONCTION (tous les checks restent)
│     │  │  ├─ CAS: frontière vide (code mort)              → Ok(Terminated), rien câblé
│     │  │  └─ CAS: nominal                                 → toutes les arêtes câblées
│     │  │                                                     ou Err — jamais `let _`
│     │  │
│     │  ├─ Shape::Terminator                               → Ok(Terminated) + record_exits
│     │  │
│     │  └─ Shape::Unmodellable { reason }                  → Err(Unmodellable)
│     │        sema: BAILE LA FONCTION
│     │
│     └─ builder.finish()                                   → BuiltCfg<Payload>
│        INVARIANT SORTIE: ∀ b, ∀ p ∈ preds[b] : p < preds.len()
│        CAS: aucun nœud poussé                             → BuiltCfg vide, inerte
│
├─ 3. DÉRIVÉS DU GRAPHE                                     [★M5]
│  ├─ BuiltCfg::widen_at()  = dataflow::back_edge_targets(preds)
│  │  └─ CAS: auto-boucle (p == node)                       → EST une arête de retour
│  ├─ BuiltCfg::dominators(entry) = DomTree::from_preds
│  │  ├─ CAS: graphe vide                                   → arbre inerte
│  │  ├─ CAS: entry >= n                                    → arbre inerte
│  │  ├─ CAS: bloc non atteignable                          → idom None, reachable false
│  │  ├─ CAS: CFG irréductible                              → idom = entry pour les 2 têtes
│  │  ├─ CAS: pred hors borne                               → IMPOSSIBLE (BuiltCfg)  [P0-4]
│  │  └─ CAS: chaîne profonde (5000)                        → DFS itératif, pas de stack overflow
│  ├─ DomFrontier::of(preds, &tree)                         → Cytron, O(E + |DF|)
│  │  └─ CAS: pas de merge                                  → toutes les frontières vides
│  ├─ PostDomTree::from_preds(preds, exits)
│  │  ├─ CAS: aucune sortie atteignable (boucle infinie)    → arbre vide, post_dominates
│  │  │                                                        false partout sauf réflexif
│  │  └─ CAS: plusieurs sorties                             → sortie virtuelle unique
│  └─ LoopForest::of(preds, &tree)
│     ├─ CAS: arête de retour dont la cible ne domine pas   → irreducible_edges, PAS une boucle
│     ├─ CAS: boucles imbriquées                            → parent renseigné
│     └─ CAS: plusieurs latches sur un header               → un seul NaturalLoop, latches: Vec
│
├─ 4. POINT FIXE PAR FONCTION                               [★M3]
│  └─ worklist::solve_forward(&built, &ForwardPlan { entry, init, meet, widen,
│                                                    transfer, spec })
│     │  spec.lattice_height ⇒ borne PROUVÉE = n·(h+1)
│     ├─ init de chaque nœud = Lifted::Unreached (le vrai ⊥)
│     ├─ worklist seedée avec les nœuds sans prédécesseur
│     ├─ POUR CHAQUE nœud dépilé :
│     │  ├─ in_state :
│     │  │  ├─ CAS: aucun prédécesseur                      → plan.entry
│     │  │  ├─ CAS: prédécesseur hors borne                 → IMPOSSIBLE (BuiltCfg)  [P0-2/3]
│     │  │  └─ CAS: meet(node, &[(pred, state)])            → le caller VOIT la provenance
│     │  │        └─ meet_pinned si le caller veut épingler avant de joindre
│     │  ├─ cand = transfer(node, &in_state)
│     │  ├─ CAS: round >= widen_delay ET widen_at[node]     → next = widen(node, prev, cand)
│     │  │        └─ widen_pinned si le caller réaffirme un fait vérifié ailleurs
│     │  ├─ CAS: sinon                                      → next = cand
│     │  ├─ DEBUG: si next ⋣ prev                           → Solved::NonMonotone
│     │  └─ CAS: next ≠ prev                                → écrire + enfiler les successeurs
│     ├─ CAS: worklist vide                                 → Solved::Converged
│     └─ CAS: budget de latence épuisé                      → Solved::Capped
│           └─ must-analysis: .trusted() rend None ⇒ TOUS les checks restent
│
├─ 5. INVARIANTS DE BOUCLE (co-inductif)
│  └─ loop_invariant::assume_verify_loop_invariants(n, max_rounds, solve)
│     ├─ CAS: n == 0                                        → fixpoint vacu, 0 solve
│     ├─ POUR CHAQUE tour: solve(assumed)
│     │  ├─ le solve lit in_state_from(.., EdgeKind::Entry) → CAS DE BASE (chemin d'entrée seul)
│     │  ├─ le solve lit in_state_from(.., EdgeKind::Back)  → ÉTAPE INDUCTIVE (latch seul)
│     │  │  └─ CAS: sélection Back vide                     → ⊥, JAMAIS entry  [structured.rs]
│     │  ├─ CAS: solve rend None (non convergé)             → untrusted, tout droppé, PAS de retry
│     │  ├─ CAS: verdicts plus courts que n                 → non vérifié = droppé (fail-closed)
│     │  └─ CAS: budget dépassé                             → over_budget, tout droppé
│     └─ INVARIANT SORTIE: tout survivant a été vérifié SOUS l'ensemble rendu
│
├─ 6. DÉCHARGE DES OBLIGATIONS                              [★M2 + ★M8]
│  └─ POUR CHAQUE accès indexé :
│     └─ bounds::verdict_traced(&obligation, Stores { intervals, diffs }, max_hops)
│        ├─ upper_holds : index − bound ≤ limite
│        │  ├─ CAS: Bound::Key(len)                         → diff contre len
│        │  ├─ CAS: Bound::Const(n)                         → diff contre κ0 (car x − κ0 = x)
│        │  └─ index_ub
│        │     ├─ CAS: pas de shift                         → diff_ub(base, lo)
│        │     └─ CAS: shift                                → sum_ub = min des DEUX splits
│        ├─ lower_holds : κ0 − (base + shift) ≤ off
│        │  └─ CAS: shift                                   → somme des deux planchers
│        │        LICITE parce que upper_holds fournit le co-plafond
│        ├─ diff_ub(hi, lo) = min(relationnel, intervalles)
│        │  ├─ CAS: hi == lo                                → 0
│        │  ├─ CAS: intervalle ⊥ sur hi ou lo               → POS_INF (refus vacueux)
│        │  ├─ CAS: ★NOUVEAU relationnel ⊥ / cycle négatif  → POS_INF (refus vacueux)  [P0-8]
│        │  ├─ CAS: intervalle non borné d'un côté          → POS_INF de ce côté
│        │  ├─ CAS: budget de sauts épuisé                  → Why::HopBudgetExhausted
│        │  └─ CAS: les deux bornent                        → min, Why::Composed
│        └─ RÉSULTAT: (Verdict { upper, lower }, why_upper, why_lower)
│           ├─ CAS: proven()                                → sema stampe BoundsCheckPolicy::Elide
│           └─ CAS: !proven()                               → le check RESTE + why pour le trace
│
└─ 7. RÉSUMÉS INTERPROCÉDURAUX                              [★M7]
   └─ interproc::solve_by_scc(&call_graph, max_rounds_per_scc, bottom, transfer)
      ├─ cg.sccs()  (Tarjan itératif, ordre topologique inverse)
      │  ├─ CAS: graphe acyclique                           → chaque SCC = 1 procédure,
      │  │                                                     1 tour chacune
      │  ├─ CAS: auto-récursion                             → SCC de taille 1, marquée récursive
      │  └─ CAS: récursion mutuelle                         → SCC de taille k, itérée
      ├─ POUR CHAQUE SCC en ordre :
      │  ├─ POUR CHAQUE tour: transfer(id, summaries)
      │  │  └─ le caller: rename(summary_appelé, map) puis tighten_into(état)
      │  ├─ CAS: stable                                     → SCC convergée
      │  └─ CAS: budget épuisé                              → SCC + ses dépendants → ⊤
      │                                                        (rejet CIBLÉ, pas global)
      └─ RÉSULTAT: SummaryOutcome::{Converged | Partial { discarded }}
```

---

## Tests à écrire

Deux familles : les **tests de régression P0** (chacun doit échouer sans le
correctif — c'est la doctrine du dépôt, « a test must be shown to fail without
the fix ») et les **tests de propriété** (invariant vérifié sur un ensemble
généré, pas sur un exemple choisi).

### Régression des huit P0

| Test | Fichier | Ce qu'il verrouille |
|---|---|---|
| `test_cfg_push_with_an_out_of_range_pred_is_refused_not_stored` | `graph/cfg.rs` | P0-1 — `push` valide `entry_preds` ; sans le fix, l'index est stocké et le graphe ment |
| `test_cfg_add_edge_validates_the_source_not_only_the_target` | `graph/cfg.rs` | P0-1 — `from` est vérifié comme `node` |
| `test_forward_dataflow_with_an_out_of_range_pred_returns_instead_of_panicking` | `dataflow/forward.rs` | P0-2 — sans le fix : panic d'indexation |
| `test_forward_dataflow_widened_with_an_out_of_range_pred_returns_instead_of_panicking` | `dataflow/forward.rs` | P0-3 — idem sur le chemin chaud |
| `test_domtree_with_an_out_of_range_pred_returns_instead_of_panicking` | `graph/dominators.rs` | P0-4 — `idom[p]` gardé |
| `test_nodes_on_cycle_with_an_out_of_range_edge_returns_instead_of_panicking` | `dataflow/mod.rs` | P0-5 — `succ[n]` gardé |
| `test_scale_bound_with_a_zero_multiplier_is_refused_not_a_division_by_zero` | `relational/zone.rs` | P0-6 — **doit tourner en release** (`cargo test --release`), sinon le test ne prouve rien |
| `test_scale_bound_with_a_negative_offset_is_refused` | `relational/zone.rs` | P0-6 — l'autre `debug_assert` |
| `test_jump_reports_an_uncablable_edge_instead_of_dropping_it` | `graph/structured.rs` | P0-7 — `jump` rend `Err` |
| `test_close_loop_reports_a_lost_back_edge_instead_of_dropping_it` | `graph/structured.rs` | P0-7 — **le pire** : sans le fix la boucle devient du code droit |
| `test_open_loop_with_an_unpushed_header_is_refused` | `graph/structured.rs` | P0-7 — l'origine du drop silencieux |
| `test_discharge_reads_a_contradictory_diff_store_as_unproven_not_as_proof` | `bounds/tests.rs` | P0-8 — le pendant exact de `test_discharge_reads_an_empty_interval_as_unproven_not_as_unreachable` (`:890`), qui manque côté relationnel |
| `test_discharge_reads_a_negative_cycle_as_unproven` | `bounds/tests.rs` | P0-8 — la voie *atteignable* du ⊥ relationnel |

### Régression des P1

| Test | Fichier | Ce qu'il verrouille |
|---|---|---|
| `test_interval_range_cannot_be_built_crossed` | `interval/mod.rs` | P1-1 — le constructeur est le seul chemin ; le variant `Range` devient non-publiquement-constructible |
| `test_diff_ub_of_a_crossed_interval_is_unproven` | `bounds/tests.rs` | P1-1 — la conséquence en aval, tant que la privatisation n'est pas faite |
| `test_propagate_bounded_terminates_on_an_unbounded_successor_relation` | `dataflow/worklist.rs` | P1-2 — sans la borne, ce test **ne termine pas** |
| `test_grow_worklist_matches_grow_fixpoint_on_every_dependency_graph` | `dataflow/worklist.rs` | P1-3 — la version rapide donne le même point fixe |
| `test_meet_all_of_a_singleton_map_lattice_is_that_map` | `dataflow/lattice.rs` | P1-5 — **échoue aujourd'hui** : rend ⊤ |
| `test_lattice_bottom_is_the_join_identity_for_every_impl` | `dataflow/lattice.rs` | P1-5 — le contrat du trait, vérifié sur chaque impl |
| `test_schedule_rejects_a_requires_on_a_pass_that_is_gated_off` | `pass.rs` | P1-7 |
| `test_record_exit_is_linear_in_the_number_of_exits` | `graph/structured.rs` | P1-8 — via un compteur d'opérations, pas un chrono |
| `test_interval_rem_const_by_an_infinite_divisor_is_sound` | `interval/transfers.rs` | branche `:176-182`, aujourd'hui non testée |
| `test_interval_all_ones_cover_saturates_at_the_top_bit` | `interval/mod.rs` | branche `:281`, aujourd'hui non testée |

### Tests de propriété (invariants sur graphes générés)

Le kernel a déjà quatre oracles brute-force exemplaires (dominance sur tous les
digraphes à 3 et 4 nœuds `dominators.rs:456`,`:461` ; `nodes_on_cycle` et
`propagate` sur tous ceux à 3 nœuds `dataflow/mod.rs:755`,`:768` ; GFP contre
sous-ensembles clos `gfp.rs:169` ; `query_diff` contre tous les petits DAG
`relational/tests.rs:249`). Les propriétés manquantes :

| Propriété | Fichier | Générateur | Oracle |
|---|---|---|---|
| `prop_built_cfg_preds_are_always_in_range` | `graph/build.rs` | séquences aléatoires de `Shape` (y compris `Jump` hors boucle, frontières mortes, boucles imbriquées) | `∀b,∀p ∈ preds[b] : p < len` |
| `prop_break_never_reaches_the_guard_false_node` | `graph/build.rs` | tous les nids de boucles ≤ 3 niveaux avec `break`/`continue` à chaque niveau | le nœud `guard_false` n'a jamais un latch comme prédécesseur |
| `prop_a_missing_back_edge_never_proves_more_than_the_full_graph` | `dataflow/worklist.rs` | pour chaque petit CFG, comparer le solve avec et sans une arête de retour | le solve **sans** l'arête prouve `⊒` — verrouille la direction du conservatisme de P0-7 |
| `prop_solve_forward_converges_within_the_proven_bound` | `dataflow/worklist.rs` | tous les CFG ≤ 4 nœuds × un treillis de hauteur connue | `rounds ≤ n·(h+1)` |
| `prop_solve_forward_result_is_visit_order_independent` | `dataflow/worklist.rs` | idem, en permutant l'ordre de la worklist | même état final (le point fixe chaotique) |
| `prop_non_monotone_transfer_is_reported_not_looped` | `dataflow/worklist.rs` | transferts aléatoires non monotones | `Solved::NonMonotone`, jamais de boucle |
| `prop_dom_frontier_matches_the_definition` | `graph/dominance/frontier.rs` | tous les digraphes à 4 nœuds | `b ∈ DF(a)` ⟺ `a` domine un préd de `b` et `a` ne domine pas strictement `b` |
| `prop_post_dominance_is_dominance_on_the_reversed_graph` | `graph/dominance/post.rs` | tous les digraphes à 4 nœuds avec sorties marquées | égalité avec `DomTree` du graphe inversé |
| `prop_natural_loops_are_closed_under_predecessors_inside` | `graph/dominance/loops.rs` | tous les digraphes à 4 nœuds | tout nœud du corps a tous ses préds dans le corps ∪ {header} |
| `prop_irreducible_back_edges_are_reported_never_absorbed` | `graph/dominance/loops.rs` | le CFG irréductible de `dominators.rs:301` généralisé | `irreducible_edges` non vide, aucun `NaturalLoop` sur ces arêtes |
| `prop_invariant_entities_is_closed_under_dependency` | `dataflow/region.rs` | régions et graphes de dépendance aléatoires | une entité invariante n'a aucune dépendance écrite dans la région |
| `prop_solve_by_scc_equals_the_global_fixpoint` | `interproc/mod.rs` | graphes d'appels aléatoires (cycles inclus) | même vecteur de résumés que `solve_interprocedural` |
| `prop_discharge_is_sound_including_infeasible_stores` | `bounds/tests.rs` | grille de stores **incluant** cycles négatifs et `MaxBound(NEG_INF)` | `discharge ⇒ false` sur tout store infaisable (l'oracle actuel est vacuement vrai — c'est la correction du trou) |
| `prop_fact_store_meet_is_order_independent` | `bounds/facts.rs` | permutations de dépôts multi-sources | même `Intervals` final |
| `prop_key_intern_all_is_all_or_nothing` | `relational/keys.rs` | lots de tailles variées contre des caps variés | soit toutes les clés, soit aucune modification |

### Ce qui manque à la couverture actuelle, fichier par fichier

| Fichier | `#[test]` | Trou de couverture |
|---|---|---|
| `interval/transfers.rs` | **0** | 329 lignes de production, **aucun module de test propre** ; couvert seulement depuis `interval/mod.rs`, donc les branches `rem_const(±∞)` (`:176`) et `bitor_mask` avec `hi == POS_INF` (`:281`) ne sont pas atteintes |
| `bounds.rs` | 0 (dans `bounds/tests.rs`) | Bien couvert ; manque le ⊥ relationnel (P0-8) |
| `relational/mod.rs` | 0 (dans `relational/tests.rs`) | Manque `row_bound` sur une source touchée par un cycle négatif (comportement documenté `:209-211`, non testé) |
| `graph/cfg.rs` | 8 | Manque tout `push` malformé (P0-1) et `CfgError::Display` |
| `graph/structured.rs` | 10 | Manque tous les chemins d'échec d'arête (P0-7) et l'ordre `close_frame`/`close_loop` |
| `graph/dominators.rs` | 10 | Excellent (2 oracles exhaustifs) ; manque `intersect` isolé et le pred hors borne (P0-4) |
| `dataflow/forward.rs` | 9 | Manque les preds hors borne dans les deux solveurs (P0-2/3) et un solve `MapLattice` nu (P1-5) |
| `dataflow/lattice.rs` | 19 | Excellent ; manque le contrat `bottom` = identité (P1-5) |
| `pass.rs` | 11 | Manque le `requires` × `gate` (P1-7) |
| `relational/zone.rs` | 19 | Manque `k == 0` / `c < 0` en release (P0-6) et l'explosion de `eliminate_key` |
| `relational/interproc.rs` | 5 | Le moteur n'a aucun consommateur ; à re-tester après M7 |

---

## Ordre de bataille

Six lots. Chacun se termine **vert** (fmt + clippy + `cargo test --workspace` +
tous les watchdogs + `test_watchdogs.sh` + `cargo test -p axle_cli --test
integration`) avant que le suivant commence.

---

### Lot 0 — les huit P0, sans changer une seule signature publique — **P0**

Le lot qui rend le kernel infaillible au sens littéral, sans toucher à ce que
sema appelle. Aucune migration côté sema.

1. `dataflow/forward.rs:176` et `:289` — `cur.get(p)` / `state.get(p)` +
   `filter_map`, exactement comme `:89`.
2. `graph/dominators.rs:93` — `idom.get(p).copied().unwrap_or(UNDEF)`, ou un
   pré-filtrage unique en tête de `from_preds`.
3. `dataflow/mod.rs:165`,`:172` — `succ.get(n)`.
4. `relational/zone.rs:224-230` — `ScaleOutcome::InvalidScaling { k, c }` en
   remplacement des deux `debug_assert` + garde `k >= 1` avant la division.
5. `bounds.rs:310-321` — refus symétrique du ⊥ relationnel.
6. `graph/cfg.rs:73` — `push` renvoie `Result`, valide `entry_preds` ;
   `add_edge` valide aussi `from`. **Casse la compilation** de 3 fichiers sema
   (`relational/cfg.rs`, `drop_insertion/local_cfg.rs`,
   `async_lowering/segments.rs`) — c'est voulu, chacun doit décider quoi faire
   d'un `Err` (réponse : bailer la fonction).
7. `graph/structured.rs:161`,`:175`,`:120` — `Result` partout, `open_loop`
   valide ses deux ids. Aucun consommateur à casser (0 usage).
8. Les 13 tests de régression P0 du §Tests, dont **deux qui doivent tourner en
   release** (`cargo test --release -p axle_sema_kernel scale_bound`).

**Critère de sortie.** `grep -n 'let _ = ' crates/2-sema/axle_sema_kernel/src/`
rend zéro. `grep -nE '^\s*debug_assert' ` ne rend plus aucune ligne qui garde
seule une précondition arithmétique.

---

### Lot 1 — `KernelError` + les constantes — **P1**

`error.rs` + `error::msg` + `defaults`. Absorbe `CfgError`, `OrderError`,
`NoEnclosingLoop` (les trois deviennent des variantes) ; `ScaleOutcome` reste
distinct (c'est un *résultat* à trois issues, pas une erreur). `From` impls pour
que `?` compose. Met à jour les rares sites sema qui matchent ces types
(`hir_shared/schedule_report.rs`, `hir_shared/mod.rs`).

---

### Lot 2 — `graph::build` (M1) et la migration des 4 builders — **P1**

Le plus gros lot, et celui qui paie le plus : il rend P0-1..P0-5 structurellement
impossibles (`BuiltCfg` porte l'invariant) et supprime les trois commentaires
« keep in step ». Ordre de migration : `local_cfg.rs` → `bounds_redundancy/scan.rs`
→ `relational/cfg.rs` → `async_lowering/segments.rs`. Chaque étape garde
l'intégration verte ; la 3ᵉ se fait avec les samples de bornes en garde.

Livre au passage : `prop_built_cfg_preds_are_always_in_range` et
`prop_break_never_reaches_the_guard_false_node`.

---

### Lot 3 — `dataflow::worklist` (M3) — **P1**

`FixpointSpec` / `Solved` / `ForwardPlan` / `solve_forward` /
`propagate_bounded` / `grow_worklist`. Migre `relational/flow.rs:293-317`
(le chemin chaud) en premier, avec mesure `--timings` avant/après — la worklist
sur un corps de 100 nœuds devrait diviser les recalculs par un facteur
proportionnel à la longueur des régions droites. Puis les trois fixpoints faits
main (`escape/collector`, `relational/nonneg`, `inline_trivial`) et les trois
`propagate` non bornés.

Résout P1-2, P1-3, P1-6 (le `ForwardPlan` remplace les 9 positionnels).

---

### Lot 4 — dominance complète (M5) + régions (M6) — **P2**

`DomFrontier`, `PostDomTree`, `LoopForest`, `regions_of`,
`invariant_entities`, `executes_every_iteration`. Unifie les deux calculs
d'invariance de boucle (`licm/invariance.rs`, `loop_invariant_divisor.rs`).
Éclate `graph/dominators.rs` en `graph/dominance/{tree,frontier,loops,post}.rs`.

---

### Lot 5 — les stores unifiés (M2) + `KeyIntern` piloté (M4) + provenance (M8) — **P2**

Le lot « un seul prouveur ». `FactStore` alimente `Stores::intervals`, qui est
vide depuis toujours (`relational/mod.rs:236`) ; mesurer combien de checks
tombent en plus. Les trois prouveurs de non-négativité deviennent un lecteur et
deux déposeurs. `KeyIntern` remplace `KeyMap`. `Proven<T>` / `Why` remontent la
provenance jusqu'au `Stamped<T>` du HIR, qui l'attend
(`crates/0-base/axle_hir/src/stamp.rs`).

---

### Lot 6 — interprocédural par SCC (M7) — **P2**

`CallGraph` + Tarjan itératif + `solve_by_scc`. Remplace le fixpoint global de
`whole_program.rs` et donne `recursive()` gratuitement à
`hir_analyses/termination/` et à `inline_trivial` (qui doit exclure les
récursifs). `nodes_on_cycle` (`O(V·(V+E))`) devient une projection de `sccs()`
(`O(V+E)`).

---

### Découpage des fichiers (CONV-017/018)

Aucun fichier de **production** ne dépasse 450 lignes aujourd'hui (le plus gros
est `relational/zone.rs` à 359). Deux fichiers **de test** dépassent —
`bounds/tests.rs` (1102) et `relational/tests.rs` (646) — mais
`tools/watchdogs/check_file_lengths.sh` ignore explicitement `*tests.rs`
(commentaire l.11-13), donc ce n'est pas une violation. C'est en revanche une
gêne de lecture : 1102 lignes pour un seul module de test rendent difficile de
voir quel cas dégénéré manque (c'est ainsi que P0-8 est passé).

Arborescence cible, **par thématique-action** :

```
crates/2-sema/axle_sema_kernel/src/
├── lib.rs                          surface + re-exports (+ Lifted, P2)
├── error.rs                    ★M9 KernelError + msg + defaults
├── provenance.rs               ★M8 Why / Proven<T> / SourceTag
│
├── ordonnancer/                    « faire tourner des passes dans l'ordre »
│   ├── mod.rs                      wiring
│   ├── schedule.rs                 Schedule + run          (ex-pass.rs, ~100)
│   └── order.rs                    try_new + validation    (~80)
│
├── construire/                     « assembler un graphe de flot »
│   ├── mod.rs
│   ├── cfg.rs                      CfgGraph (preds + payload)      (~150)
│   ├── structured.rs               StructuredCfg (pile de boucles) (~230)
│   ├── build.rs                ★M1 StructuredBuilder + Frontier + Shape (~300)
│   └── built.rs                ★M1 BuiltCfg (l'invariant de borne) (~120)
│
├── dominer/                        « prouver qu'un bloc précède un autre »
│   ├── mod.rs
│   ├── tree.rs                     DomTree + CHK           (ex-dominators.rs, ~210)
│   ├── frontier.rs             ★M5 DomFrontier (Cytron)    (~150)
│   ├── post.rs                 ★M5 PostDomTree             (~120)
│   └── loops.rs                ★M5 LoopForest + NaturalLoop (~200)
│
├── converger/                      « atteindre un point fixe »
│   ├── mod.rs
│   ├── lattice.rs                  Lattice / MapLattice / Lifted   (~330)
│   ├── forward.rs                  in_state / EdgeKind / meet_all  (~180)
│   ├── worklist.rs             ★M3 solve_forward + Solved + spec   (~280)
│   ├── sets.rs                     grow_worklist / propagate_bounded / nodes_on_cycle (~200)
│   ├── gfp.rs                      refine_greatest_fixpoint{,_batch} (~90)
│   ├── loop_invariant.rs           assume_verify_loop_invariants   (~150)
│   └── region.rs               ★M6 Region / invariant_entities     (~220)
│
├── borner/                         « ce que vaut une valeur »
│   ├── mod.rs
│   ├── interval.rs                 Interval, lattice, widen        (~290)
│   ├── transfers.rs                les transferts arithmétiques    (~330)
│   ├── transfers/tests.rs      ★P1-9 le module de test qui manque
│   └── narrow.rs                   les affinements de branche      (~120, ex-transfers)
│
├── relier/                         « ce que vaut une différence »
│   ├── mod.rs                      Dbc / DiffKey / MaxBound / query (~215)
│   ├── keys.rs                     KeyIntern (+ intern_all)         (~160)
│   ├── zone.rs                     tighten/forget/eliminate/shift   (~200)
│   ├── pin.rs                      pin_pairs / meet_pinned / widen_pinned (~160)
│   ├── scale.rs                    scale_bound + ScaleOutcome       (~120)
│   ├── summary.rs                  summarize/rename/tighten_into    (~120)
│   └── tests/                      éclatement de relational/tests.rs
│       ├── query.rs                query_diff / relax_from          (~200)
│       ├── zone.rs                 les transferts                   (~250)
│       └── properties.rs           les oracles brute-force          (~200)
│
├── prouver/                        « décharger une obligation »
│   ├── mod.rs                      Obligation / Stores / Verdict / discharge (~200)
│   ├── facts.rs                ★M2 FactStore / is_nonneg / upper_of (~180)
│   ├── diff_ub.rs                  le primitif partagé              (~120)
│   └── tests/                      éclatement de bounds/tests.rs
│       ├── compose.rs              intervalles × relationnel        (~250)
│       ├── shifted.rs              index à deux termes              (~250)
│       ├── vacuous.rs              les refus de ⊥ (les DEUX côtés)  (~250)
│       └── properties.rs           les oracles brute-force          (~350)
│
├── interproc/                  ★M7 « porter un fait à travers un appel »
│   ├── mod.rs                      CallGraph / sccs / solve_by_scc  (~200)
│   └── summary.rs                  instantiate_into / intersect     (~100)
│
└── scope.rs                        ScopeStack (+ ScopeGuard RAII)   (~200)
```

Les noms de dossiers sont des **actions** (`construire`, `dominer`,
`converger`, `borner`, `relier`, `prouver`, `ordonnancer`, `interproc`), pas des
types Rust — CONV-018. Un lecteur qui cherche « où est le widening » va dans
`converger/` ou `borner/`, pas dans « où sont les impls de `Interval` ».

**Note de compatibilité.** Un renommage de dossier casse tous les `use
axle_sema_kernel::graph::…` de sema. Le découpage se fait donc **dans le lot où
le module est déjà touché** (le lot 2 pour `construire/`, le lot 4 pour
`dominer/`, le lot 3 pour `converger/`), jamais en refactor isolé.

---

## Hors périmètre

Ce qui a été vu et **délibérément** laissé de côté, avec la raison.

- **`axle_codegen_kernel`.** L'autre crate L0. Même gate de pureté (R-09), même
  thèse probable de sous-pilotage (le CLAUDE.md mentionne `ElemGep`, `DenseMap`,
  `Diamond::seal` comme moteurs réécrits à la main) — mais hors de la tranche
  attribuée.
- **La politique de `axle_sema`.** Quelles passes, dans quel ordre, ce qu'un
  fait *veut dire* pour Axle : c'est le périmètre de `@architect` /
  `@planner`, pas celui d'un audit du moteur. Les sites sema ne sont cités ici
  que comme **adoptants** d'une API kernel, jamais évalués sur leur logique
  propre.
- **Les seuils numériques.** `REL_MAX_HOPS`, `REL_WIDEN_DELAY_BASE`,
  `REL_MAX_SOLVE_ROUNDS` sont bien dans `axle_common::limits` (CONV-007
  respecté, vérifié `relational/mod.rs:104`, `relational/flow.rs:292-293`).
  Leurs **valeurs** relèvent d'une campagne de mesure `--timings`, pas d'un audit
  de structure. Deux exceptions notées mais non instruites : `MAX_LOOP_ITERS = 8`
  (`hir_checks/ownership/flow/walk/branches.rs:54`) et `MAX_ITERATIONS = 3`
  (`hir_passes/inline_trivial/mod.rs:88`), locaux côté sema.
- **La qualité des diagnostics.** Le kernel n'émet aucun diagnostic utilisateur
  (il rend des valeurs) ; la traduction `KernelError` → `SemanticError` E0xxx est
  du ressort de `@diagnostics`.
- **La performance mesurée.** Les complexités annoncées ici sont **analytiques**
  (comptage d'opérations sur le code lu). Aucun benchmark n'a été lancé.
  `worklist` contre Jacobi, `sccs` contre le fixpoint global, `grow_worklist`
  contre `grow_fixpoint` : chacun doit être mesuré à son lot, pas cru sur parole.
- **Les tests d'intégration bout-en-bout.** `tests/samples/` et
  `crates/2-sema/axle_sema/tests/invariants.rs` sont le contrat exécutable du
  langage (CONV-034). Aucun n'a été lu, aucun ne doit bouger : les lots
  ci-dessus sont des refactors de mécanisme et le corpus est leur juge, pas leur
  objet.
- **La branche et les commits.** Aucun fichier de `crates/`, `tools/`, `tests/`
  n'a été modifié. Ce document est le seul écrit.
