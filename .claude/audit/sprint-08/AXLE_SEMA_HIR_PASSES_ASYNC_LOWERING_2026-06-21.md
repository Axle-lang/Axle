# Audit — `axle_sema::hir_passes::async_lowering`

**Thématique** : lowering `async fn` → machine à états (coroutine), gestion de l'`await`
en position conditionnelle (sans hoist hors d'un court-circuit), teardown des champs sur
annulation/completion.

**Sévérité dominante** : S2 (deux dérives sema↔codegen latentes susceptibles de produire
une corruption silencieuse de GEP / un drop muet de statement) ; reste S3/S4.

**Risque de régression** : faible. Toutes les corrections proposées sont iso-sémantiques —
elles transforment un échec *silencieux* en échec *bruyant* (erreur typée / `expect` portant
l'invariant), ou clarifient une doc, sans changer le HIR produit sur les programmes valides
actuellement acceptés.

Périmètre lu intégralement : `mod.rs`, `normalize.rs`, `frame.rs`, `rewrite.rs`,
`segments.rs`. Contexte croisé lu : `hir_checks/async_check.rs` (la grille E0721…E0726 sur
laquelle le lowering s'appuie), `hir_checks/double_await.rs` (E0510), `hir_passes/mod.rs`
(`next_local_id`), `hir_passes/pipeline.rs` + `hir_builder/pipeline/orchestrate.rs`
(ordonnancement : `lower_async` après `run_blocking_checks`, gardé sur le chemin sans
erreur et hors LSP), `axle_codegen/.../concurrency/coro_create.rs` et `await_op.rs`
(consommation de `async_frame` / `async_owned_string_fields`), `axle_hir/visitor/rewrite.rs`
(`HirStmtRewrite`).

---

## Finding 1 — `add_pend_slot` incrémente l'index puis *peut* ne pas pousser le champ : GEP hors-borne silencieux (dérive sema↔codegen)

**Le fait.** `frame.rs:37-55` :

```rust
pub(super) fn add_pend_slot(&mut self, program: &mut HirProgram, handle_ty: HirType, span: Span) -> u32 {
    let idx = self.next_index;
    self.next_index += 1;
    if let Some((_, HirTypeDef::Struct { fields, .. })) =
        program.types.get_mut(self.type_id.0 as usize)
    {
        fields.push(HirField { name: async_pend_field_name(idx), ty: handle_ty, span });
    }
    idx          // <-- renvoyé même si le `if let` n'a rien poussé
}
```

L'index `idx` est consommé inconditionnellement par le segmenter
(`segments.rs:144` → `index: pend_idx` dans un `HirLValue::Field` et un `HirFieldExpr`).
Si `program.types.get_mut(...)` rend `None` (id hors-borne) ou un variant non-`Struct`
(`Class` / `Alias` / `Enum`), **aucun champ n'est ajouté mais l'index est tout de même
renvoyé et utilisé**. Le frame aura alors `N` champs mais le code adressera le champ `N`
(ou au-delà).

**Pourquoi c'est un risque.** C'est exactement la classe de bug la plus coûteuse décrite par
CONV-001 : une décision de forme (le slot existe à l'index `idx`) supposée mais non vérifiée,
lue ensuite tel quel par codegen via `build_struct_gep(frame_st, frame_ptr, idx, …)`
(`coro_create.rs` + le `field_read`/`Field` du segmenter). Un `struct_gep` sur un index
hors-borne produit un GEP invalide → écriture/lecture mémoire hors du frame (corruption de
tas, le frame est `axle_spawn_args_alloc`é). Aucun diagnostic. L'invariant « `type_id` est
bien la struct frame qu'on vient de `push_type` » est vrai par construction *aujourd'hui*
(`build_for` pousse une `Struct` et le segmenter reçoit le même `layout`), donc le `if let`
qui « échoue silencieusement » ne masque rien en pratique — mais il **encode la possibilité
d'un état illégal** au lieu de la rendre non-représentable. Si une passe future réordonnait
la synthèse du frame, ou si `type_id` dérivait, le mode d'échec serait une corruption
mémoire muette plutôt qu'une erreur.

**Correction/durcissement proposé (iso-sémantique).** Le slot DOIT toujours être ajouté ;
l'absence est un invariant rompu, pas un cas nominal. Remplacer le `if let … { push }` par un
accès qui porte l'invariant. Comme `add_pend_slot` ne renvoie pas de `Result`, l'option
iso-sémantique minimale est un `expect` dont le message EST l'invariant (CONV-022) :

```rust
let (_, def) = program
    .types
    .get_mut(self.type_id.0 as usize)
    .expect("async frame TypeId was push_type'd by build_for in this same pass");
let HirTypeDef::Struct { fields, .. } = def else {
    // build_for synthesises the frame as a Struct, never a Class/Enum/Alias.
    unreachable!() // -> à remplacer par un expect portant l'invariant, voir ci-dessous
};
fields.push(HirField { name: async_pend_field_name(idx), ty: handle_ty, span });
```

`unreachable!` est interdit (CONV-023). Préférer un `let-else` qui `expect` sur un accessor,
ou — meilleure forme — faire renvoyer un `Result` à `add_pend_slot` et `build_machine` pour
remonter une erreur typée (mais cela change les signatures ; à arbitrer avec `@architect`).
La version minimale, strictement iso-sémantique sur les programmes valides, est de
matérialiser l'invariant via `expect` portant la raison exacte, de sorte qu'une dérive future
panique *au point de synthèse du frame* (diagnostiquable) au lieu de corrompre le tas en
codegen.

**Sévérité** : S2 (latent ; deviendrait S1 si l'invariant `type_id == frame Struct` était un
jour cassé en amont).

---

## Finding 2 — `lower_compound` : le bras `other =>` garde verbatim un statement contenant un `await`, mais le commentaire le qualifie d'« erreur interne bruyante » alors que c'est un chemin d'inline *valide* (await en ternaire / match / opérande court-circuit)

**Le fait.** `segments.rs:252-292` :

```rust
fn lower_compound(&mut self, stmt: HirStmt, cur: usize) -> usize {
    match stmt.kind {
        HirStmtKind::If(ifs) => { … }                 // segmenté
        HirStmtKind::Block(b) => self.lower_stmts(…), // aplati
        other => {
            // async_check rejected awaits inside every other compound
            // (loops, try, defer, synchronized) — reaching here is a
            // gate/transform drift; keep the statement verbatim so the
            // failure mode is a loud codegen internal error, not a
            // silent drop.
            self.arms[cur].push(HirStmt::new(other, stmt.span));
            cur
        }
    }
}
```

Ce bras n'est atteint que pour un `stmt` tel que `stmt_contains_await(&stmt) == true`
(`segments.rs:118`) qui n'est ni une suspension uniforme, ni un `If`, ni un `Block`.
Or `normalize::child_exprs_mut` (`normalize.rs:171-198`) **ne descend pas** dans
`HirExprKind::If` / `Ternary` / `Match` / `Block` / `AsyncBlock`, ni dans les opérandes
logiques court-circuit (`&&`/`||`/`??`, cf. le commentaire `normalize.rs:191-197`).
Un `await` placé dans l'une de ces positions de valeur n'est donc **pas hoisté**, et
`async_check` ne le rejette pas (la grille ne gate que loop + protected scope + arena +
async main + spawn). Exemple recevable aujourd'hui :

```
let v : i32 = cond ? (await f()) : 0;     // await dans un ternaire
let w : i32 = flag && (await g());        // await en opérande droit court-circuit
```

Ces statements arrivent en `Err(stmt)` avec `stmt_contains_await == true` → `lower_compound`
→ bras `other =>` → **conservés tels quels et lowerés inline** par codegen
(`await_op::await_expr`, qui appelle directement `axle_coro_await(handle)`). C'est exactement
le comportement *voulu et documenté* par `normalize.rs:191-197` (« codegen lowers it inline,
driving the loop where the branch reaches it »).

**Pourquoi c'est un risque.** Le commentaire du bras `other` est **faux et trompeur** : il
prétend que (a) seuls loops/try/defer/sync atteignent ce bras, et (b) le mode d'échec est une
« loud codegen internal error ». En réalité (a) les positions de valeur ternaire/match/
court-circuit l'atteignent légitimement, et (b) codegen les lowerera **sans erreur** (chemin
inline supporté). Le risque concret : un mainteneur lisant ce commentaire croit que tout
`await` non segmenté est garanti rejeté en amont ; il pourrait « durcir » ce bras en
`internal_err` — ce qui **casserait** les awaits inline valides (régression). Inversement, le
commentaire masque le fait qu'un `await` en ternaire/match repose entièrement sur le double
contrat « codegen inline + runtime drive-on-not-done », non testé ici (cf. Finding 5).
C'est une violation CONV-029/031 (commentaire décrivant un état faux) doublée d'une lacune de
contrat.

**Correction/durcissement proposé (iso-sémantique).** Ne **pas** transformer ce bras en
erreur — le comportement (garder verbatim) est correct. Corriger le commentaire pour décrire
l'état réel et intemporel :

```rust
// A compound that is neither If nor Block reaching here holds its
// await(s) in value position (ternary / match branch, short-circuit
// operand) — normalize deliberately leaves those un-hoisted to
// preserve evaluation order / short-circuiting, and async_check does
// not gate them. Codegen lowers such an await inline (driving the loop
// at the point the branch reaches it). The loop/try/defer/synchronized
// shapes that *cannot* reach here are already rejected upstream
// (E0721/E0722). Keep the statement verbatim: it is a valid inline
// suspension, not a drift.
```

Et — séparément — ajouter une couverture de test (Finding 5).

**Sévérité** : S3 (commentaire faux/dette ; le code est correct).

---

## Finding 3 — `into_dispatch` : `chain.unwrap_or_else(...)` est sain, mais `arms[last]` peut être vide → l'« unwrap » via skip d'arme vide repose sur un invariant non documenté

**Le fait.** `segments.rs:310-332` :

```rust
fn into_dispatch(mut self) -> HirStmt {
    let mut chain: Option<HirStmt> = None;
    for k in (0..self.arms.len()).rev() {
        let body = std::mem::take(&mut self.arms[k]);
        if body.is_empty() && chain.is_some() {
            continue;          // scratch arm drained by lower_branch
        }
        …
    }
    chain.unwrap_or_else(|| HirStmt::new(HirStmtKind::Return(None), span))
}
```

Le skip `body.is_empty() && chain.is_some()` saute les arms scratch vidés par
`lower_branch` (`segments.rs:305` fait `std::mem::take(&mut self.arms[scratch])`). La
numérotation des états est l'index d'arme (`emit_suspension` stocke `next as i64`,
`state_eq` compare `__state == k`), donc sauter une arme vide ne dérègle pas la
numérotation puisque ces arms-là sont précisément ceux qu'aucun `state_store` ne cible.

**Pourquoi c'est un risque.** Le raisonnement « un arm vide est forcément un scratch drainé,
jamais une cible de transition » est **vrai aujourd'hui** (un arm créé par `emit_suspension`
reçoit toujours guard+reentry ; un join créé par `lower_compound` reçoit toujours au moins le
DONE-store final via `build_machine` quand `last == join`, ou les statements post-`if`). Mais
c'est un invariant **implicite et fragile** : si une passe future produisait un arm cible
légitimement vide (p.ex. une branche `if (c) { } else { await … }` dont la branche `then`
sans suspension transitionne immédiatement vers le join — ce cas produit en fait un store de
transition, donc non vide, OK), le skip le supprimerait du chain et `__state == k` ne
matcherait jamais → la machine bouclerait à l'infini (`while(true)` sans bras applicable →
le `chain` ne traite pas cet état → aucun `return` → boucle morte) ou retournerait via le
fallback. C'est un risque de **livelock** silencieux, pas une corruption mémoire.

**Correction/durcissement proposé (iso-sémantique).** Conserver le comportement, mais
documenter l'invariant au point du skip (CONV-029 — le *pourquoi*), et, en build debug,
l'assertion qui le verrouille (CONV-027 autorise un `debug_assert!` d'invariant) :

