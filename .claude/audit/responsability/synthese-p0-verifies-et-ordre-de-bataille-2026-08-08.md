# Synthèse consolidée — P0 vérifiés, motifs systémiques, ordre de bataille

> Croisement des six rapports du dossier. Écrit après relecture directe du code
> pour les constats les plus lourds : un rapport d'agent est une piste, pas une
> preuve. Ce qui suit distingue explicitement **vérifié par lecture du code**,
> **rapporté non revérifié**, et **nuancé / contredit**.
>
> Périmètre couvert : 16 121 lignes de rapport sur `axle_sema` (465 fichiers),
> `axle_sema_kernel` (22), `axle_codegen` (228), `axle_codegen_kernel` (37),
> `axle_hir` (67).

---

## 1. Les quatre constats que j'ai vérifiés moi-même

### V1 — `auto_vectorize` supprime une garde de borne sur `-s[i]` — **P0, confirmé**

`hir_passes/auto_vectorize/emit.rs:93` admet `HirExprKind::Unary(Neg)` sur des
lanes entières et **descend dans `u.operand`** (donc dans un `s[i]`).
`hir_passes/auto_vectorize/legality.rs:108` — `collect_index_receivers` — ne
matche que `Index` et `ArithBinary`, terminé par `_ => {}`.

Conséquence en chaîne : `s` n'est jamais poussé dans `out`, donc jamais soumis à
`index_bounds_proven_safe`, et le `VectorOp::Load` émis est
`BoundsCheckPolicy::Elided` **par contrat**. Le `axle_panic_oob` que l'accès
scalaire aurait émis disparaît. Un `d[i] = -s[i]` sur un `s` plus court lit hors
allocation sans trap.

Ce qui rend le cas exemplaire : le doc-comment de `collect_index_receivers`
énonce précisément la fausse hypothèse — « The RHS shape is the one
`Vectorizer::build_vec` admits (same-index loads, splat leaves, `+ - *`) ».
C'était vrai ; `build_vec` a gagné un bras `Neg` ; le commentaire est resté.
**Deux tables tenues en phase par une phrase en anglais.**

### V2 — Les deux tests de `ctx/block_caches.rs` certifient du code mort — **P0, confirmé**

`block_caches.rs:106` et `:138` appellent `.reserve(1)` puis assertent
`.is_empty()`. `reserve` n'insère rien : l'assertion est vraie **avant comme
après** l'appel à `rotate_for_new_block()`. Les deux tests passeraient si la
fonction testée était un `{}` vide.

Le commentaire est honnête sur la cause (« can't easily seed without an inkwell
context ») mais la conclusion qu'il en tire est fausse : il affirme que le garde
attraperait un cache oublié. Il n'attraperait rien. C'est le précédent
`fast_float_reduction` à l'identique — **un test qui passe sur du code cassé le
certifie**. À traiter avant tout run vert servant de référence.

### V3 — `ExprFamily` est mort — **confirmé, zéro usage hors `axle_hir`**

`expr/family.rs` : 28 occurrences dans `axle_hir`, **zéro** dans `axle_sema`,
`axle_codegen` et leurs kernels. Son module-doc se présente comme le chemin
canonique des passes ; aucune passe ne l'emprunte. C'est exactement la taxonomie
qui rendrait légitimes — ou supprimerait — les 433 wildcards de domaine, dont 66
`_ => {}` muets sur `HirExprKind`/`HirStmtKind`. Le moteur existe et personne ne
le pilote : le motif central de tout ce chantier, ici sous sa forme la plus pure.

### V4 — Deux comparaisons littérales à `"main"` ont survécu — **confirmé**

`hir_analyses/relational/interproc_fault/mod.rs:190` et
`hir_checks/.../main_present.rs` (dans `is_main_entry`, via `f.name != "main"`).
La migration vers `is_program_entry()` en a traité huit et laissé ces deux-là ;
la forme `!=` explique qu'un grep sur `== "main"` les rate. Le correctif est
trivial, la leçon ne l'est pas : **une migration se vérifie avec le motif
inverse aussi.**

---

## 2. Le constat que je nuance

