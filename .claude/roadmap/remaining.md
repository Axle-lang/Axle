# Axle — open-work ledger

Single source of truth for work still open across the compiler.
Closed items live in `git log`. Consolidates the seven
previously-scattered audit / roadmap docs.

---

## Comment ce ledger est organisé

> Le travail est **physiquement regroupé par catégorie** (Parties A–G), puis par
> sévérité à l'intérieur. **Les numéros `§N.M` sont des identifiants stables** :
> ils ne suivent plus l'ordre du document mais restent le point d'ancrage de
> toutes les références croisées (`§3.4`, `§6.3`, …) — chercher « §N.M » mène
> toujours au bon bloc.

**Catégories** — A 🐛 Bugs & correction · B ✨ Features · C ⚡ Perf ·
D 🔧 Refactor/maintenance · E 🛠️ Tooling/infra · F 📚 Docs · G 📌 Reference.

**Sévérité** — 🔴 Critique (UAF / double-free / fuite mémoire / miscompile) ·
🟠 Haute (crash, lacune de correction à impact réel, refactor *soundness-critical*) ·
🟡 Moyenne (lacune fonctionnelle, dispatch manquant, perf, maintenabilité) ·
🟢 Basse (cosmétique, nettoyage opportuniste).

### Sommaire (numéros = identifiants stables, non séquentiels)

- **⏩ REPRISE DE SESSION** (tout en haut du corps) : refonte type-système livrée
  + **chantier actif A1** (tuer l'explosion de factories HashMap via instanciation
  côté-user). Le hand-off complet pour reprendre à froid sur `feat/type-system-refonte`.

- **A — Bugs & correction** 🐛 : §0 teardown UAF/leak 🔴 · §2 open runtime bugs 🔴→🟡 · §4.1 handles lifecycle
- **B — Features** ✨ : §3 native→Axle · §5 sema · §6.1 LLVM-EH · §8 SIMD · §11.2 stdlib modules · §19 multi-crate · §15.1/15.4/15.5/15.6 chantiers stratégiques
- **C — Perf** ⚡ : §6.2 sema→HIR · §6.3 LLVM metadata · §6.4 codegen perf · §6.5 emission shape · §5.8 scalar-opt · §15.9 perf catalogue
- **D — Refactor/maintenance** 🔧 : §10 maintenance refactors · §4.2 `with_or_*` · §6.6 other codegen · §6.7 deferred · §15.7 LSP taxonomy · §15.8 sema↔codegen contract
- **E — Tooling/infra** 🛠️ : §7 LSP Phase 5 · §9 CLI · §16 testing infra · §15.2 incremental build · §15.3 fuzzing · §18 benchmarks
- **F — Docs** 📚 : §17 documentation debt
- **G — Reference** 📌 : §1 context · §11.1/11.3/11.4 conventions & decisions · §12 checklist · §13 invariants · §14 tripwires · §0.2 reliquat · helpers · hiérarchie d'exceptions

---

## ⏩ REPRISE DE SESSION — refonte type-système + A1 stdlib-generics

> **Branche : `feat/type-system-refonte`.** Tout est **vert** au dernier
> commit `cf04c65a` (workspace `cargo test` 2561/0, `cargo test -p axle_cli
> --test integration` 11/11, 29 `tools/check_*.sh`). Build : `export
> LLVM_SYS_181_PREFIX=/usr/lib/llvm-18`. Ce bloc est le hand-off complet pour
> reprendre à froid — supprimer une fois A1 terminé et la stdlib migrée.

### Ce qui est LIVRÉ et vert (cette série de commits)

Refonte complète du système de types (les 5 workstreams U1–U5 du plan
`.claude/plans/tingly-churning-blossom.md`) :

- **Monomorphisation complète** (`a2432d64` et amont) — cache par tuple
  d'args concrets, bug du type gelé mort.
- **Traits** = `HirTypeDef::Trait` (un trait ≈ trait, une repr) ;
  conformance structurelle ; bornes `<T:A+B>` vérifiées à l'instanciation
  (E0601, 3 chemins : `class_implements` / `trait_impl_self` / structurel).