```rust
if body.is_empty() && chain.is_some() {
    // Only scratch arms (created by `lower_branch`, then drained into
    // the if-branch inline block) are legitimately empty. A cible de
    // transition is never empty: emit_suspension fills guard+reentry,
    // a join arm always receives its post-if statements or the final
    // DONE store. An empty *targeted* arm would be a livelock.
    continue;
}
```

(Optionnel : tracer les indices effectivement ciblés par un `state_store` et
`debug_assert!` qu'aucun arm ciblé n'est sauté.)

**Sévérité** : S3 (invariant implicite ; pas de bug observable actuel).

---

## Finding 4 — `synth(...)` perd l'information de span sur le `from.primary()` mais le `current_span` du `RefRewriter` peut être un span *déjà synthétique* → ancrage de diagnostic dégradé en cascade

**Le fait.** `mod.rs:146-151` :

```rust
fn synth(from: Span) -> Span {
    Span::Inherited { from: from.primary(), reason: SyntheticReason::AsyncLowering }
}
```

`rewrite.rs:46-47` pose `self.current_span = stmt.span;` à chaque statement, et
`visit_lvalue` (`rewrite.rs:178`) fabrique le receiver via `synth(self.current_span)`. Or
`current_span` est réassigné par `rewrite_stmt`, mais lorsqu'un statement a été créé par le
segmenter (`emit_suspension`, `state_store`) son span est déjà `Span::Inherited{… AsyncLowering}`.
`synth` est alors appelé sur un span déjà hérité : `from.primary()` extrait bien la position
primaire (donc pas de double-imbrication structurelle), ce qui est correct — mais le
`reason` d'origine éventuel est écrasé. Ici le `reason` est toujours `AsyncLowering`, donc
aucun signal n'est perdu *dans cette passe*.