### N1 — `range_md.rs` : le trou est réel mais bien plus étroit qu'annoncé

Le rapport annonce un off-by-one (`>` au lieu de `>=`) produisant du poison. La
lecture du code donne :

```rust
if lo >= representable || hi_exclusive > representable { return Ok(()); }
```

Analyse par cas, `hi_exclusive == representable` (le seul admis par la garde) :

| `lo` | métadonnée émise après troncature | verdict |
|---|---|---|
| `> 0` | `!{iN lo, iN 0}` — intervalle **enveloppant** `[lo, 2^N)` | **correct**, LLVM autorise l'enveloppement |
| `== 0` | `!{iN 0, iN 0}` — ensemble vide/plein | **invalide**, LangRef exige `a[0] != a[1]` |

Donc : pas un off-by-one général, un seul cas fautif — la plage pleine, qui ne
porte de toute façon aucune information. Le correctif reste `>=`, mais la
justification change, et **la reachability est à établir avant de toucher** : si
aucun intervalle prouvé plein n'atteint ce site, c'est un durcissement, pas un
bug vivant. À traiter comme tel dans le ledger, pas comme un P0.

Je le signale surtout pour la méthode : c'est le seul des cinq où la lecture
directe a changé la conclusion.

---

## 3. Les six motifs systémiques

Les 25 + 35 + 25 constats des rapports ne sont pas 85 problèmes indépendants.
Ils sont six motifs, et chacun se corrige par un mécanisme, pas par N patchs.

```
  MOTIF                                    MÉCANISME QUI LE FERME
  ─────────────────────────────────────    ──────────────────────────────────
① Le miroir tenu par un commentaire   →   une seule table, l'autre en devient
   legality↔emit (V1), widen↔narrow,       une projection (précédent réussi :
   ctor_lookup ×4, VectorOp ×2,            enum_payload_drop, dont le predicate
   cleanup ×3, round_up_pow2 ×3            est dérivé et ne peut plus diverger)

② Le contrat déclaré, non vérifié     →   le rendre impossible par typage :
   CfgGraph::entry_preds, link.rs NUL,     un constructeur qui valide et rend
   dominators, gep.rs len_source           un type déjà-validé (BuiltCfg)

③ Le défaut silencieux mal orienté    →   match total ; et quand un défaut est
   `_ => {}`, `_ => NONE`,                 inévitable, il NOMME la faute dont
   unwrap_or_default, noalias accordé      il protège ET celle qu'il ouvre
   à tort, meta: Default ×9

④ Le fait dérivé de l'orthographe     →   la propriété, jamais l'épellation :
   `__`=privé, "Shared"/"Weak"/"Async",    un champ stampé par la passe qui
   `__lambda_`, suffixe d'ABI self,        CONNAÎT le fait (précédent :
   ctor de classe-handle                   arg_is_moved / native shims)

⑤ Le moteur présent, non piloté       →   adoption + porte qui interdit la
   StructuredCfg 0, KeyIntern 0,           réécriture à la main (fixture
   ExprFamily 0, ElemGep 1/11,             rejetée ET acceptée, écrite contre
   Diamond 1/8, solve_interproc 0          la forme FORMATÉE par rustfmt)

⑥ Le test décoratif                   →   la garde doit échouer sans le fix ;
   block_caches (V2), property tests       pour un teardown, un programme qui
   vacuous, 84/232 fichiers sans test      TOURNE et dont le code de sortie
                                           change — pas un compte de lignes d'IR
```

Le motif ⑤ mérite d'être souligné : **cinq moteurs à zéro appelant**. Ce n'est
pas de la dette d'adoption, c'est le symptôme que le kernel a été écrit comme une
bibliothèque disponible plutôt que comme le passage obligé. La correction n'est
pas « appeler `StructuredCfg` quelque part », c'est **supprimer l'alternative**.

---

## 4. La contradiction à trancher avant tout le reste

Deux fichiers de production affirment l'inverse l'un de l'autre sur l'identité
des nœuds :

- `hir_analyses/relational/range/mod.rs:169` — les `HirNodeId` sont globalement
  uniques ;
