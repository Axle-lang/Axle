# Perf codegen — Promotion des allocas (mem2reg / SROA)

**Date:** 2026-07-13
**Lens:** perf — combien d'allocas survivent à la promotion, et quel trafic load/store subsiste

Audit lecture seule du placement des `alloca` et de leur promotion SSA.
Périmètre : `hir_codegen/alloc/stack.rs`, le primitif kernel
`FnBuilder::alloca_in_entry` (`axle_codegen_kernel/src/builder/ops.rs:129`), les
sites gros consommateurs d'alloca (`expr/match_expr.rs`, `expr/match_enum.rs`,
`aggregates/`), et le spec de passes `-O0` (`config.rs:192`). On ne propose jamais
un hack codegen : quand une forme SSA plus fine est possible, elle vient d'un
fait déjà connu à l'émission, pas d'une heuristique. Points dont l'ampleur
dépend d'un bench sont marqués **(à confirmer)**.

---

## Résumé

L'invariant entry-block est **solide et mécaniquement protégé**. Toute alloca
passe par `build_entry_alloca` (`stack.rs:38`) → `alloca_in_entry`
(`ops.rs:129`), qui émet sur un builder **détaché** positionné en tête du bloc
d'entrée (`with_position_at_top_of`, `ops.rs:150`) — le point d'insertion de
l'appelant n'est jamais déplacé, et le primitif brut `alloca` reste
`pub(crate)` (`ops.rs:105`). Un `.alloca(` hors `alloc/stack.rs` est injoignable
(règle `alloca-outside-entry` d'`axle_internal_lint`). Conséquence : **toutes** les allocas sont
promouvables par `mem2reg`.

Fait décisif pour cette lentille : le spec des niveaux sous `-O2` n'est **pas**
vide, c'est `always-inline,mem2reg,sroa,early-cse,simplifycfg` (`config.rs:192`,
partagé par `O0` et `O1`). Donc **même en build par défaut**, le trafic
alloca/store/load des liaisons est promu. Les allocas qui
*survivent* sont exactement : (a) celles dont l'adresse s'échappe vers un appel
runtime (handles string/heap owned, dst de memcpy/memset), et (b) les agrégats
indexés par une variable runtime que SROA ne peut scalariser. Les deux
catégories *doivent* rester en mémoire — pas de bug.

Les findings sont donc du **bloat IR** que la canonicalisation nettoie mais qui
pèse (i) sur les temps de passe, (ii) sur la lisibilité de l'IR émis, et (iii)
sur le vectoriseur quand un spill inutile masque une valeur SSA.

---

## Findings

### [S3] — Spill enum→alloca pour lire le payload : préférer `extractvalue`
**`expr/match_enum.rs:55-84`**

`bind_enum_payload` (`:55`) fait `entry_alloca_init(scrutinee.get_type(),
scrutinee, LL_ENUM_SPILL)` (`:68` — spill de la valeur enum entière dans une
alloca) **puis** `struct_gep` (`:71`, `:77`) + `load` (`:83`) pour chaque champ
lié, chaque champ lié recevant ensuite sa propre alloca (`:84`). Or `scrutinee` est déjà une valeur SSA agrégée en
main. Le spill n'existe que parce qu'on ne peut pas GEP une valeur SSA ; mais
les indices sont tous constants, donc `build_extract_value` (extractvalue) lit
le champ **sans mémoire du tout**.