**Pourquoi c'est un risque.** Quasi nul en pratique : `from.primary()` garantit qu'on ne
construit pas un `Inherited(Inherited(...))` pathologique, et tous les nœuds de cette passe
partagent la même raison. Je le liste pour calibrer : **ce point est SAIN**, l'usage de
`Span::Inherited` + `SyntheticReason::AsyncLowering` respecte CONV-024 (jamais `Span::dummy()`
en prod) et le `primary()` empêche l'imbrication. Aucune action requise.

**Correction proposé** : aucune.

**Sévérité** : S4 (info / confirmation de bonne santé).

---

## Finding 5 — Lacunes de tests : `await` en position de valeur (ternaire / match / opérande court-circuit), `await f(await g())`, et teardown des `owned_string_fields` ne sont pas couverts

**Le fait.** La suite `mod.rs:301-490` couvre : forme machine + signature, disparition des
refs originales, call-site → `CoroCreate`, layout du frame, `if`/`else` avec await (synthétique
+ pipeline réel). Manquent :

1. **`await` non hoisté en position de valeur** (ternaire/match/court-circuit) — le chemin
   `lower_compound::other =>` (Finding 2). Aucun test ne vérifie qu'un
   `let v = cond ? (await f()) : 0;` survit, garde son `Await` inline, et ne crée **pas** de
   slot `__pend` (il n'est pas segmenté). C'est précisément le chemin dont le commentaire
   ment ; il n'est tenu par aucun garde-fou exécutable.
2. **`await` imbriqué** `await f(await g())` — `normalize::hoist_in_expr` (`normalize.rs:118-152`)
   a une logique de hoist récursif dédiée (« hoist those first so their declarations land
   before this one ») ; elle n'est testée que par les chemins indirects. Un test direct sur
   l'ordre des `__aw_N` (le hoist le plus interne d'abord) verrouillerait l'ordre
   d'évaluation documenté.
