# Architecture cible — kernel « constructeurs de langage » (3 crates L0)

> **Date** : 24 juin 2026
> **Rapport** : 02 / 06 — livrable structurel. Le kernel à extraire (`axle_sema_pass`, `axle_sema_dataflow`, `axle_codegen_llvm`), le découplage de `sema` / `codegen` au-dessus, la réorganisation des dossiers, le nommage. Schémas ASCII avant/après. Le dataflow est approfondi au rapport 06.
> **Contrainte** : aucune feature. Iso-sémantique. Contrat *sema décide, codegen transcrit* préservé et renforcé.

---

## Légende

```
  ┌─────┐  crate / module                ──▶  « dépend de »
  └─────┘                                 ◆    source d'autorité unique
  [Lx]     couche d'architecture          «use» utilise l'API de la couche dessous
  ⟨T⟩      paramètre de type générique     ∅    ne connaît rien de (découplage)
```

---

## 1. Principe — séparer la *mécanique* de la *politique*

Un compilateur fait deux choses, aujourd'hui mélangées :

- **Mécanique** (générique) : ordonnancer des passes ; résoudre un point fixe ; bâtir des blocs,
  branches, φ, appels LLVM.
- **Politique** (propre à Axle) : *quelles* passes, *quel* ordre ; *que signifie* le treillis
  d'ownership ; *comment* traduire un `HirIfStmt` en IR.

