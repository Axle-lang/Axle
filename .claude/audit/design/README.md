# `design/` — ce qui est conçu et pas construit

Une fiche ici est un **plan exécutable** : assez précis pour qu'un implémenteur
l'applique sans rouvrir la conception. Une idée qui n'en est pas encore là vit au ledger.

**Le statut est en tête de chaque plan, et c'est la première ligne à lire.** Aucun de
ceux-ci n'est construit en entier, et plusieurs ont vu une part de leur objet fermée
entre-temps par une autre route — un plan qui ignore ça fait reconstruire ce qui existe.

## Les plans

### `language/` — la surface que l'utilisateur écrit

| Plan | Objet | Statut |
|---|---|---|
| [`language/axle-concurrence-spec.md`](language/axle-concurrence-spec.md) | tâches avec pile, un seul `Task<T>`, un seul `await`, `Chan<T>` fermé par comptage de senders, `async fn` retiré | **en partie construit, sous d'autres noms** : les tâches avec pile et le verbe unique `await` existent, mais la poignée s'appelle `Future<T>` et `async fn` reste ; `Chan<T>` à senders comptés, `.within`, `TaskGroup`, non — et ce reste est bloqué sur deux fonctionnalités langage absentes (§16) |
| [`language/blocking-wait.md`](language/blocking-wait.md) | où va une attente : parquer la tâche, faire tourner la boucle du carrier, ou refuser — primitive par primitive | **construit, sauf l'attente fichier** (`§117`) : chaque primitive parque la tâche (`concurrency/wait/`), le propriétaire d'un verrou est la tâche ; le refus est sorti en `E0767`, `E0768` n'a jamais été alloué |
| [`language/native-thread.md`](language/native-thread.md) | le second handle : `Thread`, ses verbes `.join()` / `.isAlive()`, et pourquoi il ne s'`await` pas | **construit, sauf la porte d'abandon** : `SpawnRuntime`, `axle_thread_spawn` / `axle_thread_create` / `axle_thread_await` sont en place ; `Thread` est la seule classe-handle sans `__release` (§130) |
| [`language/remove-const-plan.md`](language/remove-const-plan.md) | `let` devient immuable par défaut, `let mut` apparaît, `const` local est retiré | plan seul, vérifié ligne à ligne contre la source ; **revirement** d'une décision antérieure, cf. son §0 |
| [`language/syntax-propositions-ouvertes.md`](language/syntax-propositions-ouvertes.md) | les 5 `PROP-XXX` que le balayage de cohérence laisse ouvertes — séparateur de champ, sous-motifs de variant, `?.` sur index/appel, `volatile`, `use` module-qualifié | description actionnable, aucune implémentation ; seule `volatile` porte encore une alternative à trancher |

### `annotations/` — le moteur d'annotations unifié (`axle_attr`)

Campagne de six rapports, [index ici](annotations/README.md). Thèse : trois mécanismes
disjoints transportent le même concept — *un fait nommé attaché à une déclaration*.
**Rien n'est construit**, et la campagne n'est pas inscrite au ledger : elle n'a jamais
été prise. Son en-tête dit lequel de ses griefs a été fermé entre-temps par une autre
route (l'ordonnancement est devenu une table).

### `tooling/` — ce qui entoure le compilateur

| Plan | Objet | Statut |
|---|---|---|
| [`tooling/INCREMENTAL_BUILD_18_05_2026.md`](tooling/INCREMENTAL_BUILD_18_05_2026.md) | système de queries à granularité `FunctionId` | une tranche grossière existe (`axle build --incremental`) ; la granularité fine, non |
| [`tooling/FUZZING_18_05_2026.md`](tooling/FUZZING_18_05_2026.md) | générateurs structurés, différentiel O0/O3, triage | les cibles octet-à-octet et les deux oracles de kernel tournent ; les quatre pièces de ce plan, non |
| [`tooling/LSP_MEMORY_HOVER_prepared.md`](tooling/LSP_MEMORY_HOVER_prepared.md) | hover de tier mémoire + inlay hints | **non construit, prémisses intactes, directement applicable** — le plus près d'être exécuté |
| [`tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) | le reste de la spec du serveur MCP | le serveur existe, son catalogue est `tools::list_json` ; l'empreinte déterministe (A2) et ce qui en dépend, non |
| [`tooling/AXLE_LLM_TOOLING_SPEC.md`](tooling/AXLE_LLM_TOOLING_SPEC.md) | sous-commandes `axle` d'analyse sémantique pour agents | draft, **aucune commande n'existe** |

### Plans de chantier — un par sujet

Sept plans vivent à la racine du dossier, un par sujet et sans sous-dossier.

| Plan | Objet | Statut |
|---|---|---|
| [`owned-collections.md`](owned-collections.md) | collections d'éléments **possédés** : `ArrayList<T>` / `HashMap<K,V>` / `HashSet<T>` gardent un `Shared<U>` sainement, jamais un élément de classe by-value ni un `own U` | **viable** — la moitié `Shared<U>` est dans l'arbre, l'autre non ; l'élément de classe by-value est refusé par `E0604` |
| [`trait-global-vtables.md`](trait-global-vtables.md) | remplacer le `switch` par site d'appel de la dispatch de trait par un **tableau de vtables global** indexé par tag | **bloqué** sur une identité RTTI stable entre unités (`bugs.md` §21.12) |
| [`codegen-transcriber-residue.md`](codegen-transcriber-residue.md) | reliquat « codegen transcrit » : alias de compatibilité `#[allow(unused_imports)]`, `coerce_numeric`, `LoopShape` | **viable** — les trois blocs sont toujours en place |
| [`codegen-unwind-consolidation.md`](codegen-unwind-consolidation.md) | une seule chaîne d'unwind **ordonnée** — `break_continue.rs` libère les FFI avant les unlocks de mutex, `throw.rs` fait l'inverse | **viable** |
| [`coverage-gap-hardening.md`](coverage-gap-hardening.md) | trois canaux d'échec silencieux : features non supportées **imbriquées**, plages nullables, largeur d'`array_storage` | **viable** — trois corrections locales |
| [`refinement-contracts.md`](refinement-contracts.md) | contrats de raffinement `@requires` / `@ensures` / `@effect` / `@non_null_when` | **viable, non exécuté** — la moitié *inférence* de la même machinerie existe (`axle_sema_kernel::relational`, les domaines) |
| [`inline-llvm-block.md`](inline-llvm-block.md) | `llvm<T>(…) { … }` — un bloc d'IR inline, là où la stdlib passe par libm/FFI | **viable, non exécuté** — rien du construit n'est dans l'arbre |

## L'arbitrage qui doit précéder `tooling/`

`AXLE_LLM_TOOLING_SPEC` et `AXLE_MCP_SERVER_FEATURE_SPEC` se recouvrent, et **personne
n'a tranché** : le dépôt sert déjà des agents par un serveur MCP, et la spec CLI propose
les mêmes capacités en sous-commandes. Une même capacité ne se construit pas deux fois.
Reprendre l'une sans répondre « cette famille est-elle une sous-commande ou un outil
MCP ? » garantit de la construire aux deux endroits. C'est une décision de produit, pas
de conception — elle appartient à [`../decisions/`](../decisions/README.md) le jour où
elle est prise.

La même question, sous une autre forme, précède `annotations/` : ce qui justifie le
moteur, c'est ce qu'il débloque (réflexion, ORM), et ça, c'est une décision de langage.
Sans elle, on construit un moteur pour un seul passager — les quatre annotations
actuelles marchent, mal, mais elles marchent.