3. **Teardown / nullification des `owned_string_fields`** — `frame.rs:78-84` remplit
   `owned_string_fields` à partir de `l.owns_ffi_string`, et codegen
   (`coro_create.rs:46-65`) NULL-ifie ces champs à la création « so a cancel before the
   assignment would free garbage ». Aucun test sema ne vérifie qu'un local
   `owns_ffi_string` produit bien l'entrée d'index attendue dans
   `async_owned_string_fields` (l'unique contrat que codegen lit pour le free sur
   annulation/teardown). C'est le cœur du thème « teardown sur annulation » et il est
   non testé côté sema.

**Pourquoi c'est un risque.** CONV-032/033 imposent happy-path + au moins un cas limite par
unité. Le contrat de teardown (point 3) est une garantie mémoire (free sur cancel/complétion)
dont la *source de vérité* est ce champ stampé ici ; une régression qui oublierait
d'enregistrer un champ owned-string passerait verte et produirait une **fuite** (string FFI
jamais libérée sur cancel) ou — si l'index dérivait — un **free d'un champ non-pointeur**
(corruption). Le point 1 verrouille un chemin codegen entier non gardé.

**Correction/durcissement proposé (iso-sémantique).** Ajouter trois tests dans
`mod.rs#tests`, tous sur le pipeline réel via `crate::tests::analyze_code` quand la forme
dépend du body-builder (cas 1, à cause de `block.result`) :