> **Thèse** : la mécanique descend dans un **kernel L0** (crates *bas niveau*, agnostiques
> d'Axle). La politique reste dans `sema` / `codegen`, mais devient **mince**. La question qui
> tranche : *dépend-il de ce que fait Axle, ou seulement de comment on construit un
> compilateur ?* « Comment » descend ; « quoi » reste.

---

## 2. Le kernel — trois crates

### 2.1 Hiérarchie de couches cible

```
  [L4] DRIVERS        axle_cli · axle_lsp · axle_bench · axle_doc
        │ «use»
  [L3] BACK-END       axle_codegen · axle_runtime · axle_stdlib · axle_project
        │ «use»
  [L2] FRONT-END      axle_lexer · axle_parser · axle_sema
        │ «use»
  [L1] DATA / CORE    axle_common · axle_diagnostics · axle_ast · axle_hir
        │ «use»
  [L0] KERNEL         axle_sema_pass ⟨U,S,C,I⟩   axle_sema_dataflow ⟨G,L⟩   axle_codegen_llvm ⟨'ctx⟩  ◆ NOUVEAU
                      ──────────────────────     ───────────────────────    ────────────────────────
                      ordonnanceur de passes     moteur de point fixe       constructeur d'IR LLVM
                      ∅ HIR, ∅ Axle              ∅ HIR, ∅ Axle             ∅ HIR, ∅ Axle

  Dépendances (descendantes) :
    axle_sema_pass      ──▶ axle_common (timed / Profiler)               ✓ R-0
    axle_sema_dataflow  ──▶ axle_common (métriques)                      ✓ R-0
    axle_codegen_llvm   ──▶ axle_common + inkwell                        ✓ R-0
    axle_sema    ──▶ axle_sema_pass + axle_sema_dataflow (+ L1)
    axle_codegen ──▶ axle_codegen_llvm (+ axle_hir, axle_common)         ✓ R-06 préservé
```

**Règle R-0** (à ajouter à `crate-layout.md`) : *le kernel L0 ne dépend que de `axle_common`
(et `inkwell` pour `axle_codegen_llvm`). Il ne référence jamais le HIR, l'AST, ni aucun type
Axle.* Vérifiable : `check_l0_purity.sh` (`grep axle_hir|HirProgram crates/axle_sema_pass …` = ∅).

**Note de nommage** : les noms portent le consommateur (`sema` / `codegen`) pour la lisibilité
de l'arbre ; le code reste agnostique. Un renommage cross-langage ne touche pas le code.

### 2.2 Pourquoi trois crates et pas un module dans `axle_common`

`axle_common` = donnée pure. Les trois crates = mécanique active (ils orchestrent, résolvent,
émettent). Les séparer les garde testables et réutilisables indépendamment : un projet peut
vouloir l'ordonnanceur sans le backend LLVM, ou le dataflow sans les passes. Le **walk du HIR**
(`HirVisit`, `walk_hir_stmt`) reste dans `axle_hir` (L1), déjà bien centralisé — pas un quatrième
crate.

---

## 3. `axle_sema_pass` — l'ordonnanceur de passes

### 3.1 Contrat

Paramétré sur l'unité `U` (`HirProgram`), le sink `S`, le contexte de gating `C`, l'id `I`.

```rust
pub trait PassId: Copy + Eq { fn as_str(&self) -> &'static str; }
pub struct PassEntry<U,S,C,I> { id: I, run: fn(&mut U,&mut S), requires: &'static [I],
                                gate: fn(&C)->bool, on_ran: fn(&mut U) }
pub struct Schedule<U,S,C,I> { entries: Vec<PassEntry<…>> }
impl Schedule {
    fn run(&self, unit, sink, ctx, prof) {            // ordre de table, timing centralisé
        debug_assert!(self.validate_order().is_ok()); // requires honorés par l'ordre ✓
        for e in &self.entries {
            if !(e.gate)(ctx) { continue; }
            timed(prof, e.id.as_str(), 2, || (e.run)(unit, sink));
            (e.on_ran)(unit);                          // ← absorbe les 23 flips manuels
        }
    }
    fn validate_order(&self) -> Result<(), OrderError<I>>;   // chaque requires précède
    fn labels(&self) -> impl Iterator<Item=&'static str>;    // test « ordre == chaîne »
}
```

### 3.2 La macro `declare_passes!` — la table comme unique source

```rust
declare_passes! {
    id_enum=CheckId; unit=HirProgram; sink=Vec<SemanticError>; gate_ctx=CheckFlags; builder=blocking_checks;
    Ownership       "ownership"        => run_ownership;
    RefcountBalance "refcount_balance" => run_refcount_balance, requires=[Ownership];
    …
    MainPresent     "main_present"     => run_main_present, gate=gate_main_present;
}
```

Génère l'enum, `as_str`, un `PassEntry` par ligne, et le builder. Ajouter une passe = une ligne.

### 3.3 Application

| Incarnation | Devient | sink | gate | on_ran |
|---|---|---|---|---|
| checks (15) | `Schedule<HirProgram, Vec<SemanticError>, CheckFlags>` | erreurs | `should_run` | — |
| analyses (23) | `Schedule<HirProgram, (), ()>` | `()` | — | **flip bit** ✓ |
| transforms (13) | `Schedule<HirProgram, (), TransformsToggle>` | `()` | `toggle.X` | — |

### 3.4 Schéma sema (passes)

```
        AVANT (3 grammaires)                          APRÈS
  checks_run.rs + run_all + pipeline.rs       [L2] axle_sema : declare_passes! (3 tables) ◆
  ~890 L, 3 façons de se tromper d'ordre              │ «use»
                                              [L0] axle_sema_pass : Schedule · validate_order · on_ran ◆
```

---

## 4. `axle_sema_dataflow` — le moteur de point fixe (pilier nouveau)

Aperçu ici ; détail complet au **rapport 06**. Absorbe les ~7 solveurs maison (rapport 01 §2).

### 4.1 Contrat

```rust
pub trait Lattice: Clone + PartialEq { fn bottom() -> Self; fn join(self, other: Self) -> Self; }
pub trait Transfer { type Node; type Lat: Lattice; fn apply(&self, node: &Self::Node, input: Self::Lat) -> Self::Lat; }
pub trait Graph { type Node; fn nodes(&self); fn successors(&self, n); /* ou callers/callees */ }

pub fn solve<G: Graph, T: Transfer>(g: &G, t: &T) -> (Map<Node, T::Lat>, Metrics);   // worklist monotone
```

`solve` exécute le point fixe (worklist), expose des **métriques** (itérations, nœuds
re-visités, convergence) — l'API de métriques demandée. `axle_sema` fournit `Lattice` +
`Transfer` ; le moteur fait la boucle.

### 4.2 Instances

```
  may_throw         = solve(call_graph, MayThrowTransfer)       (treillis = ensemble de fns may-throw)
  ownership_flow    = solve(cfg, OwnershipTransfer)             (treillis = State::meet existant)
  definite_assign   = solve(cfg, AssignTransfer)                (treillis = intersection)
  double_await · returns_owned_string · subclass_closure · closeable = instances
```

> Le moteur connaît « graphe, treillis, point fixe, métriques ». `axle_sema` fournit « ce que le
> treillis veut dire ». La frontière est la même que pour les deux autres crates.

---

## 5. `axle_codegen_llvm` — le constructeur d'IR découplé du HIR

### 5.1 Le carrier `FnBuilder<'ctx>` — porte l'état, expose des appels chaînés

```rust
pub struct FnBuilder<'ctx,'a> { ctx: &'ctx Context, builder: &'a Builder<'ctx>, function: FunctionValue<'ctx> }
impl FnBuilder {
    fn append(label) -> BasicBlock   fn position(bb)   fn is_terminated() -> bool   fn branch_if_live(dst)
    fn br(dst)  fn cond_br(cond,then,els)  fn unreachable()
    fn alloca(ty,label)  fn load(ty,ptr,label)  fn store(ptr,val)  fn struct_gep(ty,ptr,idx,label)
    fn phi(ty,incomings,label)
    fn opaque_ptr_type()  fn const_bool(b)  fn zero_of(ty)
}
```

`IrResult<T> = Result<T, IrError>` ; codegen mappe `IrError → CodegenError` via **un** `From`.

### 5.2 Briques composites (helpers couplés remontés et découplés)

| Avant (couplé `ProgramCodegen`) | Après (`axle_codegen_llvm`, ∅ HIR) |
|---|---|
| `expr/diamond.rs::seal_branches_with_phi(cg, …)` | `Diamond::seal(&fb, ty, then, els, label)` |
| `runtime/call_builder.rs::RuntimeCall` | `CallSite::new(&mut fb, sym, ret)` |
| `runtime/call_builder.rs::emit_runtime_guard` | `Guard::emit(&mut fb, bad, profile, fill)` |

La partie « lire le HIR pour décider » **reste en codegen** ; `axle_codegen_llvm` n'expose que
l'assemblage d'IR.

### 5.3 Consommation + schéma

```rust
impl ProgramCodegen { fn ir(&self) -> axle_codegen_llvm::FnBuilder<'ctx,'_> { … } }
```

```
        AVANT (dispersé, couplé)                       APRÈS
  190 fichiers, 123 inkwell ✗               lowerers : HIR ──▶ cg.ir().*  (~12 fichiers inkwell)
  219 builder, 203 context                          │ «use»
                                            [L0] axle_codegen_llvm : FnBuilder · Diamond · CallSite · Guard ◆ ∅ HIR
```

---

## 6. Corrections HIR (états illégaux, L1)

### 6.1 `HirIfStmt` — état légal par construction

```
  AVANT (4 états, 1 illégal)            APRÈS (3 états légaux)
  else_block: Option<HirBlock>          else: Option<HirElse>
  else_if:    Option<Box<HirStmt>>        enum HirElse { Block(HirBlock), ElseIf(Box<HirStmt>) }
    (Some, Some) ✗                       + has_else() / else_branch()  ◆
```

Étape 0 sans risque : helpers `has_else()` / `else_branch()` (161 sites → 1 point).

### 6.2 `If` / `Ternary` → `Conditional`

Une variante au lieu de deux ; les ~15 sites `If(_) | Ternary(_)` → 1 bras. Exhaustivité
conservée.

### 6.3 Pourquoi cela rend « optimiser le HIR » bon marché

Substrat sans état illégal → une passe d'optim HIR (`axle_sema_pass`) part d'une donnée non
ambiguë, s'insère par une ligne de table à une position vérifiée, et ne peut oublier un cas.

---

## 7. Réorganisation des dossiers — cible

```
axle_sema/src/
├── hir_builder/pipeline/
│   ├── orchestrate.rs           ◆ SEULE autorité de l'ordre des phases
│   ├── checks_schedule.rs       declare_passes! { blocking_checks }     ← remplace checks_run.rs
│   └── phase_markers.rs         phases 2.5 / 3.5 nommées
├── hir_passes/
│   └── transforms_schedule.rs   declare_passes! { pre_check, post_check } ← remplace pipeline.rs
├── hir_analyses/
│   ├── analyses_schedule.rs     declare_passes! { analyses } (on_ran=flip) ← remplace run_all
│   └── lattices/                ◆ NOUVEAU — un treillis + transfert par analyse flow-sensitive
│       ├── may_throw.rs           (impl Transfer pour le call-graph)
│       ├── ownership_flow.rs      (impl Lattice = State::meet)
│       ├── definite_assign.rs     (impl Lattice = intersection)
│       └── …                       (consomment axle_sema_dataflow::solve)
├── error/  pretty/               (inchangé)

axle_codegen/src/
├── hir_codegen/ctx/program_codegen.rs   + fn ir() -> axle_codegen_llvm::FnBuilder   ← jonction L0
├── hir_codegen/{ops,mem,loops,exceptions,…}/   lowerers : plomberie ──▶ cg.ir().*
└── error/msg/                    + ir_shape_violation(what)                          ← pont IrError
```

---

## 8. Nommage — convention réaffirmée

```
  DÉCIDER (sema)    : compute_* · check_* · stamp_* · resolve_* · promote_* · synthesize_*
  TRANSCRIRE (codegen) : lower_* · emit_* · build_* · seal_* · declare_*
  MÉCANIQUE (L0)    : axle_sema_pass::Schedule · axle_sema_dataflow::solve · axle_codegen_llvm::FnBuilder
```

Fichiers de routage : suffixe `_schedule.rs`. Treillis/transfert : dossier `lattices/`. On lit
dans le nom de quel côté du contrat la fonction se trouve.

---

## 9. Responsabilités (checklist cible)

| Responsabilité | Propriétaire | Gardé par |
|---|---|---|
| Ordonnancer des passes | `axle_sema_pass::Schedule` | `validate_order` + test d'ordre |
| Résoudre un point fixe | `axle_sema_dataflow::solve` | `check_l0_purity.sh` |
| Bâtir de l'IR | `axle_codegen_llvm::FnBuilder` | `check_l0_purity.sh` |
| *Quelles* passes / *quel* ordre | `axle_sema` (tables) | test « ordre == chaîne » |
| *Que signifie* le treillis | `axle_sema` (`lattices/`) | `compile_fail` au même code ✓ |
| Traduire HIR → IR | `axle_codegen` (via `cg.ir()`) | dispatchers exhaustifs CONV-003 |
| Modéliser le HIR sans état illégal | `axle_hir` | exhaustivité + revue |

---

## 10. Plan de migration incrémental (aucun big-bang)

```
  ÉTAPE 0  échauffement : helper HirIfStmt::has_else ; HashSet ; structs de forme
  ÉTAPE 1  axle_sema_pass : migrer run_all (analyses) → Schedule + on_ran  [−23 flips]
           test « labels == chaîne » ; check_l0_purity.sh ; R-0
  ÉTAPE 2  declare_passes! : migrer checks_run.rs + pipeline.rs  [−210 L] ; phases 2.5/3.5 nommées
  ÉTAPE 3  axle_codegen_llvm : cg.ir() + From<IrError> ; migrer codegen dossier par dossier
  ÉTAPE 4  corrections HIR (si validées) : Conditional ; HirIfStmt.else: Option<HirElse>
  ÉTAPE 5  axle_sema_dataflow : moteur + métriques ; migrer UNE analyse à la fois (le plus risqué)
           ordre : may_throw → definite_assignment → ownership_flow (le plus subtil en dernier)
  ÉTAPE 6  cleanup model (rapport 05)
```

Point de contrôle après chaque étape : `cargo test --workspace` + corpus `integration` +
`tools/check_*.sh`. Tout vert, sinon reverte.

---

## 11. Ce que le kernel apporte aux objectifs lointains

- **Sema bas niveau / générique** : le kernel **est** ce « sema bas niveau » — non pas le sema
  entier (qui porte l'identité d'Axle), mais ses **moteurs** (passes, dataflow, métriques).
  `axle_sema` construit dessus en fournissant treillis et tables.
- **Conversion Rust → Axle** : surface kernel étroite et fermée (≈ 3 traits + 1 macro + ~25
  méthodes IR). Porter = réécrire 3 crates à API stable.
- **Autres langages** : kernel paramétré, ∅ HIR.
- **Optimiser le HIR** : §6.3.

---

## 12. Conclusion

Trois crates L0 — `axle_sema_pass` (ordonnancer), `axle_sema_dataflow` (résoudre le point fixe),
`axle_codegen_llvm` (construire l'IR) — extraient la mécanique répétitive en un kernel
réutilisable. `sema` / `codegen` redeviennent de la politique mince qui *utilise* ce kernel via
ses API (passes, métriques, dataflow, IR). Le rapport 06 approfondit le dataflow ; le rapport 03
descend au graphe d'appel.
