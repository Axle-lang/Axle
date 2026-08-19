# Reste à faire — prefetch de gather (branche `cachePrefetch`)

## Où on en est

Cinq commits, tous verts (fmt, clippy 0, `cargo test --workspace`, 35 watchdogs).
**Rien ne tourne encore** : la passe existe et est testée mais n'est pas
planifiée, donc aucun programme ne change.

| Commit | Contenu |
|---|---|
| `5bef7f8c6` | La mesure + le kernel `PrefetchSpec` + le bench `gather_sweep` (Axle + C++) |
| `38b36755c` | Le nœud `HirExprKind::Prefetch` + ses 26 décisions forcées + le lowering |
| `1509635dc` | `Addressing::Hint` — l'adresse d'un prefetch ne revendique pas `inbounds` |
| *(en cours)* | La passe `hir_passes::gather_prefetch` + 15 tests + `PREFETCH_DISTANCE` |

## Ce que la mesure a établi

- **Aucun déficit cache dans Axle** : courbes parallèles à C++ sur tout le
  balayage, et Axle devant au palier DRAM. Il n'y a rien à rattraper.
- Sur la forme `table[index[i]]`, un prefetch **coûte** sous le dernier niveau
  de cache et **rapporte** au-dessus, de magnitudes comparables.
- Le signe s'inverse au mur L3. `PREFETCH_DISTANCE = 128` est l'optimum, avec
  une plage plate autour.
- Un garde à l'exécution (`taille >= seuil`, calculé hors boucle) est **gratuit** :
  il suit le meilleur des deux à chaque taille. La fonctionnalité n'a donc pas
  besoin d'une taille connue à la compilation.

## Ce qui bloque la mise en service

**Le seuil est la taille du dernier niveau de cache de la machine qui
*exécute*, pas de celle qui compile.** Une constante gravée serait la machine de
dev inscrite dans le langage. Donc :

1. **Runtime** — `__axle_llc_bytes() -> i64`, calculé une fois et mis en cache.
   Le précédent est juste à côté : `simd_dispatch/cpu_features.rs` interroge
   déjà la machine par `cpuid` au démarrage. Sur Windows,
   `GetLogicalProcessorInformationEx` est plus simple et marche chez les deux
   fondeurs. Prévoir un repli si la requête échoue.
2. **ABI** — le symbole dans `axle_common::abi::symbol`, à côté de `SIMD_INIT`.
3. **Codegen** — dans `hir_codegen/mem/prefetch.rs`, envelopper l'émission :
   `if (len(table) * sizeof(elem) >= __axle_llc_bytes()) { prefetch(addr) }`.
   Déclarer l'appel `readnone nounwind speculatable` pour que LICM le hisse hors
   de la boucle. Les blocs de base se font comme pour `Ternary` / `LogicBinary`,
   la machinerie existe.
4. **Planifier la passe** — une ligne de table `PassTier::Optimise` (CONV-037),
   qui doit survivre à `transform_independence` **et** à
   `opt_floor_equivalence`. Retirer le `#![allow(dead_code)]` en tête de
   `gather_prefetch/mod.rs`, qui documente précisément cet état.

## Puis

5. **`Subject::Prefetch`** + ses blockers — le watchdog
   `check_every_subject_has_a_producer.sh` l'exigera dès qu'on ajoute l'axe, et
   c'est ce qui rendra `axle_why not:prefetch` capable de dire pourquoi un
   accès n'a rien reçu (index non affine, table non locale, élément non
   scalaire…).
6. **Bump de schéma** — `CURRENT_SCHEMA_VERSION` dans
   `stdlib_metadata/types.rs`. `HirExprKind` est encodé positionnellement et la
   variante a été insérée avant `Error`, donc un blob v32 se décode d'une
   position de travers à partir de là. À faire **avant** toute release.
7. **Samples** — un `compile_pass` avec un gather qui reçoit le hint
   (`--emit=llvm` montre le `@llvm.prefetch`) et un avec un accès affine qui
   n'en reçoit pas. Puis rejouer `gather_sweep` et les 42 benchs.

## Pièges déjà payés, à ne pas repayer

- **Ne pas réutiliser le chemin de lecture pour l'adresse.** Il émet
  `getelementptr inbounds` ; sur un indice venu des données, LLVM peut en
  déduire que l'indice est valide et supprimer le contrôle de bornes de l'accès
  réel. Un trap propre devient une lecture fausse. D'où `Addressing::Hint`.
- **Ne pas plier l'accumulateur d'un bench dans `acc & 0`.** Le compilateur
  prouve que c'est nul et supprime la boucle entière ; la première version du
  balayage mesurait cinq boucles vides.
- **Comparer deux boucles de même forme.** Donner au cas « sans prefetch » une
  boucle non scindée face à une boucle scindée annonce un gain de 2× sur une
  table qui tient en L1, où il n'y a aucun défaut à masquer.
- **Ne pas gater sur une taille statique.** Presque aucune vraie table n'a de
  taille connue à la compilation ; la fonctionnalité ne se déclencherait sur
  rien.
- **Pas de chiffre de la machine de dev dans le code ni dans les commentaires.**
  La forme du résultat (« le signe s'inverse au dernier niveau de cache ») est
  vraie partout ; les picosecondes ne le sont pas. Les mesures vivent dans les
  messages de commit, qui sont un relevé historique.