- `test_async_lowering_await_in_ternary_stays_inline` : un async fn avec
  `let v = cond ? (await f()) : 0;` ; asserter (sur `pretty_hir`) qu'un `Await` subsiste et
  qu'aucun `__pend` supplémentaire n'est créé pour lui (seul le `await` segmenté en a un).
- `test_async_lowering_nested_await_hoist_order` : `await f(await g())` ; asserter l'ordre
  des temporaires `__aw_` (interne avant externe).
- `test_async_lowering_owned_string_field_recorded` : un async fn avec un local
  `owns_ffi_string == true` ; après `run`, asserter
  `functions[0].async_owned_string_fields == vec![<index attendu>]` et que cet index pointe
  bien sur le champ de ce local dans la struct frame.

**Sévérité** : S3 (dette de test sur un contrat mémoire).

---

## Finding 6 — `frames: HashMap<FunctionId, TypeId>` reconstruit un ordre déterministe via itération `program.functions`, mais `CallSites` revisite tout le programme à chaque fn : O(F·B) — acceptable, noté pour calibrage

**Le fait.** `mod.rs:44-69` : après avoir lowerisé chaque async fn, la passe rejoue
`cs.rewrite_block(&mut f.body)` sur **toutes** les fonctions (`for f in
program.functions.iter_mut()`), y compris les sync sans aucun appel d'async. `rewrite_block`
fait un `walk_hir_block_mut` complet par fonction.

