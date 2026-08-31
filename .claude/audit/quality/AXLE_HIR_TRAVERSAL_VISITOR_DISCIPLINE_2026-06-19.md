# Discipline de traversée HIR & usage du visitor — `sema`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : prévention de bugs (un walk partiel est une analyse partielle
> silencieuse) — moyenne.

Le parcours des branches en position valeur est fermé : `ControlFlowRef::for_each_branch`
est le classifieur unique, et les deux passes d'escape le disent explicitement en
commentaire au lieu de re-rouler la descente. Les trois watchdogs qui interdisent de
dupliquer le squelette de descente (`check_no_hir_stmt_walk_wildcard`,
`check_no_manual_full_hir_walk`, `check_no_kind_match_outside_dispatcher`) restent la
bonne approche et tiennent.

---

## 1. Le trou des walks à trois variantes de boucle

Les deux gates se complètent mais laissent une fenêtre : `check_no_hir_stmt_walk_wildcard`
exige l'énumération exhaustive à partir de **3** variantes, `check_no_manual_full_hir_walk`
ne rejette un walk complet qu'à partir de **4**. Un parcours qui couvre exactement
trois formes de boucle, sans bras `_`, passe donc les deux — et le compilateur ne dira
rien, parce qu'un `match` partiel sur un sous-ensemble est une intention légitime.

La classe de bug est précise : une analyse qui prétend « traiter toutes les boucles »
mais énumère `While` / `DoWhile` / `ForLoop` en oubliant `ForOf` rate silencieusement
les `for x of range`, et codegen lit alors un fait par défaut — potentiellement faux.
Le défaut n'est pas dans le `match`, il est dans l'écart entre ce que l'analyse croit
couvrir et ce qu'elle couvre.

Remède : un helper exhaustif dans `axle_hir` (`for_each_loop_body`) que les analyses
appellent au lieu d'énumérer chacune leur sous-ensemble. Ajouter une forme de boucle
casse alors **un** helper, et toutes les analyses en héritent. C'est ce que
`ControlFlowRef::for_each_branch` fait déjà pour les branches — le modèle existe, il reste
à l'appliquer aux boucles.

## 2. Les `matches!` porteurs d'une décision de sûreté

Un `matches!(…kind, …)` est généralement un test ponctuel bénin. Le cas à surveiller
est celui qui sert de **liste blanche exhaustive implicite** : « si c'est l'une de ces
formes, c'est sûr ; sinon on ignore ». Une variante oubliée y devient une décision de
sûreté prise par omission, invisible au compilateur comme au watchdog (qui ne regarde
que la forme du `match`, pas ce qu'on en fait). L'audit à faire est ciblé : les
`matches!` dont le résultat gouverne un échappement, une libération ou une élision de
garde.

## 3. La parité de descente entre `visit`, `visit_mut` et `rewrite`

Trois squelettes de descente coexistent dans `axle_hir/src/visitor/`. S'ils divergent —
un champ descendu par le walk immuable, oublié par le muable — une passe qui réécrit
rate un sous-arbre qu'une passe qui lit voit très bien. Tenir trois walks synchronisés
à la main sur un HIR à ~30 variantes de statement est fragile, et rien ne le vérifie.

Le minimum utile est un test de parité : sur un programme témoin couvrant toutes les
variantes, l'ensemble des `HirNodeId` visités par `walk_hir_*` et par
`walk_hir_*_mut` doit être identique. Une divergence de descente y devient un test
rouge, pas une passe qui rate un nœud sur trois.