- **Problème.** Chaque bras d'un `match` sur enum à payload émet un
  store agrégé + N `load` que SROA doit re-promouvoir. Sur un `match` chaud
  (cœur d'un interpréteur / lexer), c'est du trafic mémoire réintroduit à
  l'émission puis retiré par la passe.
- **Pourquoi.** `extractvalue` est purement SSA, trivialement CSE-able et
  transparent pour le vectoriseur ; le couple store-agrégé/load-champ dépend de
  SROA et n'est pas garanti scalarisé si le type de champ est lui-même un agrégat
  imbriqué.
- **Correction (émission, fait déjà présent).** Les indices de champ sont des
  constantes connues à l'émission ; remplacer spill+GEP+load par
  `extractvalue payload_idx`. Aucun fait sema nouveau requis — c'est un choix de
  forme IR strictement plus fin.
- **Réf.** `match_enum.rs:68` (`entry_alloca_init`), `:83` (`load`) ; aucun
  `extract_value` dans ce fichier, alors que le reste du crate s'en sert déjà
  (`aggregates/tuple.rs:46`, `aggregates/enum_boundary.rs:32`, `expr/nullable.rs`,
  `ops/magic_div.rs`).

### [S3] — Slot de merge de `match` : alloca+store-par-bras au lieu d'un phi
**`expr/match_expr.rs:42, 95, 131`**

`match_expr` alloue `merge_alloca` (`:42`), stocke le résultat de chaque bras
(`:95`) puis recharge en sortie (`:131`). C'est le patron classique
« memory-SSA » : `mem2reg` reconstruit le `phi`. Choix légitime (il évite le
scellage de φ per-bras côté kernel), et le spec `-O0` le résout. Mais c'est un
alloca + 1 store/bras + 1 load systématique posé à l'émission.

- **Problème.** Bloat proportionnel au nombre de bras, retiré seulement par
  `mem2reg`. Sans la canonicalisation (ex. un futur mode « raw -O0 »), le
  résultat de tout `match` transiterait par la pile.
- **Pourquoi.** Le kernel expose déjà `PhiSeal`/`Diamond` ; un `match`
  linéaire scalaire pourrait sceller un `phi` directement.
- **Correction.** Observation, pas urgence : documenter que la promotion du
  merge dépend de la présence du spec de canonicalisation sous `-O2` — ce spec
  est donc **load-bearing pour la perf**, pas cosmétique. Ne pas le retirer
  (cross-ref [S2] ci-dessous).
- **Réf.** `match_expr.rs:42-131` ; `config.rs:192`.

### [S2] — La perf `-O0` / `-O1` dépend entièrement du spec de canonicalisation
**`config.rs:192` ; `compiler/pipeline.rs`**

Le modèle mental « Axle bat clang -O0 car l'IR arrive pré-optimisé » tient
**parce que** les niveaux sous `-O2` exécutent
`always-inline,mem2reg,sroa,early-cse,simplifycfg`. Tout le
codegen émet volontairement de la memory-SSA (liaisons de params, compteurs de
boucle, binders de `match`, merges) en comptant sur `mem2reg`/`sroa`.

- **Problème.** Ce couplage est implicite. Si `enables_passes()` /
  `pass_pipeline_spec()` régressent ou qu'un chemin d'émission contourne
  `run_passes` (ex. `--emit=llvm` brut affiche l'IR **non** canonicalisé — ce
  que verront les autres fiches), le trafic pile explose.
- **Pourquoi.** Aucun fait HIR ne dit à codegen « cette valeur n'a jamais besoin
  d'adresse, émets-la en SSA direct » ; la promotion est déléguée à LLVM.
- **Correction.** Rien à changer côté contrat (CONV-001 respecté). Le spec est
  verrouillé par `pass_pipeline_spec_is_canonicalization_below_o2`
  (`config.rs:301`), qui asserte la chaîne pour `O0` **et** `O1` — à traiter
  comme un contrat de perf, pas un détail. Note d'outillage : c'est
  `--emit=llvm-raw` qui montre l'IR **avant** toute passe LLVM ; `--emit=llvm`
  sort l'IR **après** le pipeline, donc post-canonicalisation.
- **Réf.** `config.rs:185-192` (doc du spec), `config.rs:298-305` (le test).
  Trois doc-comments du même fichier citent encore la chaîne à quatre passes
  (`config.rs:114`, `:134`, et `hir_codegen/builtins/hash.rs:70`).

### [S4] — Marqueurs `llvm.lifetime.start/end` posés même sur des allocas promues
**`alloc/stack.rs:61-64`**

`build_entry_alloca` émet systématiquement `lifetime::emit_start` (`:61`) et
enregistre le slot pour le `.end` (`:64`, dans `state.scopes.lifetime_slots`,
champ déclaré `ctx/emit_state.rs:289`, drainé `hir_codegen/exit.rs:100`) pour
**chaque** alloca, y compris les scalaires que `mem2reg` va promouvoir dans la
foulée.

- **Problème.** Sur une alloca promue, la paire lifetime devient morte ;
  `mem2reg`/`sroa` la retirent, mais elle a été émise, enregistrée, et parcourue
  à chaque sortie de fonction.
- **Pourquoi.** Les lifetime markers ne rapportent (stack coloring) que sur les
  allocas qui *survivent* à la promotion.
- **Correction.** Marginal ; ne poser la paire lifetime que sur les slots
  qu'une analyse marque « adresse échappée / non-promouvable » (le même fait que
  celui distinguant les handles string owned). Gain réel seulement sur des
  fonctions à beaucoup de temporaires scalaires. **(à confirmer)**
- **Réf.** `alloc/stack.rs:61-64`,
  `optimization/intrinsics/lifetime.rs` (ré-exporté à plat comme
  `optimization::lifetime`, `optimization/mod.rs:29`).

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Effort |
|---|---|---|---|---|---|
| 1 | S3 (M) | `match_enum.rs:55-84` | spill enum entier + GEP/load pour lire le payload | `extractvalue` (indices constants, aucun fait neuf) | S |
| 2 | S3 (M) | `match_expr.rs:42-131` | merge par alloca+store/bras+load | documenter la dépendance à mem2reg ; option φ direct | M |
| 3 | S2 (contrat) | `config.rs:192` | perf sous `-O2` = spec de canonicalisation load-bearing | verrouillé par `pass_pipeline_spec_is_canonicalization_below_o2` ; rafraîchir les doc-comments périmés | S |
| 4 | S4 (L) | `alloc/stack.rs:61-64` | lifetime markers sur allocas promues | ne marquer que les slots non-promouvables | M |

**Verdict.** L'invariant entry-block est irréprochable et la promotion est en
réalité **active dès `-O0`** grâce à
`always-inline,mem2reg,sroa,early-cse,simplifycfg` :
aucune fuite de perf par alloca mal placée. Les vraies pertes sont du bloat IR
que la canonicalisation efface — le seul gain net *à l'émission* est
[S3-1] (`extractvalue` sur le payload d'enum), strictement plus fin et sans
nouveau fait sema. Le point le plus important à retenir n'est pas un bug mais un
**contrat** : le spec de canonicalisation sous `-O2` est la brique qui rend la
memory-SSA d'Axle gratuite — à protéger comme tel.