**Pourquoi c'est un risque.** Quasi nul : le walk est linéaire dans la taille des corps, le
HashMap lookup est O(1), et la réécriture call-site DOIT bien visiter chaque corps une fois
(un appel d'async peut apparaître partout). La complexité est O(taille totale du programme),
pas un quadratique caché. **Ce point est SAIN.** Je le note pour éviter une « optimisation »
destructrice (p.ex. ne visiter que les fns qui contiennent un `Call` — gain nul, risque de
rater un call enfoui).

**Correction proposé** : aucune. La condition de garde initiale `if targets.is_empty()
{ return; }` (`mod.rs:52`) évite déjà le walk complet quand il n'y a aucune async fn.

**Sévérité** : S4 (info).

---

## Finding 7 — `next_local_id` (`hir_passes/mod.rs:70-76`) : `saturating_add(1)` masque silencieusement l'épuisement de l'espace `LocalId` au lieu de le signaler

**Le fait.** `normalize::fresh_local` (`normalize.rs:154-164`) mint un `LocalId` via
`next_local_id(self.locals)`, qui fait `.max().map_or(0, |m| m.saturating_add(1))`. Au
plafond `u32::MAX`, `saturating_add(1)` rend `u32::MAX` — **le même id que le local
existant maximal** → collision d'id silencieuse.

**Pourquoi c'est un risque.** Théorique (un corps async avec ~4 milliards de locals est
irréaliste ; le commentaire le dit). Mais le mode d'échec d'une collision de `LocalId` serait
catastrophique et muet : deux locals partageraient le même slot frame
(`frame.rs:80-81` `locals.insert(l.id, field_index)` écraserait l'entrée), donc deux
variables aliasaient la même mémoire. C'est dans l'esprit de CONV-016/027 (les id sont
write-once, jamais réutilisés). Le helper est partagé (`cse`, `self_tail_call`,
`drop_insertion`) — donc je ne propose pas de le changer ici unilatéralement.

**Correction/durcissement proposé (iso-sémantique).** Aucune modification de comportement sur
les programmes réels. Option (à porter dans `@dev` sur le helper partagé, pas localement) :
`debug_assert!(m < u32::MAX, "LocalId space exhausted")` avant le `saturating_add`, de sorte
qu'une saturation panique en debug au lieu d'aliaser. Hors périmètre strict mais signalé car
`normalize.rs` est un consommateur direct.

**Sévérité** : S4 (théorique).

---

## Finding 8 — Points vérifiés et jugés SAINS (anti-« correction destructrice »)

Pour calibrer et éviter de « corriger » du code correct :

- **Numérotation des états ↔ index d'arme** (`segments.rs`) : cohérente. `ASYNC_STATE_START=0`
  = arm 0, suspensions stockent `next as i64` (index d'arme), `ASYNC_STATE_DONE=-1` ne
  matche aucun arm. Constantes centralisées (`axle_common::abi`), CONV-007 respecté.
- **Garde de ré-entrée `is_done`** (`segments.rs:178-210`) : le contrat event-loop (yield
  immédiat tant que la dépendance n'est pas prête, état inchangé) est correct et empêche un
  `coro_await` sur un handle encore pending au point de suspension segmenté.
- **`return e` → `{ __state = DONE; return e }`** (`rewrite.rs:83-95`) : le store DONE précède
  le `return`, donc le pump lit la complétion en mot 0 avant que le frame ne soit recyclé.
- **Nullification des owned-string fields à la création** (`coro_create.rs:46-65`, contrat
  alimenté par `frame.rs`) : empêche un double-free / free-de-garbage sur cancel avant
  assignation — protection mémoire explicite et correcte.
- **Pas de `match &expr.kind` hors dispatcher illégitime** : les `match` de `try_extract_suspension`
  / `child_exprs_mut` / `lower_compound` sont des unpackers de transformation sema (pas du
  codegen), hors champ de CONV-002 (qui ne vise que `axle_codegen`).
- **Spans** : `Span::Inherited{… AsyncLowering}` partout, jamais `Span::dummy()` en prod
  (CONV-024). `from.primary()` empêche l'imbrication.
- **`HirFunction` reconstruit** : `lower_one` (`mod.rs:97-106`) mute les champs *existants*
  de la fonction et n'écrit pas un littéral `HirFunction { … }` à la main → CONV-026 non
  applicable / respecté.
- **Doc `//!` de module présente sur les 5 fichiers**, doc sur les `pub(super)`/`pub(crate)`
  exposés (CONV-030).
- **Tailles de fichier** : tous < 450 lignes prod (segments.rs ~422 dont commentaires,
  mod.rs ~490 mais ~150 prod + ~340 de tests — sous le cap prod). CONV-017 respecté.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | `add_pend_slot` : index renvoyé même si le champ n'est pas poussé → GEP hors-borne latent | `frame.rs:37-55` | **S2** | Matérialiser l'invariant (`expect` portant la raison) ou remonter un `Result` ; ne jamais renvoyer un index pour un champ non créé |
| 2 | Commentaire faux sur `lower_compound::other =>` (await inline valide décrit comme « loud internal error ») | `segments.rs:287-291` | **S3** | Réécrire le commentaire (état réel, intemporel) ; NE PAS transformer en erreur |
| 3 | `into_dispatch` : skip d'arme vide repose sur invariant implicite (risque livelock futur) | `segments.rs:314-317` | **S3** | Documenter l'invariant + `debug_assert!` optionnel |
| 5 | Lacunes de tests : await en valeur (ternaire/match/court-circuit), `await f(await g())`, enregistrement `owned_string_fields` | `mod.rs#tests` | **S3** | Ajouter 3 tests (dont 1 sur le contrat teardown mémoire) |
| 7 | `next_local_id` : `saturating_add` masque l'épuisement `LocalId` (collision muette) | `hir_passes/mod.rs:70-76` | **S4** | `debug_assert!` sur le helper partagé (via @dev) |
| 4 | Spans synthétiques | `mod.rs:146-151` | **S4** | Sain — aucune action |
| 6 | Complexité du re-walk call-site | `mod.rs:64-67` | **S4** | Sain — aucune action |
| 8 | Inventaire des invariants vérifiés sains | tout le périmètre | — | Référence anti-régression |

**Priorité d'intervention** : Finding 1 (durcir l'invariant frame avant qu'une dérive future
ne le transforme en corruption mémoire) → Finding 2 (commentaire trompeur, risque de
régression induite par un mainteneur) → Finding 5 (verrouiller le contrat teardown par test)
→ 3 → 7.