- `hir_analyses/bounds_redundancy/scan.rs:18` — ils ne le sont pas.

Et la mémoire du dépôt ajoute que `HirNodeId(0)` est un id **réel et mintable**,
pas une sentinelle — ce qui a déjà coûté un miscompile de CSE.

**Dix** tables latérales `HashMap<HirNodeId, _>` reposent sur cette question, dont
`div_guard_safe`, `discharged_faults`, `call_site_unwind_cleanups`,
`inlined_ctor_sites` (ctor exécuté deux fois ou zéro fois) et `nonneg_values`
(qui alimente un `llvm.assume` — un fait faux y est de l'UB immédiate).

Tant que la question n'est pas tranchée, **toute migration de fait vers le HIR est
bâtie sur du sable** : on ne sait pas si une clé survit à l'inlining et à la
monomorphisation. C'est le lot 0, il bloque le reste.

---

## 5. Ordre de bataille unifié

```
  LOT 0  identité HirNodeId tranchée + discipline de renumérotation
    │    (bloque 3 et 4 — rien ne se stampe sur un id dont on ignore la survie)
    │
    ├──► LOT 1  les P0 mémoire, un par un, chacun avec son sample exit-code
    │      V1 auto_vectorize·Neg  │ gep.rs len_source  │ coro_create drop async
    │      spawn absent de l'escape │ drop_insertion Dec prématuré
    │      ctor_field_init ne descend pas │ field_layouts unwrap_or_default
    │      (indépendants entre eux — parallélisables)
    │
    ├──► LOT 2  le kernel devient infaillible  ◄── indépendant du lot 0
    │      BuiltCfg validé par typage (ferme 5 P0 d'un coup)
    │      scale_bound ÷0 en release │ structured::jump avale l'échec
    │      link.rs NUL │ MachineKey sans cpu/features │ asymétrie ⊥
    │      PRÉALABLE : réparer V2, sinon le vert ne veut rien dire
    │
    └──► LOT 3  le HIR porte les faits (Stamped<T> vague 1 = 13 champs UB/garde)
           │
           ├──► LOT 4  codegen arrête de décider (17 champs, dossier read/)
           │
           └──► LOT 6  métadonnées LLVM (!range depuis nonneg_values, align)
                       ── dépend du lot 3 : pas de métadonnée sans fait stampé

  LOT 5  adoption des moteurs (ElemGep, Diamond, StructuredCfg, ExprFamily)
         + les portes qui interdisent la rechute — à tout moment après le lot 2

  LOT 7  hygiène : gates troués, 84 fichiers sans test, tables en double
```

Légende : `──►` précède · les lots sans flèche entrante sont attaquables
immédiatement · un lot n'est clos que quand sa garde échoue sans le fix.

Deux règles pour tenir la ligne :

- **Aucun lot ne se ferme sur un « ça compile ».** Le corpus compile-and-run
  (`cargo test -p axle_cli --test integration`, 896/941 samples avec
  `// EXPECTED_EXIT:`) est la seule tripwire fiable contre un double-free : il
  se voit au code de sortie, jamais dans l'IR.
- **Le lot 2 passe avant tout run vert de référence.** Deux tests connus
  certifient du code mort ; tant qu'ils sont là, « 5247 tests / 0 échec » est un
  chiffre, pas un fait.

---

## 6. Ce qui reste rapporté et non revérifié

Par honnêteté sur le statut de chaque affirmation — les rapports détaillent, je
n'ai pas relu le code pour :

- les 12 P0 du lowering au-delà de ceux cités (E0283 code mort, `trait_fallback`
  sans vérification d'arité, `allocation.rs` sans champ requis) ;
- les 13 sites `décide` de codegen au-delà de `gep.rs` et `coro_create.rs` ;
- le compte exact des adoptions manquantes (10 GEP bruts, 7 diamants, 16
  `.size_of()`) — les ordres de grandeur sont cohérents entre deux rapports
  indépendants, ce qui est un bon signe sans être une vérification ;
- les trois gates troués et les 28 watchdogs sans fixture.

Chacun est tracé dans son rapport avec `fichier:ligne` — la vérification est un
`Read`, pas une enquête.