- **`match type`** (`9b65a2e1`) — type-switch compile-time résolu par sema
  (`expr/ctrl/match_type.rs` + `body_subst` à l'instanciation), jamais codegen.
- **`dyn Trait`** (`caa53bfb`) — synonyme explicite du type-trait, réutilise
  le dispatch RTTI ; PAS de fat-pointer (déféré, voir §DyN-FP ci-dessous).
- **`@derive`** (`a312f34c`/`4ecba8b7`/`7d0000e2`) — module `parser/.../derive/`
  data-driven (registre `DERIVABLES`, 1 fichier/trait) : **Eq, Ord, Hashable,
  ToString, Clone**. Ajouter un dérivable = 1 fichier + 1 ligne.
- **Dispatch `impl Self` sur receveur concret/primitif** (`ecff0029`) — le
  déverrou clé : `x.double()` (x:i32) appelle le corps `impl Self for i32`.
  Mécanisme : `this` sur value-receiver → lecture `Param` (pas deref objet)
  via `FunctionCtx::current_value_self` + `HirFunctionBuilder::with_value_self`.
  **Zéro changement codegen.** Table `HirProgram::impl_self_methods`
  (`{trait_id, receiver, function}`), réservation passe-1 (`preregister_ids`
  `on_trait`), lowering passe-3 (`type_def/trait_def.rs::lower_impl_self_bodies`,
  traits **mono-méthode** seulement), résolution `calls/method.rs::try_impl_self_method`.
  Samples : `impl_self_primitive_dispatch.axle`, `match_type_tag.axle`,
  `dyn_trait_dispatch.axle`, `derive_methods.axle`.
- **Docs** : `.claude/docs/sema/typing/traits-and-generics.md`.

### CHANTIER ACTIF — A1 : tuer l'explosion de factories HashMap/ArrayList/HashSet

**Le problème (vrai, pointé par l'utilisateur).** `hashmap.axle`/`arraylist.axle`/
`hashset.axle` finissaient par une **explosion combinatoire de factories
écrites à la main** (`@link_name("__axle_stdlib_hashmap_HashMap_i32_i64_new")
fn …() { return new HashMap<i32,i64>(); }`, une par paire (K,V)). Cause
diagnostiquée : la stdlib est **précompilée en `stdlib.bc`** et la métadonnée
est **sans corps par design** (`stdlib_metadata/types.rs:53`) ; les corps des
méthodes génériques pur-Axle ne vivent QUE dans `stdlib.bc`, **forcés** par ces
factories (`new HashMap<K,V>()` y déclenche `try_instantiate`). Conséquence : O(K×V)
factories **+ un plafond** (`HashMap<MaClasse,i32>` impossible).

**Décisions tranchées (NE PAS re-débattre) :**
- Le hashing **ne triche PAS** : `hash_key(key)` est un builtin codegen
  (`codegen/builtins/hash.rs`) qui dispatche par type concret après mono
  (string→FFI, i32/i64→SplitMix64 inline, classe→ptrtoint). **Ne pas y toucher.**
- **Pas** de génération programmatique des factories (relocalise la puanteur +
  garde le plafond) — explicitement rejeté.
- Fix retenu = **A1** : porter les corps des templates génériques en métadonnée
  et **instancier côté-user** (corps émis localement → inline runtime, plafond
  levé). Optimise compile (blob +qq classes seulement, `stdlib.bc` rétrécit) ET
  runtime (inline cross-boundary). A2 (embarquer la source + parser à la demande)
  rejeté : coût parse par compilation.

**Baseline perf à battre (avant A1, `./target/release/axle`) :**
`axle bench tests/bench/collections/hashmap_int/hashmap_int.axle -O2` →
**exec 142.99 ± 3.03 ms**, compile 218 ms, binaire 442872 B. Refaire le bench
après #5 (attendre : inline → runtime ≤ baseline ; binaire user un peu plus gros).

**Étapes A1 (chacune un commit vert) :**

1. ✅ **#1 HIR sérialisable** (`98c8f40d`) — `Serialize/Deserialize` sur tout
   l'arbre HIR (ids, `HirType`, ops, `HirPattern`, payloads expr/stmt,
   `HirFunction`/`HirParameter`/`HirLocal`) + `Span` (axle_diagnostics, dép serde
   ajoutée) + `OwnershipKind`/`Mutability`/`VectorizeHint` (axle_common, dép serde).
   Vues empruntées `*Ref<'a>` laissées NON-serde. `HirPattern::Unsupported(&'static
   str)` → `String`. Test roundtrip bincode dans `axle_hir/src/lib.rs`.

2. ✅ **#2 Corps génériques en métadonnée** (`cf04c65a`) — champ
   `HirFunctionExport::generic_body: Option<HirFunction>` (`stdlib_metadata/types.rs`),
   peuplé dans `axle_stdlib/build_modules/metadata.rs` pour les méthodes
   non-native des classes à `type_params` non-vide (ensemble `generic_method_names`).
   Schéma bumpé **5→6**. Carry-only : rien ne le consomme encore, comportement
   inchangé. **Autres sites `HirFunctionExport {…}`** ont reçu `generic_body: None`
   (axle_runtime/build.rs, axle_stdlib/build.rs `function_export`).

**A1 est LIVRÉ et vert** — `HashMap`/`ArrayList`/`HashSet` se monomorphisent
**côté-user** depuis le corps porté en métadonnée, sans aucune factory. Build
workspace + `clippy --all-targets` + `fmt` + `cargo test --workspace` + corpus
d'intégration (compile-and-run, tripwire double-free) + 34 samples collections
(build+run, exit 0) + tous les `tools/check_*.sh` : verts.

3. ✅ **#3 Synthesize avec corps (remapping d'ids).** Nouveau module
   `hir_builder/stdlib_class/generic_template.rs` :
   `synthesise_generic_template_fn` reconstruit chaque méthode-template (et le
   ctor) à partir de `generic_body` au lieu des stubs `is_native`+corps vide.
   Le corps désérialisé porte **quatre catégories d'ids** relatifs au build
   stdlib, toutes re-mappées **par nom** via une side-table portée en métadonnée
   (`GenericBodyRefs { types, fns, strings }` + `HirClassExport.method_slots`,
   schéma **6→7**, peuplées par `collect_generic_body_refs` côté build) :
   - **TypeId** (`User`, `Constructor`, `Method{class}`, `TraitMethod`,
     allocs, `Cast`, `TypeCheck`, `MallocArray.elem`, `CmpBinary.unified_ty`,
     `Field.origin`) → nom (classe propre → `class_id` ; les autres comme
     `IndexOutOfBoundsException` résolus/synthétisés à la demande) ;
   - **FunctionId** (`Function(fid)`) → nom qualifié ;
   - **StringId** (`StringLiteral`, ex. messages de `throw`) → ré-interné dans la
     table de chaînes user (`build_string_map`) ;
   - **MethodId** (slot d'appel interne `this.__rehashInto(…)`) → re-mappé par
     nom dans une **passe post-backfill** `remap_template_method_slots` : le ctor
     occupe un slot dans la table stdlib mais est filtré+appendé côté-user, donc
     les slots glissent. `HirNodeId` ré-alloués (`NodeIdAllocator`).

   Visiteur `StdlibBodyRemapper` (exhaustif, CONV-003/028) ; helper partagé
   `subst::map_user_ids` (clé-closure, `remap_user_id` en devient un wrapper).
   `is_template_body` stampé par `hir_analyses::template_body` (template→true,
   instance→false). Branchements : `register_methods.rs` (méthodes),
   `synthesize.rs` (ctor : remplace `register_external_ctor` quand un
   `generic_body` de ctor existe ; appelle ensuite la passe de slots).
   **Build** : `prediscover` enregistre `Class::__ctor` dans `own.functions` pour
   les classes génériques (sinon le ctor n'était pas exporté).

4. ✅ **#4 Émission locale côté-user — automatique via #3.** Pas de gate
   `link_name` : reconstruit depuis `generic_body`, le template est
   `is_native=false`, `link_name=None`. `clone_method_for_instance` clone donc
   avec `link_name=None` et substitue le corps (branche `if !template_fn.is_native`)
   → codegen émet `define` localement. La passe `template_body` remet
   `is_template_body=false` sur l'instance. **Double-free évité** : le corps porté
   tient déjà les `free_array`/refcount du build stdlib ; un flag
   `HirFunction::carried_body` (posé à la synthèse, hérité par le clone d'instance)
   fait **sauter** `hir_passes::{drop_insertion, refcount_balance,
   escape::promote_stack_allocations}` sur ces corps, sinon ils ré-insèrent /
   désynchronisent les drops (double-free au rehash, free d'un pointeur stack).
   **Précondition contenu owned** : le cleanup par-élément d'un corps porté est
   classé au niveau *template* (élément = `TypeParam` → `ArrayElementCleanup::None`) ;
   la substitution de types ne le re-classe pas. Une collection générique stockant
   des objets owned concrets ne libérerait donc jamais ses éléments → le chantier
   collections-owned (§3.2/§4.1) devra ajouter une re-classification par-instance
   avant de lever la restriction value/primitif. **Design complet (Shared d'abord,
   own ensuite ; lift ABI + inc-on-store/dec-on-drop par instance) :**
   [`.claude/plans/owned-collections.md`](../plans/owned-collections.md). Trois walkers re-mappent les ids
   du corps porté (`metadata::BodyRefCollector` build, `body_remap::StdlibBodyRemapper`
   synthèse, `instantiate::body_subst::BodySubstituter` instance) — tous exhaustifs
   sur les sites id-portants (expr/stmt/pattern/call-target, dont `throw`/`catch`/
   `with`/`super`), à garder en lockstep.

5. ✅ **#5 Factories supprimées.** Blocs `@link_name("__axle_stdlib_…_new")`
   retirés de `hashmap.axle` (12) / `arraylist.axle` (4) / `hashset.axle` (3) →
   `stdlib.bc` ne définit plus aucune instance de collection ⇒ l'instanciation
   user-locale est la seule définition (zéro doublon). Le build régénère
   `stdlib_meta.bin` (schéma 7). Sample plafond :
   `compile_pass/stdlib/collections/hashmap_uncovered_value_dim.axle`
   (`HashMap<i32, i8>` — dimension V hors de l'ancienne matrice de factories).
   *Type-arg classe-user* (`HashMap<i32, Point>`) reste bloqué non par A1 mais par
   le trou d'ownership (`put` stocke un borrow dans le tableau heap → E0513) :
   chantier §3.2 / §4.1, indépendant.

**Garde-fous #3–#5 (tous verts)** : `trait_dispatch.axle` (exit 42) et le corpus
d'intégration ; `tools/check_facade_delegates.sh` + le gate FFI de
`axle_stdlib/build.rs` ; `stdlib_metadata()` panique sur blob invalide (régénérer
après tout changement de schéma). Refs codegen : `should_skip_body_emission(f) =
is_native || is_template_body` ; `declare.rs` `llvm_name = link_name.unwrap_or(name)`.

### Restes DÉFÉRÉS (hors A1) issus de la refonte

- **`extension X : Tr wraps C`** (C12) — reverté : le store-dans-champ d'un
  param `own` double-free, sinon le borrow s'échappe (E0513). **Vrai trou du
  modèle d'ownership**, à reprendre avec le modèle mémoire. Surface lexer/parser
  retirée (token `extension` un-réservé car collision `io/path.axle`).
- **`dyn` fat-pointer réel** (§DyN-FP ; D15/D16) — `dyn Trait` marche via RTTI
  (dispatch hétérogène de **classes**). Le fat-pointer `{data,vtable}` n'est requis
  que pour le `dyn` hétérogène de **primitifs** (`dyn Hashable[]` mêlant i32/string)
  — rare. Plan turnkey complet dans `.claude/plans/codegen-trait-foundation.md`
  (vtables globales → fat-pointer). E0607 réservé (pas encore frappé — il
  reste dans la plage réservée E0604–E0608).
- **`@derive` user-définis** — nécessite un système de macros / derive procédural
  (recette de dérivation in-language). Le registre `DERIVABLES` + l'introspection
  des champs à la compilation sont la fondation ; le futur **annotation-manager**
  (idée utilisateur) en est la porte. `impl Self` multi-méthode aussi déféré
  (table `impl_self` plate = 1 corps/type, mono-méthode seulement aujourd'hui).
- **`@derive` pose la conformance `implements`** — aujourd'hui `@derive(Eq)`
  injecte juste les méthodes (`equals`, …) ; aucun trait `Eq`/`Ord`/`Hashable`/
  `ToString`/`Clone` n'existe (stdlib ni built-in), donc la classe ne déclare
  pas `implements`. Elle satisfait quand même une borne `<T : Eq>` par
  conformance structurelle — laquelle greffe désormais sa ligne `trait_vtables`
  au site d'instanciation (cf. §5.11). À terme : ajouter un hook dans le parser
  qui pose `implements <Trait>` pour le dérivable correspondant **le jour où un
  trait `Eq`/`Ord`/… existe** (sinon le `implements` pointerait un type absent →
  E0014).

- **Cleanup par-élément d'un corps porté figé à `None`** — à la synthèse d'un
  template générique stdlib, `carried_body` classe `ArrayElementCleanup` au niveau
  *template* (élément = `TypeParam` → `None`) et la substitution de types à
  l'instanciation ne le re-classe pas. Une collection générique stockant des objets
  *owned* concrets ne libère donc jamais ses éléments : fuite silencieuse, sans
  diagnostic. À gater en sema (rejet du contenu owned non-value) jusqu'à la
  re-dérivation `ArrayElementCleanup` par instance — chantier collections-owned
  (§3.2 / §4.1).

- **Le modifieur `dyn` n'est pas préservé sur l'AST** — `dyn Trait` se résout au
  parse en le type-trait nommé : le marqueur `dyn` est consommé puis jeté, donc rien
  en aval ne distingue `dyn Trait` de `Trait`. Suffisant tant que le dispatch reste
  RTTI homogène ; à porter sur `AxleType` quand le fat-pointer hétérogène (§DyN-FP)
  en aura besoin.

---

## A. Bugs & correction 🐛

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

### 0.1. Sprint-08 drop/refcount samples — deferred end-to-end proof

The sprint-08 `hir_passes` audits (refcount_balance / drop_insertion /
loop_misc / inline_trivial) are implemented at the pass level with unit
tests locking each fix:

- **Weak alias double-decrement (S1)** — `HeapWeak` is now collapsed like
  an array buffer (`owned_weak_locals`, `peel_to_local`): one `WeakDec`
  per weak slot, declaration alias and (nested) reassignment defused.
  Unit-tested in `drop_insertion/mod.rs`.
- **`FreeArray` declaration alias / `moved_out` / `explicit_freed`,
  `try_unwrap` `explicit_freed` skip** — landed; unit-tested.
- **Nested reassignment defuse** — `defuse_realiased_assigns` walks every
  `Assign` in an expression statement, not only the statement root.
- **`monotonic_break` dynamic-flag miscompile (S2)** — only `flag = true`
  is monotone; any other value (incl. a dynamic boolean) disqualifies.
- **`inline_trivial` arity guard (S2)** — an under-supplied call is no
  longer inlined (would orphan a `Param`).

Outstanding (deferred, behavioural / unverifiable without a build here):
add `tests/samples/compile_pass` proofs for the `FreeArray` path
(`fn make():T[]` + `let b = make(); let a = b;` single-free) and a weak
alias (`let w2 = w1;` single weak-dec), once the surface syntax for a
`T[]`-returning function and weak aliasing is confirmed expressible.
These prove the unit-tested fixes end-to-end against the double-free
tripwires (`cargo test -p axle_cli --test integration`). Owner: `@tests`.

### 0.2. Sprint-08 hir_builder audits (type_def / types / stdlib_class / function) — landed

The four sprint-08 `hir_builder` consolidation audits are implemented:

- **Order-independent inheritance validation** — new pre-pass
  `passes::check_inheritance` (runs after `preregister_field_layouts`)
  rejects a user `class` transitively extending `Exception` (E0001) and
  any inheritance cycle (new **E0032**) on the complete base chain,
  regardless of source order. The order-dependent guard in
  `type_def/class.rs` is removed. Unit-tested.
- **`trait … extends <non-trait>`** now names the illegal form
  (E0001 `trait_extends_non_trait`) instead of dropping it via a
  bare `_ => None`; unknown names still defer to `resolve_type`'s E0014
  to avoid double-reporting. Stdlib modules exempt.
- **`HirParameter::self_param` is the SSOT** — it now emits the canonical
  `HeapOwned<User(class)>` pointer form; the redundant `ty` overrides at
  `builder.rs` / `ctor_init.rs` / `synth_dtor.rs` are dropped.
  `register.rs::ctor_self_param` keeps its override (handle classes
  genuinely need by-value `User`). `preregister_signatures` now skips the
  synthetic `self` for `static fn` (arity matches `convert_method`).
- **Malformed `@link_name`** is diagnosed (E0001 `malformed_link_name`)
  instead of silently falling back to mangling.
- **SSOT docs corrected** — `MONO_DIMS` (`abi/stdlib_symbol.rs`) and
  `HirType::mono_dimension` (`ty/dimension.rs`) now say every Axle class
  collapses to `i64` (was the false "i32 handle classes"); the sole
  decider is documented as `mono_dimension_in`.
- **Dimension-erasure contract documented** — `instantiate/mod.rs` head +
  `method_substitution` describe the `(template, mono_dims)` cache
  collapse (`ArrayList<File>` and `ArrayList<Socket>` share one instance;
  the method return is typed on the first-seen class — sound at the
  binary level, a source-surface limitation). The real fix (index
  `method_substitution` on call-site args) stays `@architect`-scoped.
- The forwarding branch in `try_instantiate` now routes through
  `wrap_class_or_handle` for representation consistency. `synthesize.rs`
  `is_regular_heap` is decoupled from `!fields.is_empty()`.
- Unit tests added across `inheritance_check`, `instantiate/mod`,
  `types/names`, `type_def/mod`, `function/mod` (incl. error cases).

### 0. ACTIVE WORKLIST — UAF / leak teardown blockers

What survives of the L-2…L-5 teardown chantier (B1/B2/B3 = L-4/L-5
landed; closed items live in `git log`). Every step's merge gate is
the anti-double-free tripwires (`cargo test -p axle_cli --test
integration` compiles+runs the whole corpus; a double-free shows as
exit `None`/SIGSEGV).

**B4 — Handle-class drop (L-2, e.g. HashMap) — RISKIEST, do last.** A
handle is an `i64` (`HirType::User(id)`, `id ∈ stdlib_handle_classes`);
`let m2 = m` copies the i64 → aliasing, naive per-local delete
double-frees. AND no `__dtor`/`_delete` is synthesised for handle
classes today. Needs a single-owner analysis for `i64` handle locals
(move semantics or an origin map) + a registered teardown shim. The
B2 alias machinery (DropArray skip set) is the model.

**B-S2 open increments** (leak-only, never double-free; the core +
ctor-throw cases are landed — see
[`memory/runtime/destructors.md`](../docs/memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception"):
- (ii) propagation to an enclosing `try` in the *same* frame (codegen's
  case-A path drains only synchronized cleanups);
- (iii) a throwing call buried in a block-expression (stamped with the
  outer scope, missing the inner-block locals).

---

### 2. Open runtime bugs

Surface bugs surfaced by the stdlib compile_pass coverage sweep
that still need investigation or are dependent on bigger fixes:

Bugs surfaced by the public-book snippet-compilation sweep (each
reproduced with a minimal program through `axle build` + run):

- **Stale embedded stdlib metadata degrades `throws` contracts
  silently.** Re-diagnosed: native exceptions propagate correctly
  through callees AND coroutines at HEAD (pinned by
  `native_throw_through_callee.axle`). The earlier "swallowing"
  repro ran a CLI whose embedded `stdlib_meta.bin` predated a stdlib
  rebuild — in that state `Socket` resolved without an import but
  its methods lost their `throws` lists, so codegen skipped the
  post-call polls. The stale-artifact window is the real issue: a
  metadata/stdlib-archive version stamp checked at CLI startup (or a
  build.rs dependency tightening) would turn the silent degradation
  into a loud error.
- **`await` on the unwind edge leaks live owned-locals (no try-scope).**
  The post-`await` poll calls `emit_post_call_unwind_check(cg, None)`
  (`concurrency/await_op.rs`). On the no-try-scope propagation branch,
  `emit_call_site_unwind_cleanups` is a no-op when `call_id` is `None`,
  so a `Shared<T>` / `T[]` / owned object live at the `await` point is
  not dec'd / freed when the awaited computation surfaces an exception
  out of the frame — a leak (and a skewed `Shared<T>` refcount), not a
  UAF. A throwing *call* receives its `call_id` and purges correctly;
  `await` is the asymmetric path. The fix is to extend
  `drop_insertion`'s `CallIdCollector` to stamp `Await` / `AwaitTimeout`
  nodes with the live owned-local list and pass `Some(await_expr.id)` —
  deferred from the sprint-08 exception consolidation because it widens
  a sema collector (a behavioural expansion) rather than an
  iso-semantic fix. The nominal (non-throwing) await path is unaffected.
- **Enum owning payloads.** C-style enums (backing type, discriminants,
  variant match patterns, exhaustiveness) and **scalar payload variants**
  (`Circle(i32)`, `Rect(i32, i32)` — construction + destructuring via an
  inline tagged union, no allocation) are implemented. The remaining gap is
  **owning payloads** (`string`, objects, dynamic arrays): they need a
  tag-keyed drop (`DropEnumPayload`) + escape integration, so the enum
  declaration currently rejects a non-scalar payload field with E0001.
- **`std/io` async streams segfault at runtime.** `FileInputStream.readAsync`
  / `FileOutputStream.writeAsync` (instance `native fn` returning `Future<…>`
  via the `Offload` worker, mirroring `Socket.readAsync`) compile + link but
  SIGSEGV when run. The net async path works, so the suspect is marshalling an
  `i8[]` buffer argument to an instance `native fn` on a handle class (net
  passes scalars/strings, not arrays). The architecture is settled — async on
  the concrete file streams, never on `File` — and the native shims live in
  `git log` (removed from `native/io/` until the runtime path is fixed). The
  `.axle` methods are withheld so no segfaulting API ships.
- **`own` / `shared` trait-typed fields are parse-only.** A field like
  `source : own InputStream` parses (commit 98b9f37c) but has no sema/codegen
  lowering, so storing a trait value in an owned field + dispatching
  through it SIGSEGVs codegen. This blocks the polymorphic `BufferedInputStream`
  / `BufferedOutputStream` (wrap any `InputStream` / `OutputStream`); `std/io`
  ships file-only text wrappers (`BufferedReader` / `BufferedWriter` /
  `PrintWriter` over a `FileInputStream` / `FileOutputStream`, handle-steal) as
  the stopgap.
- **Enum modernization — remaining blockers.** The `enum as <int>` cast +
  facade pattern (shipped for `LogLevel`) modernizes a native-fn module
  cleanly, but two cases are still blocked:
  - **Enum-typed builder method on a native handle class** (e.g.
    `HttpRequest.setMethod(HttpMethod)`). A pure-Axle facade method delegating
    to a `native fn __…Raw` flips the class out of handle-class status: the
    detector in `stdlib_class::synthesize` keys "regular heap vs native i64
    handle" on *"has any non-native method"*, so the facade makes `new` take
    the struct-alloc path with an uninitialised handle → double-free at
    runtime. A field-shape discriminator doesn't work either (regular classes
    like `FileInputStream` also have a single `handle : i64` field + compiled
    methods). Needs a real discriminator (native `_new` presence, or
    facade-over-native vs real-body). `HttpMethod` is parked until then.
  - **DayOfWeek** (datetime) deferred — low value vs the 7-branch int→enum
    facade + native-shim rename boilerplate.
  - *Cross-module enum + class reference at self-build is no longer a
    blocker:* prediscovery now captures enum declarations (with const-folded
    discriminants) and class-method signatures, and `scoped_path` /
    `lower_type_ref` synthesise an enum from metadata on demand, so a sibling
    module names an enum type, writes `Enum::Variant` (bare or imported), and
    calls a sibling class's methods at the same build pass. A still
    *module-qualified* variant path (`fs::SeekOrigin::END`, where the namespace
    is `fs::SeekOrigin` not a bare/imported `SeekOrigin`) stays unresolved —
    `scoped_path` treats it as a complex namespace; `use …::SeekOrigin;` then
    bare `SeekOrigin::END` works.
- **No virtual dispatch (documented behaviour, design pending).** A
  base-typed receiver always calls the base method — including
  `this.method()` inside a base-class method. User `trait`s are
  declaration-only: `implements` conformance is not checked and
  trait-typed values are rejected. The book presents inheritance
  as field/API reuse and avoids claiming polymorphism; revisit both
  together when RTTI-based dispatch lands.

- **`ThreadPoolExecutor` — sema wiring landed, dispatch still
  missing.** `stdlib_meta.bin` carries `trait` declarations
  (`1829d0a0`) and sema synthesises them on demand via
  `stdlib_class::synthesize_trait` (`6180bd74`,
  `lower_type_ref` falls back to `find_trait_any_module`
  when `User(name)` isn't a class). The conservative skip in
  `synthesize_module_namespace` was relaxed to allow trait
  refs through. Remaining work: validate
  `class X implements Y` conformance against the synthesised
  trait methods, and wire the actual `Runnable` callback
  ABI for `execute(task: Runnable)` — both gated on lambdas
  (§3.5).

- **`axle_mutex_destroy` codegen cabling missing.** Runtime FFI
  + `HirStmtKind::MutexDestroy` variant + codegen lowering all
  exist ; the cleanup-pass producer side (recognising a binding
  whose lifetime owns a mutex slot) is the open hook. No user
  surface today produces such bindings — `synchronized (lock)`
  operates on stable globals or struct fields, so the runtime
  registry doesn't grow under current programs. Will require
  wiring once a stdlib `Mutex<T>` user API lands.

- **Exception payload heap cleanup for subclass layouts > base
  size (sprint-01 MEMORY G-01).** Today every native throw shares
  one thread-local 24-byte placeholder ; once user-subclass
  exceptions carry their own fields (gated on field-inheritance,
  §11.4), each throw allocates a layout-matched instance via
  `libc::malloc` that must be freed at `axle_take_exception` /
  unhandled-handoff time. Track lifetime through the same
  ownership infra above.

- **DSE store-forwarding bookkeeping under watch.** The compound-assign
  init-store miscompile (`let mut x : f64 = 9.0; x /= three();`) no
  longer reproduces, but the implicated bookkeeping
  (`assignment::{compound, track_pending_store_for_dse,
  record_gep_store_forwarding}`) is still live; the exact repro is
  pinned as `tests/samples/compile_pass/optimize/compound_call_keeps_init_store.axle`.
  Nothing to do unless the tripwire reddens.

- **`axle_lsp` hover on inlined identifiers** — mitigation in
  place : LSP disables `inline_trivial` via
  `AnalyzeOptions::with_inline_trivial(false)`. Tripwire if the
  toggle is removed.
- **`axle_stdlib::handles::with_or_default` race window** —
  closure read while another thread frees the handle. Investigate
  during §16.1 concurrency-fixture sprint.
- **`#[axle_native]` proc-macro panic-cross-FFI = UB** — if a
  native fn panics, unwinding crosses the C ABI. Covered as a
  by-product of the syscall layer chantier (§3.4) which routes
  every native fn through a `Result`-returning shim.
- **Cross-platform codegen (Windows MSVC vs Linux ELF vs macOS
  Mach-O)** — tests thin ; gated on CI matrix expansion.

---

#### 4.1 Handles cycle of life (P1)

- **Codegen emits automatic `close()`/`release` at scope end**
  for non-escaping bindings to `Closeable` classes and to all
  handle-backed stdlib collections. Today every `new HashMap()`
  in a loop leaks structurally — the registry was killed in the
  raw-pointer migration, but bare `Box::into_raw` returns still
  require an explicit free that codegen does not emit. Extend
  the existing `defer` / cleanup mechanism to the `Closeable`
  trait.

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut` until codegen scope-end emission lands.
  Pick one before exposing handles in user-defined classes.

## B. Features ✨

*Capacités langage / stdlib nouvelles. §3 (native→Axle) et §15 (chantiers audit) sont les gros chantiers stratégiques.*

### 3. Native → Axle migration (strategic)

The runtime-stability review framed the right line of partition:
**native = OS boundary, Axle = data structures and logic**. Today
native has overshot — collections, StringBuilder, even some
pure-algo modules (checksum, version) live in Rust. The strategic
chantier is bringing those back inside Axle's memory model
(escape analysis, arena, refcount, deterministic free). It is
gated on language extensions that don't exist yet.

#### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

#### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works;
  dynamic-size buffers + grow + memcpy need `axle_arena_allocate`
  / `axle_heap_alloc` callable from `.axle` source, with pointer
  arithmetic primitives.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
- **Heap array-local teardown — the real scope of audit L-4 (OPEN,
  soundness-critical).** Exploration corrected the audit: the leak is
  **not** huge-only. `promote_array_size` (`hir_builder/stmt/var_decl`)
  rewrites every heap-backed array local — `let a : T[N] = T[N](v)`
  (`ArrayRepeat`) AND `let a : T[] = malloc<T>(n)` (`MallocArray`),
  every tier — to type `HeapOwned<T>`. So `drop_insertion` never matches
  `is_heap_array` (`Array{Dynamic}`) on them and **all heap array locals
  leak** (libc *and* huge). Two complications make a correct fix the
  unified tier+alias-aware teardown the audit describes, not a small
  patch:
  - **Two layouts.** `ArrayRepeat` allocates `count*elem` with **no**
    header (free base = `ptr`); `MallocArray` writes a 16-byte
    `[capacity|length]` header (free base = `ptr - 16`,
    `ARRAY_CAP_OFFSET`). The free site must know which.
  - **Tier ordering.** The libc-vs-huge tier (`HirAllocStrategy`) is
    stamped by `alloc_routing` in phase 5, *after* `drop_insertion`
    (phase 3). The exact huge byte-size is `static_buf_count * elem_size`
    (+16 for `MallocArray`); `static_buf_count` is on `HirLocal` (Some
    only for constant N — and huge only fires on constant N, so it is
    always present where needed). Freeing an mmap'd huge buffer with
    `libc::free` is the deallocator-mismatch UB; it needs
    `__axle_runtime_huge_free(base, size)` (which self-routes munmap vs
    free). No `HUGE_FREE` ABI const exists yet.
  - **Alias/escape.** Registering these locals must reuse the existing
    `owned_origins`/`is_alias` collapse (for `let b = a`), `moved_out`,
    return-referenced, and `transition_consumed` skips — the same bar
    `is_heap_array` already passes. A naive free double-frees (the
    aliasing class `control_flow/match_nested_struct.axle` exercises).
    This is the genuine L effort; do it on a fresh budget with the
    anti-double-free tripwires as the merge gate.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops).
- **`hashCode(t: T)` generic.** Without trait dispatch or
  reflection, hashing arbitrary `T` is impossible from pure Axle.
  Rust impls cheat via `Hash` impl per mono dim; Axle needs an
  equivalent (`trait Hashable { hashCode() }` with required
  implementation, or compiler-synthesised hash by mono dim).
- **`cfg`-like platform conditionals.** Cross-platform syscall
  bindings need `#[cfg(windows)]` / `#[cfg(unix)]` equivalents on
  the Axle side. Today the only path is doing platform branching
  inside a `axle_runtime::syscall` Rust wrapper.

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

#### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle`; `native/core/` holds only its `mod.rs`. `native/io/` was gone
until async landed — it now holds `io/async_io.rs` for `readFileAsync` /
`writeFileAsync` (offload workers, no readiness fd).
Remaining native surface (~292 exports across 35 files) and why:

- `native/concurrent/` (threads, locks, channels, atomics, latches) —
  OS threads + parking_lot; stays native by design.
- `native/net/` (socket, http, dns, inet, timeout) — syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/system/` (process, env, cli, log, sysinfo) — OS boundary.
- `native/time/` (time, datetime) — clock syscalls + tz database.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (json, regex, text, uuid) — regex/json engines are
  the next candidates once dynamic raw alloc + generics land (§3.2);
  uuid needs the random stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

#### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::system::process.rs`,
`io/file.rs`, `net/socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

#### 3.5 Long-term enabler: lambdas

Per remaining.md v1 estimate: ~2 weeks. Anonymous fn + closure
capture struct, `captures: Vec<LocalId>` on `HirLambda`, dedicated
`EscapeCollector` walker. Unblocks:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `Thread.start(runnable)` + `ThreadPoolExecutor.execute(task)`
  (today UOE because the Runnable callback ABI is missing)

#### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `native fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is the first such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8).

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_dtor` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

---

### 5. Sema work

(Module-qualified import access — `use std::numeric::math; math::sqrt(2.0)`
— is shipped; closed items live in `git log`.)

#### 5.2 Multi-day sema features

- `consume::check` is **branch-blind**. False positive E0280 on
  `if/else` branches that each consume an `own<T>` exactly once.
  Make the flow-sensitive tracker default.
- Flow-ownership loop tracker false positives on rebind in scope.
- `spawn fn(&local, ...)` capture-borrow detection. Axle has no
  surface `&` operator today; escape analysis may need extension
  when stack-allocated args reach a thread.
- Double `await` on the same future — sema linear analysis.

#### 5.3 Checked vs unchecked exception refinement

Sema accepts any `throw e` deriving from `Exception` without
distinguishing checked / unchecked. Refine E0005 to require the
`throws` clause on checked exceptions
(`IOException` / `ParseException` / `InterruptedException`
families). `RuntimeException` and descendants stay unchecked.

#### 5.4 Definite-assignment check (E0502)

Source (folded) : sprint-01 sema checks audit, item C5.

Lattice-based dataflow (`Uninit` / `Init` / `MaybeInit`) over
locals to catch reads of potentially-uninitialised values across
branches. Unlocks E0502 (currently reserved but never emitted)
and is a precondition for sprint-01 F-03 (ctor-throw with uninit
fields). Touches `checks/ownership/flow/` and adds a new
`checks/definite_assignment.rs`.

#### 5.5 Type-test narrowing (`is T` pattern)

Source (folded) : sprint-01 sema checks audit, item A6.

Extend the existing `null_scope` narrowing from `x != null` to
`x is T`. Requires the runtime RTTI tag (already emitted by
codegen for heap classes) and a sema-side `type_test_state` keyed
by `LocalId`. Unlocks ergonomic catch handlers and pattern
guards that currently force a cast.

#### 5.6 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker handles `Bool` only ; extend to enums
(once enums-with-data land — PROP-045) and to sealed class
hierarchies for exhaustive catch arms. Gated on RTTI dispatch +
enum support.

#### 5.7 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design (`assignability/mod.rs:82-91`).
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the native fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

#### 5.9 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/async-exceptions.md`](../docs/sema/transforms/async-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. Blocked on first-class lambdas/closures
  (the handler is a function value) — see §3.5 lambdas. Until then,
  `try`/`catch` around the `await` / `.timeout()` is the idiom.
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).
- **Cancellation frees owned strings only** — a timed-out / cancelled
  frame frees its `AxleString` fields but not other heap values
  (`coro/consume.rs` teardown). Non-string heap held across a cancellable await
  leaks.

#### 5.10 Trait → super-trait subtyping ✅

`assignability::is_subclass_of` accepts a *sub-trait → super-trait* value:
a value typed as `Reader` (where `trait Reader : Closeable`) flows into a
`Closeable` slot. The trait-target case branches a trait `sub` onto
`axle_hir::program::trait_chain_reaches` (the same walk conformance and the
vtable build use), so the relation is consistent everywhere.

#### 5.11 Trait / generics surface — mostly wired, residual edges 🟢

The type-system refonte landed several surfaces whose grammar parsed but
whose semantics were not wired. They are now **wired and compile-tested**
(`compile_pass` + `compile_fail` samples), with the public docs
(`docs/src/language/generics-and-traits.md`, `recipes/oop.md`) and internal
docs (`sema/typing/traits-and-generics.md`, `language.md`) in sync. Shipped:
`match type` clean diagnostics (E0602), `impl Self` delegation dispatch,
default trait method bodies (graft), bound-method dispatch through a type
parameter, generic free functions, `when T : Bound` conditional methods, and
primitive→trait box-on-coercion. The items below are the **residual edges**
that remain (not blockers); the items are kept as **stable, non-sequential
ids** so doc / sample cross-references stay valid.

**Landed (correctness, this sweep).** Now true and verified, kept here only as
a record until the next consolidation prunes them: (a) a class satisfying a
`<T : Trait>` bound **structurally** (no `implements`) gets its `trait_vtables`
row grafted at the instantiation site (`bounds::graft_structural_impl`), so a
call through the type parameter dispatches correctly instead of hitting an
empty row; (b) **trait → super-trait** subtyping (§5.10); (c) a checked
exception on a trait method's `!` set is enforced at a **trait-typed call
site** (E0005); (d) trait conformance **re-checks the full base chain**, so a
drifting inherited / override signature is caught (E0029); (e) a **static**
class method never satisfies an instance contract (reported missing, E0026);
(f) a **multi-method** trait's `impl Self` primitive is rejected at the bound
(E0601) instead of producing a short vtable row. No new `E06xx` codes were
minted — these reuse E0005 / E0026 / E0029 / E0601.

**Still deferred (re-documented, not closed).** Owned-trait representation
(single-free of an escaping boxed primitive, `String` boxing, `own`/`shared`
trait-typed fields parse-only, per-element cleanup of a carried body — §5.11.5
and the carried-body item above); the real `dyn` **fat pointer** +
heterogeneous `dyn Trait[]` (§DyN-FP); **cross-crate / stdlib trait default
bodies** (metadata schema bump, §5.11.2); `match type` driven by a **free**
generic function's type parameter (`fn f<T>() { match type T { … } }` — the
fold runs at class-method instantiation, the free-fn path is unverified;
confirm the failing stage before wiring). New deferred item: a **zero-implementor
trait used as a value** is unguarded — its `trait_vtables` row set is empty, so
typing a value as such a trait could ICE at codegen; needs a sema guard and a
dedicated code later.

1. **`when T : Bound` conditional methods — wired, primitive edge closed.**
   Wired: `when`-block methods are lowered to gated template methods
   (`type_def::when_methods` → `HirProgram::class_when_methods`) and
   materialised onto each satisfying instantiation
   (`instantiate::when_materialise`, reusing the shared `bounds::satisfies`
   predicate); a non-satisfying instantiation leaves the method out (a call
   stays `E0015`). The former primitive edge — a trait-method call on a
   *primitive* gated/bounded value lowering to a `TraitMethod` target with no
   RTTI row — is closed: after instantiation the post-pass
   `hir_passes::prim_bound_dispatch` retargets every primitive-receiver
   `TraitMethod` call to the primitive's static `impl Self` function (mirroring
   `try_impl_self_method`), so `Caller<i32>.apply` dispatching `item.mark()`
   reaches the `i32` body. Class-typed values keep the RTTI `TraitMethod` path.

2. **Default trait method bodies — one residual edge (cross-crate).** The
   feature is wired for both dispatch shapes. A class may omit a defaulted
   method and inherit it: conformance reads `HirTraitMethod.has_default`;
   pass 1 (`preregister_ids` → `type_def::reserve_trait_default_grafts`)
   reserves the graft `FunctionId` and records the
   `program.trait_default_impls` entry from the AST, and pass 3
   (`type_def::fill_trait_default_bodies`) lowers the body once the class's
   members exist. **Static dispatch** (concrete receiver) falls back through
   `trait_fallback::try_trait_default_method`; **dynamic dispatch** (a
   trait-typed receiver) works because `hir_analyses::trait_vtables` fills an
   omitted contract slot with the grafted default's fid (so a `TraitMethod`
   call no longer hits an empty row and ICEs). Reserving the fid + entry in
   pass 1 also makes the graft **order-independent**: a call lowered before
   the class is declared resolves it (no longer E0015). Samples:
   `compile_pass/oop/default_trait_body_{inherited,overridden,dynamic,forward}.axle`.
   Residual edge: **cross-crate / stdlib traits** — the default *body* lives
   on the AST `TraitDecl`, not in `stdlib_meta`, so a default on a trait
   loaded from metadata is still not grafted (`has_default` reconstructs as
   `false`, the body is absent). Carrying default bodies through the metadata
   blob is a larger schema change (serialise the lowered body, bump
   `stdlib_metadata` version); deferred, not a blocker (no shipped stdlib
   trait currently declares a default body).

4. ✅ **Generic class owning an `own` heap-class field — fixed.** A
   `class W<T> { v : T, constructor(own v : T) { this.v = v; } }`
   instantiated with a **class** argument (`W<Tag>`, `Box<Point>`) now
   compiles and runs clean. Root cause was **not** the carried-body
   per-element limitation but the **arena escape walker**: a `new T()`
   passed as an `own` constructor argument was tied to the (stack/arena)
   container's lifetime like an inline aggregate child, so it was
   arena-promoted — then the synthesised destructor's `libc::free` and the
   per-frame arena reset both reclaimed it (double free). Fix: the arena
   walker now reads the constructor's parameter ownership
   (`hir_passes::escape::build_ctor_ownership` → `ctor_retains_arg`) and
   frame-escapes an `own` argument, exactly as the plain-call path does, so
   the moved-in object stays heap-resident. A second, latent
   use-after-free surfaced once the SIGABRT was gone (`let p = b.get();
   return p.x;` freed `b` — whose owned field `p` aliases — before the
   read): `drop_insertion` now hoists a returnable-POD return/tail value
   into a temp before the scope-exit frees whenever any owning binding is
   live (`has_owning_binding_in_scope`), so the scalar copy never reads
   freed storage. Samples: `compile_pass/generics/edge_generic_box_class_
   field_{single,two_inst}.axle`, `edge_generic_pair_class_fields.axle`
   (run with `// EXPECTED_EXIT`).

5. **Primitive→trait coercion — wired at every slot; one residual edge
   (escaping single-free).** Wired via **box-on-coercion**
   (`calls::trait_box::try_box_coercion`): a primitive flowing into a
   trait-typed slot it satisfies via `impl Self` is wrapped in a synthesised
   one-field box class (RTTI tag at offset 0) whose per-method unbox shims
   tail-call the `impl Self` body; `hir_analyses::trait_box_synth` adds the
   `trait_vtables` row, so `trait_dispatch.rs` is unchanged (class→trait stays
   zero-cost). The coercion now fires at **every** primitive→trait slot: the
   call-argument and ctor-argument boundary (`signature.rs`, `allocation.rs`),
   the variable-init boundary (`stmt::var_decl`, `let x : D = 42;`) and the
   function-return boundary (`stmt::return_stmt` against the pinned
   `current_return_type`, `fn make() : D { return 42; }`); the late
   return-type check is box-aware. The escape analysis stack-allocates a
   non-escaping box (no drop) and heap-allocates an escaping one. **Residual
   edge:** an escaping heap box reached through a *trait-typed binding* is
   currently **conservatively leaked** (memory-safe — no double-free, no
   use-after-free), because a trait-typed binding is a borrow-view
   (`User(trait)`, not `HeapOwned`) that neither `drop_insertion` nor
   `synth_dtor` claims. True single-free under escape needs an **owned-trait
   representation** (`own D` / boxed-trait) — the documented follow-up.
   Because the box carries no destructor, **`String` stays excluded from
   `is_boxable`**: an escaping boxed `String` would free its computed buffer at
   the creating scope while the box still points at it (use-after-free).
   Re-enabling `String` is gated on the owned-trait representation landing
   first (box owns + frees its field exactly once under escape).

Note: `dyn Trait` is a clarity marker over the RTTI path today (no real
fat pointer); that is a deliberate impl note, not a bug — see
`sema/typing/traits-and-generics.md`.

---

#### 6.1 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

Polling follow-up still open:

- `readonly` / `memory(read)` attribute on `axle_has_exception`
  to let LLVM hoist the load out of loops (blocked on inkwell
  0.6 exposing the typed `memory(read)` builder).

### 8. SIMD — shipped surface + follow-ups

The SIMD subsystem is landed end-to-end (`.claude/docs/simd/README.md`
status table, all ✅): `HirType::Vec` + the `f32x8`-family type names,
method-surface dispatch in three forms — value receiver
(`v.sum()` / `v.fma(b,c)` / `v.store(buf,i)` / `v.lane(k)` /
`v.withLane(k,x)` via `dispatch_vec_instance`), index sugar `v[k]`, and
the producer/static form (`f32x8.splat` / `load` / literal +
`f32x8.sum(v)` alias) — covering `splat` / `fma` / `sum` / `max` /
`min` / `select` / `shuffle` / `load` / `store` / `eq` / `movemask` /
`lane` (extract) / `withLane` (insert) + the literal constructor;
vector `+ - * /` with the lane-wise div/mod guard, `@vectorize` /
`@unroll` hints + heuristic `loop_unroll` stamping, the sema-side
`auto_vectorize` rewrite, and the `__axle_simd_init` runtime CPU
dispatch (Baseline/V2/V3/V4).

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **`@assume_no_alias` directive** — `@vectorize` / `@unroll` ship; a
  user-pinned no-alias hint (→ `!alias.scope` metadata) is not parsed.
  Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its not-covered list lives in
  [`simd/auto-vectorize.md`](../docs/simd/auto-vectorize.md).
- **`array_idioms` × `uninit_alloc` redundant calloc** — `array_idioms`
  (`run_pre_check`) canonicalises a non-zero exhaustive fill loop into an
  `ArrayFill` before `uninit_alloc` (`run_post_check`) can flip the
  preceding zero-`ArrayRepeat`'s `uninit_ok`. The follow-up is then an
  `ArrayFill`, not a `ForOf`, so `uninit_alloc` no longer matches it and
  the buffer keeps its calloc — a full `memset(0)` followed by the
  `ArrayFill`'s `memset` over the same memory (one redundant traversal,
  never a correctness fault). Recover it by folding `uninit_ok = true`
  on the decl in the same step that emits an exhaustive `ArrayFill`
  (a `flip_uninit_before_full_fill` peephole). Documented in the
  `array_idioms` module `//!`; correctness locked by
  `compile_pass/arrays/s08_zero_alloc_then_full_fill.axle`.

---

#### 11.2 Stdlib modules outstanding

- **IO complet** — `trait InputStream` / `OutputStream` /
  `Reader` / `Writer` + concretes (`FileInputStream`,
  `FileOutputStream`, `ByteArrayInputStream`,
  `ByteArrayOutputStream`, `Scanner`). Gated on trait
  dispatch.
- **Net layer** — `class InetAddress` (déjà partiel),
  `class HttpRequest` / `HttpResponse` builders + `HttpClient.send(req)`,
  `enum HttpMethod` (gated on enums).
- **Concurrent** — `class Executors` factory,
  `trait ExecutorService` + `class ThreadPoolExecutor` (bridge
  avec `Future<T>`), `trait Condition`, `AtomicReference<T>`
  (gated on generics), real `Thread.start(Runnable)` (gated on
  closures).
- **Date / time** — `class LocalDateTime` (year/month/day wrappers
  + `plusDays` / `format`), `class ZonedDateTime` (timezone, gros).
- **Process spawn** — `class ProcessBuilder` (command, args, env,
  redirect stdin/stdout/stderr), `class Process`
  (`waitFor`/`exitValue`/`destroy`/streams).
- **Boxing wrappers** — `class String`, `class StringBuilder`,
  `class Integer` / `Long` / `Double` / `Float` / `Boolean` /
  `Char` avec `MIN_VALUE` / `MAX_VALUE` + `parseX` static
  overloads. Gated on overload resolution FFI.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`,
  `std/json` (validate seulement aujourd'hui, pas de modèle de
  type).
- **`Result<T, E>`** Rust-like — pas urgent (`T?` couvre 80%).

### 19. Multi-crate / workspaces — follow-ups

Rust-style multi-crate landed: `axle.toml` `[workspace] members` +
`[package] kind = "bin"|"lib"`, the crate dependency graph
(`axle_project::workspace`, cycle-detected + topo-ordered),
`resolve_workspace` (per-crate merge keeping cross-crate `use`),
`axle_sema::analyze_workspace` (per-crate namespace via the IdTable
`base`/`local` split, `ExportTable` for `pub` visibility, cross-crate
`use dep::Item` + qualified `dep::item(..)`, crate-symbol mangling
`__axle_crate_<crate>_<item>` for non-root crates), `axle build` workspace
path, `axle new --lib`. Two crates may declare the same bare name; E0027
(item not found) / E0028 (item not `pub`) gate cross-crate references.

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types
  today; the inline qualified-type path falls through to E0014. Wire it
  in `types::resolve_named` via `ctx.resolve_crate_item` when a path
  root is a dep alias.
- **E0026 (unknown crate alias)**: retired before landing — an unknown
  `use foo::x` root falls back to the opaque-import path and a qualified
  `foo::x()` to callee-not-callable. Re-introduce a dedicated diagnostic
  if the fall-through proves confusing in practice.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.
- **Java-style visibility deprecation**: `public`/`private`/`protected`
  still parse (mapped to the same `Visibility`); migrate samples to `pub`
  and eventually drop the Java keywords.

---

### 15. Audit-driven strategic chantiers

Large multi-week initiatives surfaced by `.claude/audit/sprint-0{1,2,3,4}/`
that have detailed plans on disk but no implementation yet. Each
bullet is a *chantier*, not a one-off task — pick the audit doc
when starting one for the full algorithmic plan.

> **Sous-chantiers répartis par catégorie** (numéros stables) : **15.1 / 15.4 / 15.5 / 15.6** (features) restent ici ; **15.2 incremental build** + **15.3 fuzzing** → Partie E (Tooling) ; **15.7 LSP taxonomy** + **15.8 sema↔codegen contract** → Partie D (Refactor) ; **15.9 perf catalogue** → Partie C (Perf).

#### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source : `.claude/audit/exceptions/AXLE_CAPTURE_README.md`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `throws` clause
(consumes the clause, so callers don't need their own `throws`).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

#### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-world surface is shipped: `spawn` → `Task<T>` (`.join()` /
`.isAlive()`), `async fn` → `Future<T>` (`await`), real coroutine
state machines (`hir_passes/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- ~~Reactor / event loop + non-blocking IO~~ — SHIPPED: `poll(2)`
  reactor (`TaskEntry::Io` + `IoPollable`) for sockets, worker
  offload (`TaskEntry::Offload`) for files / DNS / HTTP, re-entry
  guards in the machines. Remaining refinements: epoll/kqueue for
  >1024 fds (poll(2) scales linearly), a bounded offload pool
  (thread-per-call today), Windows reactor (offload fallback today),
  and readiness-result reuse (the park's poll result is discarded;
  rounds re-attempt every op).
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes), E0724 spawn-of-async (thread + coroutine composition).
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `async_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
- **Liveness-minimised frames** — `async_lowering/frame.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (trait ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-awaited
  Future leaks its frame, a never-joined Task its join handle (same
  contract; documented).
- **Sharpen `may_throw`'s conservative Await taint** — exception marshaling
  across spawn threads now propagates (worker→joiner via the `StashedException`
  join payload), so the residual is only the over-broad Await taint in the
  `may_throw` analysis.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **`SOCK_NONBLOCK` is Linux/BSD-only** (`net/async_io_sys.rs`, behind
  `#[cfg(unix)]`): would fail to compile on Apple targets. macOS is not a
  CI target today (Linux + `x86_64-pc-windows-gnu`); when it becomes one,
  switch to `socket(2)` + `fcntl(O_NONBLOCK)` (portable POSIX).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Task<T>`/`Future<T>`; `HirAwaitTimeout` could carry
  an `AwaitRuntime` (it is Future-only today); `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

#### 15.5 Syntax coherence sweep (85 propositions)

Source : `.claude/audit/sprint-03/SYNTAX_COHERENCE_18_06_2026.md`
§9 catalogue. 26 P0 + 33 P1 + 26 P2/P3 propositions. Shipped by the
concurrency-coherence pass: PROP-017 (the async surface is now real,
not spec-only), PROP-059 (dedicated `spawn builtin` E0713 message);
PROP-068 (async lambda parsing) stays gated on closures. P0
highlights :

- PROP-001 : rename `boolean` → `bool` everywhere (lexer, parser,
  AST, HIR, stdlib `.axle`, samples, docs).
- PROP-002 : adopt `T?` nullable suffix at parser, drop `T | null`
  shape from samples.
- PROP-003 : remove C-style function declaration (type-first, only
  `fn` and `native fn` survive).
- PROP-004 : remove `for-in`, keep only `for-of`.
- PROP-011 : ~~enforce `abstract class` not instantiable~~ — obsolete:
  the `abstract` keyword was removed (E0022-E0025 retired); contracts
  go through `trait`.
- PROP-019 : remove `unset` keyword (no longer in spec).
- PROP-021 : reject top-level globals (E0706).
- PROP-024 : reject `string + null` strict.
- PROP-040 : visibility for top-level fn/class/method.
- PROP-048 : add missing compound assigns (`<<=`, `>>=`, `&=`,
  `|=`, `^=`, `??=`, `&&=`, `||=`).
- PROP-049 : extend `?.` to call/index (SafeMethodCall,
  SafeIndexAccess).
- PROP-052 : parse `fn(T) -> R` type for first-class functions.
- PROP-057 : module-qualified `use` (= §5.1 here).

Each proposition is independent unless marked otherwise ; the
audit table includes the suggested prompt and tests to touch.

#### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link_name` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `time/{time,datetime}`,
`system/{cli,env,log,process,sysinfo,system}` — each migrates onto the
§3.4 syscall layer when reached. Permanent-native (design decision, not
pending): `regex`, `concurrent/*`, `net` resolution, RNG global state,
`handles.rs` / runtime.

## C. Perf ⚡

*Gains de débit ; sains par omission aujourd'hui (aucune régression de correction).*

#### 6.2 Sema → HIR enrichment (move decisions out of codegen)

The "sema decides, codegen reads" contract (CONV-001) holds: every
divergeable fact (nonnull on params / field loads / local loads,
auto-vectorize / loop hints, `tail_position` via `CallEffect`) is
sema-stamped and read off the field; the per-callee facts (`purity`,
`termination`, `arena_usage`, `throws`) are program maps read at
declaration time, not call-node facts.

The one residual — TBAA leaf (`optimization/metadata/tbaa.rs`), pointer
alignment, Bool/Char range — is matched on `&HirType` but is a pure total
function of the type (no competing sema decision), so there is nothing to
diverge today. It becomes a real "sema decides" win only when §6.3 makes
the alias class hierarchical (per-field offsets + scoped `noalias`); at
that point stamp an `AliasClass`/`AccessMetadata` on the access nodes and
thread it to `typed_load`/`typed_store`.

#### 6.3 LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS)

Three high-value annotations missing from codegen's emission path:

- **`allocsize` / `allockind` / `alloc_family` on allocators**
  (A-23). Stamp on `axle_arena_alloc_slow`, `axle_shared_alloc`,
  `huge_alloc`, `huge_calloc`, and libc-backed variants. Unlocks
  malloc-like CSE / DCE / hoist. Expected +1–3% at -O2.
- **TBAA struct hierarchy** (A-1). Today `!tbaa` is emitted as flat
  primitive classes ; promote to a hierarchy with per-field offsets
  + alignments so LLVM can disambiguate struct member load/store
  across types. Expected +4–8% on struct-of-array patterns.
- **`!align` + `!dereferenceable` on every typed load** (A-18). Add
  a centralized helper in `optimization/` that stamps both
  metadata pieces uniformly on field loads, array indexing, and
  parameter dereferences. Expected +1–2% at -O2.
- **`!alias.scope` / `!noalias` scoped metadata** (A-2). Intra-fn
  alias scope on distinct `calloc` / `arena_alloc` results so LLVM
  can vectorise loops over independent buffers without falling
  back to runtime checks. Expected +1–3% on matmul / GEMV.
- **`nofree` on user functions provably non-freeing** (B-7). New
  sema analysis : a function is `nofree` iff its transitive callee
  set contains no `axle_arena_reset`, no `axle_shared_free`, no
  `axle_string_free`, no `axle_mutex_destroy`. Major LICM /
  hoisting unlock once shipped.
- **`memory(...)` / `willreturn` on pure native decls.** The
  purity pass (`hir_analyses/purity`) only classifies user
  functions (it needs a body), and `declare.rs::apply_purity_attrs`
  early-returns on `is_native` — so every `native fn` (the libm
  bindings, the pure string readers `axle_string_byte_len` /
  `stringByteAt`) carries only `nounwind`, never `memory(readonly)`
  / `memory(none)` / `willreturn`. That blocks CSE / LICM /
  const-fold across the call. Fix : a sema-side whitelist stamping
  `PurityInfo` for the faithful-pure native symbols (`sin` / `cos`
  / `exp` / `pow` as `memory(none)`, the string readers as
  `memory(read)`), read by `apply_purity_attrs` once the
  `is_native` early-return is dropped. Soundness note : an attribute
  that lies about a native's effects is a miscompile `module.verify`
  does NOT catch, so the whitelist must be per-symbol and
  conservative. Measured ROI at -O3 on the string / math benches is
  ~0 today (append / int are memcpy-bound, math is
  transcendental-bound — the surviving pure calls sit off the hot
  path), so this is a metadata-honesty cleanup, not a throughput
  lever.

Full LLVM-emission catalogue folded into this section (the sprint-01
snapshot it came from is retired — most of its findings had already
landed; the open long tail lives here).

#### 6.4 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Stack-promote fixed-size arrays** — extend
  `escape::promote_stack_allocations` to `HirArrayRepeat ≤ 4 KB`
  that does not escape. Gain: **20-30%** on temporary arrays.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Const propagation HIR-side** — propagate literals through
  locals.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

HIR optimisation passes (open long tail; the sprint-01 snapshot this
was folded from is retired) :

- **Dead-store elimination (DSE)** (§A.1). Suppress stores
  immediately overwritten without intervening read while
  preserving side-effecting RHS. Gain : +1–3%.
- **Cross-statement const propagation** (§A.5). Propagate
  `let x = 5; let y = x + 3` so `y` folds to `8` at sema time.
  Gain : +2–5%.
- **CSE — beyond intra-block** (§A.9/A.10). Intra-block pure-arith CSE
  ships (`hir_passes/cse`); open: memory-read CSE behind an invalidation
  table, and cross-block / dominator-based CSE (→ GVN, needs liveness
  across block boundaries).
- **LICM — beyond top-level invariants** (§B.1). Scalar top-level
  `let x = <invariant>` hoisting ships (`hir_passes/licm`); open: hoisting
  invariant **sub-expressions** spliced out of larger terms (CSE-style
  surgery), `DoWhile`/`ForIn`, and a fixpoint so an invariant-`let` chain
  settles in one run.
- **Reduction recognition** (§B.15). Detect `sum`/`max`/`min`
  shaped accumulators so they can vectorise. Gain : +3–8% +
  vectorisation unlock.
- **Refcount inc/dec elision** (§C.1). Drop the pair when a local
  is provably unique-owned (no aliasing read). Gain : +2–5%.
- **Bounds-check elimination** (§D.2). Range-analyse the index ;
  drop the runtime check when proven in-range. Gain : +2–5%.
  - **Landed so far.** Static `T[N]`: provable indices `Elided`,
    else the const-`N` guard (`mem/index/gep.rs`). Dynamic `T[]` /
    `malloc<T>(n)`: a runtime guard reads the `length` from the
    `[ capacity | length ]` header at `ptr - 8` (with
    `!invariant.load` so it hoists out of loops). Const-count
    buffers (`static_buf_count`) guard against the compile-time `N`
    (LLVM-elidable). Constant AND-mask indices (`arr[i & 7]`) prove
    `[0, 8)` via `bounds::infer` regardless of `i`.
  - **Open: auto-elide the SwissTable hot loop.** The pure-Axle
    `HashMap` indexes `keys[h & this.mask]` where `this.mask` is a
    **runtime field** and `len(keys)` is a **runtime header value**;
    eliding the guard needs to prove `this.mask < len(this.keys)`,
    i.e. learn and maintain the cross-method **class invariant**
    `mask == cap - 1 ∧ len(keys) == cap` (established in the ctor /
    `rehashInto`, consumed in `get` / `put`). This requires
    symbolic/relational ranges (bounds carry a symbolic upper bound,
    not just a constant) **plus** class-invariant inference with
    mutation tracking (every reassignment of `cap`/`mask`/`keys`
    must preserve the relation, or elision is unsound → silent UB).
    Staged, soundness-critical, larger than the rest of this series;
    until it lands the SwissTable keeps the correct hoisted guard.
    The SIMD meta loads are already `Elided` (intentionally
    unchecked) and unaffected.
#### 6.5 Codegen emission shape

Source (folded) : sprint-01 codegen emission audit.
Each refactor changes the IR shape codegen emits, with no surface
behaviour change.

- **Aggregate init via `insertvalue` chains** (A-1). Today
  tuple / struct / fixed-size array inits emit
  `alloca + memset + N stores`. When escape-analysis proves no
  address leak, lower to `insertvalue` chains (or const aggregate
  when fully literal) so LLVM keeps the aggregate in registers.
- **Unified function epilogue** (A-5). Replace the N `ret`
  blocks per function (one per exit path) with a single
  `epilogue` block all paths branch to. Reuses the now-unified
  `ctx/cleanup/unwind_chain` machinery on the clean side.
  Risk : the spawn thunk (`concurrency/thunk.rs:109`)
  **deliberately** bypasses the chain (see its top doc) ; any
  unified-epilogue implementation must preserve that escape
  hatch.
- **Skip `stamp_type_id` on never-downcast classes** (E-3).
  Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, set by
  a sema scan ; codegen elides the type-id store at the alloc
  site when false. Saves 8 B per instance for value-only classes.
- **Skip `malloc_array` count<=0 guard when provably positive**
  (E-4). Today `count_is_provably_positive` only short-circuits
  on `IntLiteral(n) if n > 0`. Extend once sema range analysis
  provides a per-binding "≥ 1" set (today's `nonneg_locals` is
  `≥ 0`, not strong enough).

#### 5.8 Scalar-optimisation transform follow-ups

The post-check scalar optimisers (`self_tail_call`, `licm`, `cse`,
peephole) landed conservatively; each leaves a documented "not wired"
edge worth a future increment. Docs:
[`transforms/tail-call-tre.md`](../docs/sema/transforms/tail-call-tre.md),
[`licm.md`](../docs/sema/transforms/licm.md),
[`cse.md`](../docs/sema/transforms/cse.md).

- **TRE** — handles only *direct* self-recursion with by-value scalar
  params. Open: mutual tail-recursion (needs an SCC over the call graph);
  non-tail self-calls left as recursion; non-scalar params (would need the
  per-iteration drop/refcount machinery to be re-runnable).
- **LICM** — hoists only whole top-level `let x = <invariant>` bindings.
  Open: hoisting an invariant *subexpression* out of a larger term (needs
  a synthesised temp + in-block rewrite); non-scalar invariants (gated on
  drop-order reasoning); invariance through pointer stores (needs alias
  analysis).
- **CSE** — intra-block only, pure non-trapping arithmetic. Open:
  inter-block CSE across a control-flow merge (needs liveness across block
  boundaries); div/mod candidates (gated on a trap-position analysis).
- **Peephole** — the `x % 1` / `c ? x : x` collapses are purity-gated to
  literal/local/param/`this` leaves. Open: extend the purity oracle to
  recognise more provably-pure subtrees (e.g. a call to a `purity`-stamped
  `nofree`/`readnone` function) so the collapse fires on them too.

These are throughput wins, not correctness gaps — each is sound by
omission today.

#### 15.9 Perf opportunities catalogue (sprint-02 PERF_AUDIT)

Source : sprint-02 perf audit (git history) — opportunities + LLVM
attributes missing + HIR optimisation passes, with a prioritised
plan ordering ~30 opportunities by gain / cost ; the top-line items already
land in §6.3 / §6.4 here, but the long tail (escape→TBAA,
loop-unroll heuristics, partial inlining, branch hinting from
profile data) deserves a dedicated tracking pass when -O0 perf
work resumes.

---

## D. Refactor & maintenance 🔧

*Dette technique iso-comportement. Aucun changement de surface observable.*

### 10. Maintenance refactors

#### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/io/io.axle`                 | 726 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

(Most >400 files from the V1 audit have shipped their splits.
Track new oversize as they appear.)

#### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `simd.rs`, `slot.rs`,
  `spill.rs`, `array_storage.rs`, `termination.rs`, `exit.rs`
  under a `lowering_helpers/` sub-dir, or rattach to natural
  family.
- `axle_codegen/src/hir_codegen/optimization/` →
  `optimization/{annotations/, attrs/, metadata/}`.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

#### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (14 pub fields) into `ProgramCtx` +
  `FunctionCtx<'p>` + `ExprCtx<'f>`.
- Split `EmitState` (321 LoC, 6 caches) into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~64 access sites).

#### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

#### 10.6 DRY helpers (sprint-01 P3 items)

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes. Originally surfaced by
the sprint-01 DRY helpers audit (now folded here).

**Visitor / trait patterns**

- **`bottom_up_rewriter!` declarative macro** (B1). Five sema
  rewriters duplicate the `walk_hir_expr_mut` + `try_rewrite`
  pattern. One macro generates the visitor + recursion glue.
- **`ScopeGuard` RAII** (B2). `push_bounds_scope` /
  `push_null_scope` etc. all need matching pops. RAII guard
  catches the missing-pop class of bugs at compile time.
- **`walk_all_blocks` generic walker** (B3). Four analyses
  re-invent the nested-block walker. Expose one in
  `axle_hir::walker`.
- **`CurrentFnTrackingVisitor`** (B4). Three LSP visitors
  maintain a `current_fn: Option<FunctionId>` ad-hoc. Lift to a
  shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  through a common trait if a third slot kind (e.g. captured /
  phi-backed) is ever added.

**Large factory rollouts**

- **`SemanticError` factory rollout** (R2). ~200 inline
  `SemanticError { code, span, message, hint }` construction
  sites should route through named factories
  (`SemanticError::missing_main(span)`, etc.). Half migrated ;
  the remaining ~100 sites are mechanical.
- **`LowerFnCtx` RAII** (R5). The `enter_fn` / `leave_fn` pair
  is open-coded at 3 sites ; an RAII guard ensuring `leave_fn`
  fires on every path closes the leak class.
- **`impl_arraylist_for!` macro** (R6). Five concrete-dim
  stdlib collections reproduce the `push` / `pop` / `get` /
  `set` / `len` skeleton. A declarative macro replaces ~600
  lines of boilerplate across `stdlib/native/collections/`.

#### 10.7 Naming + visibility opportunistic cleanups

Dispatcher-handler `lower_<HirStmtKind>` sweep landed (`lower_while`,
`lower_do_while`, `lower_for_loop`, `lower_array_fill`,
`lower_array_copy`, `lower_super_call`). Two low-priority
residuals stay open as opportunistic pickup :

- **7 remaining `pub fn` in `hir_builder/` to tighten to
  `pub(crate)`** — 96 % of the surface is already tightened ;
  a caller-audit must confirm no external consumer before each
  flip. S4 priority.
- **Doc-comments cross-crate audit** — spot-check on
  `axle_common::abi` shows ~3 `pub` items without `///`. The
  original "~80 missing" count is stale ; a ligne-à-ligne sweep
  is needed to refresh. S3, sprint séparé.

---

#### 4.2 Migration `handles::with(...)` → `with_or_*` (~125 sites)

The mechanical follow-up to the ReadWriteLock / CountDownLatch
migration in `8c713994`. Three remaining shapes:

- **~70 sites** : `handles::with(...).unwrap_or(default)` →
  `handles::with_or_default` (gain marginal, mostly cosmetic).
- **~30 sites** : `match handles::with(...) { Some(Ok)/Some(Err)/None }`
  → `with_or_raise`. Concentrated in `concurrent/{atomics,locks}.rs`.
- **~25 sites** : typed `Option<T>` → raise on `None` →
  `with_some_or_raise`.

Tracked as a single mechanical commit; not blocking.

#### 6.6 Other open codegen items

- `string_concat` is O(N²). Add runtime variadic
  `__axle_stdlib_io___string_concat_n(parts, count)`.
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.
- Spawn ctor thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)
  still hand-rolls the `malloc + zero-init + ctor call` sequence
  that `alloc/heap.rs::lower_alloc` owns for the non-spawn `new T()`
  path. The RTTI-tag stamp is already shared (`cg.stamp_tag`) and the
  `malloc` goes through `cg.emit_struct_malloc`, but the zero-init /
  ctor-call steps are duplicated. Full unification is
  gated on decoupling `lower_alloc`'s pipeline from its HIR-arg
  source (the thunk already holds unpacked LLVM values, not HIR).

#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`tables.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.

---

#### 15.7 LSP handler taxonomy (optional)

`completion.rs` has been split into a `completion/` submodule and
`server.rs` is back within the 450-line cap (434 LoC), so the file-size
pressure is gone. The remaining (optional) step is foldering each
dispatcher handler into `handlers/{hover, completion, goto_def,
code_action, …}.rs` with a stable internal contract, so the future
Salsa layer (§7) can plug in per-handler. Low priority — no convention
violation outstanding.

#### 15.8 Sema↔codegen contract P0 violations

Source : sprint-02 hir_builder ↔ codegen audit (git history).
Multiple weeks across several PRs.

Mostly resolved — §6.2's reconciliation closed the genuine residuals
(nonnull on params / field loads / local loads, call effects /
tail-position, auto-vectorize hints all sema-stamped; branch weights
and per-callee facts ruled N/A). What survives of this chantier is the
TBAA / alignment / Bool-Char-range trio: pure total functions of the
type today, to be stamped as an `AliasClass`/`AccessMetadata` only
when §6.3's hierarchical TBAA (A-1) lands. Tackle as part of §6.3.

## E. Tooling & infrastructure 🛠️

*Outillage compilateur, LSP, CLI, tests d'infrastructure, benchmarks.*

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

#### 7.1 Editor distributions

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension** — `editors/vscode/` with `package.json`,
  TextMate grammar (`syntaxes/axle.tmLanguage.json`), and a thin
  `extension.ts` that spawns the `axle-lsp` binary via
  `vscode-languageclient`. Marketplace publishing once
  syntax-coherence sweep (§15.5) stabilises the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

### 9. CLI / tooling

#### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`.

#### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

#### Tests stress (fixtures missing)

- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

#### Link-target coverage

- **musl / non-glibc Unix unsupported** — `configure_unix_linker`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

#### Workflow

- The cross-pass invariants suite (23 tests) in
  `crates/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

#### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals with `tracing` macros + `RUST_LOG`-filtered subscriber,
  so users can selectively enable per-pass / per-crate diagnostic
  output without recompiling.
- **DWARF emission (real impl).** `-g` / `--debug-info` ships as a
  CLI flag but the underlying `DebugInfoBuilder` calls are stubs —
  source-line tables aren't emitted, types aren't described, no
  variable scope info. Needed for gdb / lldb / `perf` symbolisation
  to be useful at all.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

### 16. Testing infrastructure

Surfaced by the sprint-01 test-coverage review (folded here; the
snapshot doc is retired).
Beyond the resumption checklist in §12, three coverage gaps need
dedicated infrastructure :

#### 16.1 Concurrency / race fixtures

Zero fixtures today exercising the runtime under multi-thread
load. Need : refcount drop race (1k threads dec'ing the same
ptr), mutex contention (100 threads on one key), spawn-join race
(10k spawn+join cycles), arena re-entrance guard
(`C-01`/`H-04`). Likely under `tests/stress/concurrency/` with
manual `cargo test --release -p axle_runtime`.

#### 16.2 Property-based tests (proptest)

Targets : AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order. ~5–7 days of infrastructure + first targets.

#### 16.3 Snapshot tests (insta) for LSP / diag / IR

Today no insta tests. Add for : LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

#### 16.4 Fuzz harness integration

See §15.3 — fuzz/ is its own workspace but the regression promotion
path lands tests in this main workspace's `tests/regression/`.
Once fuzz lands, this section becomes the home for cross-referencing.

---

#### 15.2 Incremental build / function-level cache

Source : `.claude/audit/sprint-05/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week.

Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions.
Architecture target : §2 of the audit (Salsa-style queries,
content-hash inputs, per-FunctionId memoization). Phase 0 design
is done on paper ; phase 1 is `cargo run -p axle_cli -- build` with
a `.axle-cache/` next to the binary. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

#### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/sprint-03/FUZZING_18_05_2026.md` (trimmed to the
residue — the base infra shipped). The `crates/axle_fuzz` workspace
exists (excluded from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`), the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed. Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — O0-vs-O3 self-differential miscompile
  harness.
- **Triage tooling** (`triage.sh`, `classify.sh`, `update_regression.sh`)
  + auto-promotion of minimised crashes to `tests/regression/`.
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced
  today; the rest of the §5 invariant catalogue is aspirational.

### 18. Multi-language benchmark infrastructure

Phase C (the benchmark runner) is shipped in-tree as `crates/axle_bench/`
(`axle bench --compare cpp,rust`, `axle profile`), and a multi-language
corpus already lives under `tests/bench/` (`mandelbrot`, `nucleotides`,
`http_server`, `arena_micro`, `simd_sort`, …). The standalone phased plan
was retired: Phases A and D–G assumed a 3-repo **GitLab** topology
(`axle-dev` / `axle-benchmarks` / `axle-website`) that was not adopted —
this repo ships the runner in-tree and uses GitHub Actions. The only live
backlog is **Phase B's named comparable suite** (`matmul_128`,
`primes_sieve`, `string_concat`, `fibonacci_recursive`, `nbody` + the
`ownership_chain` / `exception_polling` / `arena_alloc` micros), which do
not yet exist under those names. The greenfield sister-repo / website
phases below are kept only as the original sketch — treat the GitLab/CI
specifics as obsolete.

#### 18.1 Phase A — `axle-benchmarks` repository init

New sister repo next to `axle-dev`. Directory layout
(`benchmarks/<name>/<lang>/`), `bench.toml` per-benchmark
convention (timeout, iterations, compile flags per language),
shared `tools/run.sh` orchestrator, `docs/adding-a-benchmark.md`
contributor guide, LICENSE.

#### 18.2 Phase B — Initial benchmark suite

Ten benchmarks split across the comparable / Axle-only / flame
buckets :

- **Multi-language (5)** : `matmul_128`, `primes_sieve`,
  `string_concat`, `fibonacci_recursive`, `nbody`. Axle / Rust /
  Go / C / Zig / TypeScript-bun implementations.
- **Axle-only (3)** : `ownership_chain` (move semantics
  micro-bench), `exception_polling` (try/catch overhead),
  `arena_alloc` (arena vs heap throughput).
- **Flamegraph targets (2)** : selected from above for
  per-release SVG generation.

#### 18.3 Phase D / E — CI pipeline

- `axle-benchmarks/.gitlab-ci.yml` (or GH Actions equivalent) with
  a **quick** mode (10 runs/lang, ≤ 10 min) on every push to
  trigger the multi-project pipeline, and a **deep** mode (50
  runs + perf-event capture + flamegraph SVG) gated to weekly /
  nightly.
- `axle-dev` ships a `publish_binary` job that pushes the
  newly-built `axle` binary to the bench repo before the deep
  run kicks off, so benchmarks track main without manual sync.

#### 18.4 Phase F — `/performance` dashboard

axle-website route consuming the latest bench output :

- Grouped bar charts (compile time / exec time / binary size)
  per benchmark × language.
- uPlot or Chart.js for client-side rendering.
- Lazy-load SVG flamegraphs (don't bundle MB of SVG into the
  initial page).
- Methodology section + hardware metadata header so numbers stay
  interpretable across hardware refreshes.

#### 18.5 Phase G — Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

---

## F. Documentation 📚

*Dette documentaire interne restante.*

### 17. Documentation debt

The sprint-02 STALE list is cleared (full `.claude/docs` ↔ code sync,
every area). Open items:

- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- `language.md` Error-handling section to be authored when `!`
  capture lands (§15.1).
- `simd/auto-vectorize.md` defers its not-covered list here — keep it
  in sync with `hir_passes::auto_vectorize` when the pass grows.

---

## G. Reference 📌

*Pas du travail à faire : contexte, conventions, invariants, checklists, références rapides.*

### 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture and layering rules (R-01…R-08)
live in `.claude/docs/overview/pipeline.md` +
`.claude/docs/overview/crate-layout.md`.

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)`.
- **cross-pass invariants suite (23 tests) passes** —
  `crates/axle_sema/tests/invariants.rs`.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/axle_stdlib/axle/*.axle`
+ `crates/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

#### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new IntList()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : zero field, zero method (placeholder).
- Throwing ABI : `(args..., err : *mut AxleException) -> T` avec
  return direct. `err` conservé pour compat ABI mais ignoré
  côté callee. `-> bool` sur natif throws-void = inversé
  (`true` = exception raised, `false` = clean).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw X(...)` requires `X` descendant
  de `Exception`. Checked exceptions
  (`IOException` / `ParseException` / `InterruptedException` /
  `TimeoutException` families) require enclosing `throws` clause
  or `catch`.

#### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | `Process.argv()` inclut-il `argv[0]` ? | Garder les deux : `args()` (Java, sans binary name) + `argv()` (TS/Node, avec). Formaliser quand les arrays côté stdlib seront wired. |
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. `throws` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |

#### 11.4 Known gaps (cosmetic / dependent)

- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

### 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across the suites including the 23 cross-pass invariants in
      `crates/axle_sema/tests/invariants.rs` and 1 visitor
      post-order regression in `crates/axle_hir/src/visitor.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

### 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
- **Errors sorted deterministically.**
- **The cross-pass invariants suite passes.**

---

### 14. Tripwires

For any pass touching HIR / stdlib / runtime :

1. **HIR sérialisable inchangé pour `stdlib_meta.bin`** — nouveaux
   champs doivent être `#[serde(default)]` quand le type dérive
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** ne touche pas aux types/return ;
   les helpers `with_or_*` doivent rester *appelables* depuis du
   code annoté `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexe directement `HirTypeDef::Class.methods`**
   — tout split du dispatch table doit préserver l'ordre.
4. **`escape::promote_stack_allocations` rewrite `HirExprKind`** —
   si on enrichit `HirExpr`, le promoter doit copier les champs
   metadata.
5. **`HirVisitMut` est exhaustif** — ajouter un champ à une
   variante casse les walkers ; c'est le bon comportement, mais
   il faut accepter que la phase mette N walkers à jour.
6. **Tests de codegen synthétisent souvent des `HirFunction` sans
   passer par sema** — les helpers d'analyse doivent rester
   *pure-fn-callable*.
7. **`build.rs` du stdlib panique sur la moindre divergence FFI**
   — la migration des shims ne peut pas casser le mangling.
8. **Pas de `panic!` / `unwrap` hors tests** (CLAUDE.md) — tout
   helper introduit retourne `Result` ou `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function) et `spawn obj.method(args)` (method receiver
   captured in the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — every new `.expect()` outside
    `#[cfg(test)]` is a tripwire #8 violator. Watchdog grep is
    the long-term fix.
11. **Silent `_ => { ... }` fallback in HIR visitors** — escape
    collector, termination walker, ownership walker all used to
    leak this shape. New visitors must be exhaustive ; let the
    compiler flag missing arms.
12. **Return code ignored on `RuntimeCall`** — `refcount_dec`
    was the original offender (closed in G-02). Audit any new
    runtime shim with a non-void return.
13. **Documentation lying about Drop / free** — `AxleString`'s
    doc claimed it freed via `Drop` for years before G-01
    wired the actual scope-exit emission. Cross-check every
    ownership doc against `git grep`.
14. **Thread-local zeroed placeholders** — C-04's exception
    payload was the source. Any new thread-local `UnsafeCell`
    placeholder deserves a payload-class-specific check.

---

### 0.2 — Reliquat de session (ordre de reprise)

(P3c — retraits `auto` / `unset` / `~`-wildcard / `for-in` — et P3e —
compound assigns `??=` / `&&=` / `||=`, clôt PROP-048 — sont landés.)

- **PROP-012 (warning `volatile`)** est bloqué : sema n'a pas de canal
  warning — décision de design préalable. (Les autres items P3d —
  rejet `string + null`, rendu `string` minuscule dans les messages —
  sont landés ; vérifiés par les samples / probes. L'item `abstract class`
  d'origine a depuis été retiré avec le mot-clé `abstract`.)
- **P4 — incremental build** : rien de commencé. Stage 0 = scaffold
  `crates/axle_db` (Query/Db/MemoryCache + détection de cycles), puis
  blockers S (B-04/B-07/B-08/B-11), puis Stage 1 (TokenizeQ/
  ParseModuleQ derrière `AXLE_DB_DISABLED=1`). Plan : §15.2 +
  l'audit INCREMENTAL_BUILD_18_05_2026.md.
- **Review finale du diff `main..dev`** (demandée) : repasse
  anti-conneries restante. La partie sync `.claude/docs`
  (CONV-035/036) est faite, et la chasse aux commentaires en prose
  anglaise prétendument dégradés par un sed `boolean`→`bool` est close
  — aucun tel commentaire n'existe dans `crates/`.
- **U-004 suivi perf** : `__txtFormatDecimal` alloue un `i8[]` de
  20 octets par appel (ex-scratch pile) — à surveiller au prochain
  passage bench ; si chaud, réintroduire un scratch pile sûr.
- **Fuzz généreurs H2/H3** (`ast_gen`/`hir_gen`) : après l'oracle
  d'invariants (landé), valeur réelle — M-L chacun.

### Helpers / factories disponibles (référence)

```rust
// crates/axle_stdlib/native/handles.rs
pub mod diag {
    pub fn invalid_handle_for(class: &str) -> String;
}
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(id: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(id: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(id: i64, raise: HandleRaise, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_some_or_raise<T, R>(id: i64, raise: HandleRaise, not_found_msg: &str, default: R, f: impl FnOnce(&T) -> Option<R>) -> R;
pub fn with_locked<T: Send + Sync + 'static, R>(id: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(id: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(id: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/axle_runtime/src/marshal.rs
impl AxleString {
    pub fn empty() -> Self;
    pub fn from_rust(s: String) -> Self;
    pub fn as_str(&self) -> &str;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl AxleException {
    pub fn raise(kind: &str, message: &str) -> Self;
    pub fn io_exception(msg: &str) -> Self;
    pub fn parse_exception(msg: &str) -> Self;
    pub fn no_such_element(msg: &str) -> Self;
    pub fn index_out_of_bounds(msg: &str) -> Self;
    pub fn file_not_found(path: &str) -> Self;
}
```

---

### Hiérarchie d'exceptions (référence rapide)

```
Throwable                                         [runtime/lang]
├── Error                                         [runtime/lang]
│   ├── OutOfMemoryError                          [pas encore exposé]
│   └── StackOverflowError                        [pas encore exposé]
│
└── Exception                                     [runtime/lang]
    ├── RuntimeException                          (unchecked)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                               (checked)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```
