# Intégrité de la portée et du nettoyage mémoire dans le pipeline HIR
### Audit de consolidation — chemins `axle_sema` (gestion de portée / refcount / drop) et `axle_codegen` (transcription)

> **⚠️ Statut (vérifié 2026-06-15) — la criticité P0 est levée.**
> - **A.3 / A1 — use-after-free** sur le tail-return d'un `Shared` :
>   **CORRIGÉ**. Le hoist de tail unifié (`walker_ops.rs::finalize_block_tail`
>   + `hoist_result_past_decs`) calcule `collect_exit_escaping_locals` et
>   **saute les locals aliasés** — exactement la logique CASE-2b que l'audit
>   disait manquante ; pinné par `function_yielding_owned_local`. Toute la
>   §6 « P0 critique » et les redesigns Part 2-3 qui supposent ce site
>   encore divergent sont **obsolètes**.
> - **A.4 — double-free** via alias interne `let q = p` dans un value-block :
>   **FAUX POSITIF** (l'audit le marque déjà ⚠️ « à confirmer »). `refcount_balance`
>   gère `let q = p` ; le seul chemin non-sain (borrow stocké/retourné) est
>   rejeté par E0513. Cf. note mémoire `refcount-shared-aliasing-sound`.
> - **A.2 / A.4 — leak** d'un binding propriétaire dans un block-expression en
>   position de valeur : **LANDÉ** via l'« Option Y » (cf. `_prepared.md`), pas
>   l'aplatissement `value_block_flatten` de l'esquisse. Les helpers
>   `rewrite_value_blocks` / `rewrite_value_blocks_in_stmt`
>   (`axle_hir/src/visitor/rewrite.rs`, réexportés) font descendre `drop_insertion`
>   (`mod.rs:381,389`) et `refcount_balance` (`refcount_balance.rs:185,228`) dans
>   les blocs en position valeur (corps d'arm de `match`), nettoyés en place.
>   Pinné par `test_value_block_owning_binding_gets_one_dec` + `count_decs_deep`.
>   *(Distinct de `remaining.md` §0 B-S2 cas iii — un throw enterré dans un
>   block-expr, propagation d'exception, qui reste ouvert.)*
> - **A.6** (`licm` / `async_lowering` aveugles aux blocs-valeur) :
>   **CORRECT-BY-DESIGN.** `await` en bras de `match` est supporté et testé
>   (`compile_pass/concurrency/async_await_in_match.axle`, exit 6) ; ne PAS
>   hisser un `await` hors d'un bras conditionnel (short-circuit) — lowering
>   inline. `licm` ne hisse que les `let` top-level (conservateur, `licm.md`).
> - **Thèmes B/C/D** (BuilderError avalé ; identité d'exception cross-module ;
>   `defer` function-scoped) : B résolu en pratique (`reduce`/`fma` propagent via
>   `?`, hints `lifetime` documentés best-effort) ; C = durcissement HARD-01 fait
>   (invariant doc + test) ; D confirmé by-design (`language.md` = function-scoped).
>
> ---

## 0. Préambule méthodologique

### 0.1 Conditions de l'audit

L'environnement d'analyse **ne dispose ni de la toolchain Rust (`cargo`/`rustc`) ni de LLVM**. L'audit est donc **100 % statique** : lecture intégrale, traçage de flux inter-passes, `grep` ciblés. **Aucun test n'a pu être compilé ni exécuté.** En conséquence, chaque constat porte un niveau de confiance explicite, et **aucun correctif compilable n'est fourni** (seulement des descriptions et des esquisses explicitement marquées comme telles, qui devront être implémentées puis validées par les tests unitaires existants et nouveaux).

### 0.2 Légende de confiance

| Marqueur | Signification |
|----------|---------------|
| ✅ **CONFIRMÉ** | Tracé directement au code source, preuve `fichier:ligne` fournie. Le raisonnement ne dépend d'aucune hypothèse d'exécution. |
| ⚠️ **À VÉRIFIER** | Défaut plausible et argumenté, mais dont la confirmation finale exige une exécution (impossible ici) ou la consultation d'une spec non présente dans le dépôt. |
| 🟢 **SAIN** | Chemin inspecté et jugé correct ; listé pour calibrage honnête et pour éviter une « correction » destructrice. |

### 0.3 Verdict global (à lire avant tout)

La codebase est **mature, disciplinée et déjà bien découpée**. Les conventions `CONV-001…036` sont réellement appliquées par une trentaine de watchdogs `tools/check_*.sh`, les `panic!/unwrap/expect` de production sont quasi inexistants (la quasi-totalité vit dans des modules `#[cfg(test)]`), et le contrat fondateur **« sema décide, codegen transcrit »** est respecté.

**Le gisement de bugs n'est donc pas dans le « low-hanging fruit » qu'un `grep` attrape, mais dans les asymétries sémantiques entre passes** — des cas qu'aucun watchdog textuel ne peut voir parce qu'ils naissent de la *différence de comportement* entre deux visiteurs sur une même construction.

Cet audit met au jour **un défaut mémoire CRITIQUE confirmé** (corruption silencieuse, sortie processus `0`), de racine architecturale unique, avec deux manifestations distinctes. Le reste des constats est mineur ou relève du durcissement.

---

## 1. Problèmes classés par thème

> Chaque thème suit la même trame : **symptôme → modèle mental → cause racine → preuve → manifestation(s) → pourquoi les tests ne l'attrapent pas → sévérité → reproduction → direction de correction**.

---

## Thème A — Intégrité du nettoyage des **blocs-expressions** ✅ **CRITIQUE**

> *Un objet possédant (`Shared<T>` / objet alloué) qui transite par un bloc en **position valeur** — corps de fonction terminé par une expression-tail, branche de `match`/`if`/ternaire renvoyant une valeur, ou bloc dans l'initialiseur d'un `let` — n'est pas nettoyé selon la même logique que sur le chemin `return` explicite. Selon le cas, cela produit un **use-after-free** ou une **fuite** (voire un **double-free**), le tout silencieusement.*

### A.1 Modèle mental du langage concerné

Le langage admet les **blocs-expressions** : un bloc `{ stmt* ; expr }` peut occuper une position de valeur. C'est le mécanisme du **retour implicite** (corps de fonction sans `return`, valeur = expression finale), des **branches `if`/ternaire en position valeur**, et des **corps d'arms de `match`**.

Preuves d'existence (✅) :

- Le variant HIR existe : `crates/axle_hir/src/expr/mod.rs:197` → `Block(Box<crate::stmt::HirBlock>)` (et `If`, `Ternary`, `Match` aux lignes suivantes).
- Il provient du code utilisateur : `crates/axle_sema/src/hir_builder/expr/ctrl/mod.rs` (`block_expr`).
- Le corps de fonction conserve son expression-tail dans `block.result` : `crates/axle_sema/src/hir_builder/stmt/block.rs:36` (`with_result`), propagé par `FunctionBuilder::build` (`crates/axle_sema/src/hir_builder/function/builder.rs:261`).
- Le codegen les supporte : `crates/axle_codegen/src/hir_codegen/expr/control.rs:120` (`block_expr`) et le dispatch via `dispatcher.rs` (`HirExprKind::Block(b) => control::block_expr`).

### A.2 Cause racine — **deux sous-causes**, une seule origine architecturale

L'origine commune : **les passes mutantes de gestion de portée n'ont pas la même couverture de traversée que les passes d'analyse de portée.**

#### Sous-cause #1 — Le rewriter de statements **ne descend jamais dans les expressions** ✅

Les passes qui *insèrent* le nettoyage — `refcount_balance` et `drop_insertion` — implémentent le trait `HirStmtRewrite` et délèguent la traversée à `walk_stmt_rewrite`.

- `crates/axle_sema/src/hir_passes/refcount_balance.rs:100` → `impl HirStmtRewrite for Walker<'_>`
- `crates/axle_sema/src/hir_passes/drop_insertion/mod.rs:350` → `impl HirStmtRewrite for Walker<'_>`

Or `walk_stmt_rewrite` (`crates/axle_hir/src/visitor/rewrite.rs:61–136`) ne descend **que dans les blocs portés par un statement** :

```
Descente (rewrite.rs:67–110) :   If · While · DoWhile · ForLoop · ForOf · Block(stmt) · TryCatch · Synchronized
Ré-émis VERBATIM (rewrite.rs:115–135) :   VariableDecl · Expression · Return · Break · Continue · Throw · …
```

Le commentaire du code l'assume explicitement (`rewrite.rs:112–114`) : *« Re-emitted verbatim, no descent. »* **Aucune des branches de descente n'inspecte une expression.** Donc tout `HirExprKind::Block` (et `If`/`Ternary`/`Match` en position valeur) atteint **uniquement** via l'initialiseur d'un `VariableDecl`, le corps d'un `Expression`, ou un `Return`, est **invisible** à ces deux passes.

**Conséquence directe** : un binding possédant déclaré *à l'intérieur* d'un bloc-expression en position valeur n'est jamais vu par `drop_insertion` (→ pas de décrément → **fuite**) ni par `refcount_balance` (→ pas d'incrément sur un alias interne → **sous-comptage**).

#### Sous-cause #2 — Le tail du corps de fonction **est** vu, mais nettoyé avec **la mauvaise stratégie** ✅

Le corps de fonction, lui, *est* un `HirBlock` traversé par `rewrite_block`. `drop_insertion::rewrite_block` (`mod.rs:356`) gère bien `block.result` via un *hoist* (`mod.rs:382–413`) : si la valeur-résultat lit un binding du scope qu'on s'apprête à libérer, on évalue d'abord la valeur dans un temporaire, **puis** on libère, **puis** on renvoie le temporaire.

Cette intention est correcte **pour un POD**. Le problème : ce hoist **n'a ni la garde `is_returnable_pod` ni la conscience d'aliasing** que possède le chemin `Return` explicite.

Comparons les deux sites, qui devraient être un seul.

**Chemin `Return` explicite — `crates/axle_sema/src/hir_passes/drop_insertion/handle_stmt.rs:222–280`** (✅ correct, trois cas) :

```rust
match expr {
    // CAS 1 — valeur POD lisant un binding possédant :
    //   un scalaire copié ne peut pas aliaser la mémoire libérée →
    //   hoist, on libère TOUS les bindings, on renvoie le temp.
    Some(e) if is_returnable_pod(&e.ty) && self.reads_owning_binding(&e) => {
        let (tmp, decl) = self.hoist_into_temp(e, span);
        out.push(decl);
        self.emit_exit_decs(out, &HashSet::new(), span);   // libère tout
        out.push(Return(Local(tmp)));
    }
    Some(e) => {
        let escaping = collect_exit_escaping_locals(&e, …);
        if self.reads_freeable_owning_binding(&e, &escaping) {
            // CAS 2a — un scratch libérable se cache dans la valeur :
            //   hoist, on libère tout SAUF ce que la valeur aliase.
            let (tmp, decl) = self.hoist_into_temp(e, span);
            out.push(decl);
            self.emit_exit_decs(out, &escaping, span);      // exclut les alias
            out.push(Return(Local(tmp)));
        } else {
            // CAS 2b — chaque lecture peut aliaser le résultat :
            //   on NE libère PAS ces bindings, on renvoie la valeur telle quelle.
            let referenced = collect_locals(&e);
            self.emit_exit_decs(out, &referenced, span);     // SKIP les alias du résultat
            out.push(Return(e));
        }
    }
    None => { self.emit_exit_decs(out, &HashSet::new(), span); out.push(Return(None)); }
}
```

**Chemin tail (block.result) — `crates/axle_sema/src/hir_passes/drop_insertion/mod.rs:393–413`** (✅ buggé pour un objet possédant) :

```rust
let hoist = !scope.is_empty()
    && block.result lit un binding du scope;            // PAS de garde POD, PAS d'analyse d'alias
if hoist {
    let (tmp, decl) = self.hoist_into_temp(*result, block.span);
    rewritten.push(decl);                               // tmp = result   (alias, AUCUN inc)
    for &local in scope.iter().rev() {
        rewritten.push(self.mk_dec_stmt(local, block.span));   // libère TOUS les locals,
    }                                                          // y compris celui que result aliase
    block.result = Some(Local(tmp));                    // renvoie un pointeur libéré
}
```

La divergence est nette : **le tail applique inconditionnellement la stratégie du CAS 1 (hoist + libération totale)**, alors que le CAS 1 n'est sûr que parce qu'il est gardé par `is_returnable_pod` (`mod.rs:233` : seulement `I8…F64/Bool/Char`). Sur un pointeur compté, c'est précisément la branche CAS 2b (« skip l'alias du résultat ») qu'il aurait fallu emprunter.

Détail décisif (✅) : `hoist_into_temp` (`crates/axle_sema/src/hir_passes/drop_insertion/walker_ops.rs:166`) produit un simple `let tmp = init` **sans aucun `RefcountInc`**. Comme `refcount_balance` tourne *avant* `drop_insertion`, ce temporaire synthétique n'est jamais ré-équilibré non plus. `tmp = c` est donc un **alias pur**, sans bump de compteur.

### A.3 Manifestation **A1 — USE-AFTER-FREE** sur retour implicite d'un `Shared<T>` ✅

Programme minimal :

```ts
fn make() : Shared<Cell> {
    let c = new shared Cell(42);
    c                       // tail-expression, PAS de `return`
}
```

Déroulé après `drop_insertion` (chemin `mod.rs:393–413`) :

1. `scope = [c]`, `block.result = Local(c)` lit `c` → `hoist = true`.
2. `tmp = c` (`hoist_into_temp`, **aucun inc**) → `tmp` et `c` pointent le même objet, refcount toujours **1**.
3. `dec c` (`mk_dec_stmt`) → refcount **1 → 0** → **free + dtor**.
4. `block.result = Local(tmp)` → **`tmp` est un pointeur libéré** → **USE-AFTER-FREE** dès que l'appelant lit la valeur.

Contraste — la **même** fonction écrite avec un `return` explicite est **correcte** :

```ts
fn make() : Shared<Cell> { let c = new shared Cell(42); return c; }
```

→ `handle_stmt.rs` CAS 2b → `referenced = {c}` → `emit_exit_decs(out, &{c}, …)` **SKIP `c`** → `c` n'est pas décrémenté, il est renvoyé vivant, l'appelant en prend la propriété. **Aucun UAF.**

> **Le même programme est correct avec `return c;` et corrompu avec `{ …; c }`.** C'est la signature exacte d'une divergence de logique entre deux sites qui devraient être unifiés.

Note sur `HeapOwned` vs `Shared` : pour un objet `HeapOwned` ce cas est souvent « sauvé » parce qu'`escape` ne l'enregistre pas pour drop quand il s'échappe (voir commentaire dans `handle_stmt.rs`). Pour un `Shared`, l'enregistrement est inconditionnel (`is_shared_like`), d'où l'UAF déterministe.

### A.4 Manifestation **A2 — FUITE** (et **double-free** ⚠️) sur bloc-expression en position valeur ✅ / ⚠️

Programmes concernés :

```ts
let n = { let s = new shared Cell(1); s.n };     // (i) bloc dans un initialiseur
let r = match x { Foo => { let s = new shared T(); s.f }, _ => 0 };  // (ii) corps d'arm
```

Déroulé :

1. Le bloc interne est un `HirExprKind::Block`, atteint **uniquement** via l'initialiseur du `let` (cas i) ou via le corps d'arm (cas ii). En codegen, le corps d'arm est bien abaissé comme une **valeur** : `crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:80` → `cg.lower_expr(&arm.body)`.
2. `walk_stmt_rewrite` **ne descend pas** dans `VariableDecl`/`Expression` (sous-cause #1) → `drop_insertion` ne voit jamais `s` → **aucun décrément émis** → refcount reste **1** → **FUITE** (✅).
3. `refcount_balance` (`refcount_balance.rs:103`) ne voit jamais un alias interne `let q = p` placé dans un tel bloc → **aucun `RefcountInc`** → **sous-comptage**. Si `q` et `p` sont décrémentés par ailleurs (par exemple dans une portée englobante qui, elle, est visitée), on obtient **1 création, 0 inc, 2 dec → double-free** (⚠️ à confirmer par exécution).

Le codegen est ici **fidèle et donc innocent** : `block_expr` (`control.rs:120`) se contente d'abaisser les statements puis `cg.lower_expr(result)` — **il n'émet aucun nettoyage propre**, par contrat (« codegen transcrit »). L'omission est donc **intégralement** dans le HIR, et le codegen la propage telle quelle.

### A.5 L'asymétrie architecturale au cœur du défaut ✅

Le point qui rend ce bug *traître* : **les passes qui *analysent* la portée descendent bien dans les blocs-expressions, alors que les passes qui *nettoient* la portée n'y descendent pas.**

| Passe | Rôle | Mécanisme | Descend dans les blocs-expr ? | Preuve |
|-------|------|-----------|:---:|--------|
| `escape::collect` | analyse | `HirVisit` + `visit_expr` | **OUI** | `escape/collector.rs:64,94` |
| `escape::promote` | mutation (promotion pile) | `HirVisitMut` + `visit_expr` | **OUI** | `escape/promoter.rs:27,28` |
| `ownership::check` | analyse (bloquant) | walk dédié | **OUI** | `ownership/flow/walk/expr.rs:158` (`Block(b) => walk_block`) |
| `may_throw` | analyse | `HirVisit` | **OUI** | `hir_analyses` |
| **`refcount_balance`** | **mutation (inc/dec)** | **`HirStmtRewrite`** | **NON** | `refcount_balance.rs:100` + `rewrite.rs:115` |
| **`drop_insertion`** | **mutation (drops)** | **`HirStmtRewrite`** | **NON** | `drop_insertion/mod.rs:350` + `rewrite.rs:115` |

**Lecture** : un bloc-expression **passe l'`ownership::check`** (sa portée est validée, ses bindings sont vus, ses promotions de pile sont appliquées) **puis fuit ou corrompt la mémoire à l'exécution**, parce que l'étape qui aurait dû y insérer le nettoyage ne l'a jamais traversé. La validation et le nettoyage ont **deux portées de traversée différentes** ; c'est l'invariant brisé.

### A.6 Portée du point aveugle — passes à auditer sous le même angle

Quatre passes implémentent `HirStmtRewrite` :

| Passe | Statut | Risque |
|-------|--------|--------|
| `refcount_balance.rs:100` | ✅ **buggé confirmé** | sous-comptage dans blocs-expr (A2) |
| `drop_insertion/mod.rs:350` | ✅ **buggé confirmé** | fuite (A2) + UAF (A1, via divergence hoist) |
| `licm/mod.rs:45` | ⚠️ **à auditer** | un hoist d'invariant calculé à travers/dans un bloc-expression pourrait déplacer du code en violant la portée ou la sûreté d'évaluation |
| `async_lowering/normalize.rs:51` | ⚠️ **à auditer** | une normalisation de `await` ne descendant pas dans un bloc-expression pourrait manquer un `await` en position valeur |

### A.7 Pourquoi les tests existants ne l'attrapent pas ✅

Inventaire des échantillons `Shared` (`tests/samples/compile_pass/memory/` : `shared_dtor_called.axle`, `shared_wrap_try_unwrap.axle`, `weak_upgrade_live.axle`, …) :

- Tous utilisent soit un **drop en fin de scope normal**, soit un **`return` EXPLICITE d'un POD** — **jamais** un `Shared` renvoyé en **tail-expression**, ni un binding possédant déclaré **dans un bloc-expression en position valeur**.
- `shared_dtor_called.axle` **note lui-même** qu'une fuite est silencieuse (le processus sort `0`). Un test qui ne peut pas distinguer « libéré » de « fuité » ne peut pas, par construction, attraper A2.

**Aucun test `.axle` ne couvre les formes A1/A2.** C'est un angle mort de la suite, pas une régression : le cas n'a jamais été exercé.

### A.8 Sévérité & reproduction

- **Sévérité : CRITIQUE.** Corruption mémoire silencieuse (UAF en A1, double-free possible en A2), fuite en A2 ; aucune des deux ne lève d'erreur de compilation ni ne change le code de sortie. C'est exactement le « no merde sur la mémoire » que la consigne proscrit.
- **Reproduction (à exécuter une fois la toolchain disponible)** : voir Partie 5, tests `tail_return_shared_uaf.axle`, `value_block_owning_leak.axle`, `value_block_alias_double_free.axle`.

### A.9 Direction de correction (esquisse, **non compilable**, à implémenter + tester)

Deux leviers complémentaires, **tous deux des normalisations** (donc dans le périmètre « pas de feature, on consolide ») :

1. **Aplatir les blocs-expressions avant les passes mutantes.** Introduire une passe de normalisation `value_block_flatten` (cf. Parties 2 & 3) qui, **avant** `refcount_balance`/`drop_insertion`, *hisse* les statements internes d'un bloc-expression au niveau statement et matérialise le résultat dans un temporaire. Après cette passe, **plus aucun binding possédant ne vit en position valeur** : les passes mutantes existantes redeviennent suffisantes sans changement de leur logique de traversée. C'est l'option **préférée** : elle supprime la *cause* (l'asymétrie de traversée) plutôt que de la rattraper passe par passe.
2. **Unifier la logique de sortie-par-valeur.** Fusionner le hoist du `Return` (`handle_stmt.rs:222–280`) et celui du tail (`mod.rs:393–413`) dans **un seul** helper `flush_scope_for_value_exit(value, escaping)` qui applique les trois cas (POD-hoist / hoist-non-aliasé / skip-aliasé). Même après l'aplatissement (1), cet helper supprime la divergence de fond et garantit que tout futur site de « sortie par valeur » se branche sur la même logique.

> Les deux leviers sont complémentaires : (1) tarit la source, (2) verrouille l'invariant pour l'avenir. La Partie 3 fournit l'arbre d'appel complet des deux.

---

## Thème B — Avalement silencieux d'erreurs du builder ✅ **MINEUR**

> *Quelques sites jettent un `BuilderError` au lieu de le propager, en contradiction avec le principe « no silent fallback ».*

Sites confirmés (✅) — `let _ = builder.build_call(...)` :

| Fichier:ligne | Contexte | Jugement |
|---------------|----------|----------|
| `optimization/intrinsics/lifetime.rs:91` | `llvm.lifetime.start` hint | tolérable (best-effort), mais **à nommer comme tel** |
| `optimization/intrinsics/lifetime.rs:108` | `llvm.lifetime.end` hint | idem |
| `vector_builtins/reduce.rs:182` | réduction vectorielle | **masque un vrai échec d'émission** |
| `vector_builtins/fma.rs:124` | FMA vectoriel | **masque un vrai échec d'émission** |

S'ajoutent **7** occurrences `.map_err(|_| …)` qui écrasent la cause sous-jacente du `BuilderError` (perte d'information de diagnostic).

**Direction** (Partie 4) : un helper `cg.build_call_checked(…) -> Result<…, CodegenError>` qui propage ; pour les deux *hints* `lifetime`, conserver l'intention « best-effort » mais via un nommage explicite (`emit_lifetime_hint_best_effort`) qui *documente* que l'échec est volontairement non fatal — au lieu d'un `let _ =` muet indistinguable d'un oubli.

**Sévérité** : MINEUR (pas de bug mémoire ; risque = un échec LLVM réel passe inaperçu et produit un diagnostic dégradé en aval).

---

## Thème C — Identité d'exception **cross-module** (stdlib ↔ programme) ⚠️ **À VÉRIFIER**

> *Le modèle d'exceptions repose sur des identifiants de classe ; entre le bitcode de la stdlib et le programme utilisateur, ces identifiants diffèrent, et la résolution se fait par nom.*

Constat (✅ pour le mécanisme, ⚠️ pour le risque) : `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs` route un `throw` traversant la frontière stdlib via `axle_native_throw(name, message)` parce que les `TypeId` ne coïncident pas entre les deux unités de compilation ; la correspondance nom → id est rétablie par le prologue de classe de `main`.

**Risque** : si une classe d'exception de la stdlib **atteignable** à l'exécution n'est **pas présente** dans la table de types du programme utilisateur (parce qu'elle n'est jamais nommée explicitement côté user), la résolution nom → id peut échouer. Le comportement exact en ce cas (diagnostic ? fallback ? UB ?) **doit être vérifié côté runtime** (non inspectable ici).

**Direction** : garantir l'enregistrement, dans la table de types user, de **toutes** les classes d'exception stdlib transitivement atteignables (via la fermeture de sous-typage déjà calculée par `subclass_closure`), ou à défaut un **échec diagnostiqué** explicite — jamais un fallback silencieux.

---

## Thème D — Portée de `defer` : **function-scoped** ⚠️ **À VÉRIFIER vs spec**

Constat (✅) : `defer` est **function-scoped** en codegen — `crates/axle_codegen/src/hir_codegen/.../emit_body.rs` pousse/dépile **une** frame par fonction (≈ l.113/131), le payload étant poussé par le dispatcher (≈ l.145). Sémantique de type Go. Un `defer` à l'intérieur d'un bloc-expression s'exécute donc en **fin de fonction**, pas en fin de bloc.

**À vérifier** : que cette sémantique correspond bien à la spec du langage (non présente dans le dépôt inspecté). Si la spec attend un `defer` **block-scoped**, il y a divergence à corriger. Aucune action tant que la spec n'est pas confirmée.

---

## 1.bis — Chemins inspectés et jugés **sains** (calibrage)

Pour éviter toute « correction » destructrice, voici les zones explicitement vérifiées correctes (🟢) :

- **Élargissement de type de retour** : `return_widening` traite **à la fois** `f.body.result` (≈ l.45) **et** les `Return` (≈ l.57). **Pas** d'angle mort sur les retours implicites ici — contraste instructif avec `drop_insertion`, qui aurait dû suivre le même schéma.
- **Fermeture de sous-typage** : `hir_analyses/subclass_closure.rs` calcule une fermeture transitive correcte respectant l'ordre de déclaration ; le codegen la consomme via `exceptions/dispatch.rs` (union des fermetures pour le multi-catch). 🟢
- **Module exceptions (codegen)** : `exceptions/{mod,try_catch,try_layout,dispatch,throw,unwind,post_call_check}.rs` lu intégralement. La gestion `finally`/cleanup/`defer` par snapshots de profondeur est soignée ; l'ordre push/pop de `finally_stack` est correct (push avant le corps du `try`, pop avant l'émission inline du `finally`, afin qu'un `return`/`throw` **dans** le `finally` propage bien vers l'extérieur). Aucun bug évident. 🟢
- **Hiérarchie d'erreurs Rust** : `CodegenError` (`thiserror`, 5 variantes) + `From<inkwell::BuilderError>` (`error/mod.rs:121`) + helpers `llvm_err/emit_err/internal_err/unsupported`. Propre. 🟢
- **Modèle d'exceptions par *polling*** : pas de `landingpad` LLVM ; `throw` direct dans un `try` = comparaison d'id + branch ; `throw` via appel = stash thread-local + `axle_has_exception()` après chaque appel (`exceptions/post_call_check.rs`). Cohérent et lisible. 🟢

---

## 2. Correction d'architecture (schémas ASCII)

### 2.1 Pipeline sema **actuel** — et l'endroit exact où l'invariant se brise

```
 ÉTAGES SEMA (HIR)                         DESCEND DANS LES BLOCS-EXPRESSIONS ?
 ════════════════                          (HirExprKind::Block / If / Ternary / Match en position valeur)

 [0] Stdlib synthesis
       |
       v
 [1] Pre-passes
       preregister_ids / signatures / field_layouts
       lower_declarations
       synth_dtor
       |
       v
 [2] Pre-check transforms
       const_fold ............................................ (analyse locale)
       peephole
       escape::promote  ▸ HirVisitMut + visit_expr ........... OUI  ✓  (promoter.rs:27)
       |
       v
 [3] Checks bloquants  +  transforms entrelacés  (CheckRegistry, checks_run.rs)
       ownership::check ▸ walk dédié ......................... OUI  ✓  (flow/walk/expr.rs:158)
          ⟂ refcount_balance ▸ HirStmtRewrite ............... NON  ✗  (refcount_balance.rs:100)
          ⟂ drop_insertion   ▸ HirStmtRewrite ............... NON  ✗  (drop_insertion/mod.rs:350)
       exception_check / flow / return_type
          ⟂ return_widening ▸ traite body.result ET Return .. OUI  ✓  (return_widening.rs:45,57)
       range / double_await / closeable / unsupported / main_present
       |
       v
 [4] Post-check transforms
       inline_trivial / self_tail_call / strength_reduce
       licm     ▸ HirStmtRewrite ............................. NON  ✗  (licm/mod.rs:45)      [⚠️ à auditer]
       cse / dce / uninit_alloc / monotonic_break
       auto_vectorize / slot_class
       |
       v
 [5] Analyses (hir_analyses::run_all)
       may_throw ▸ HirVisit ................................. OUI  ✓
       subclass_closure ....................................... OUI  ✓
       |
       v
 [6] Invariants (debug)

 LÉGENDE :  ✓ = la passe voit l'intérieur des blocs-expressions
            ✗ = la passe NE voit PAS l'intérieur des blocs-expressions
            ⟂ = transform entrelacé avec le check de la ligne au-dessus
```

> **Le défaut tient en une ligne du schéma** : à l'étage [3], `ownership::check` (✓) et ses transforms `refcount_balance`/`drop_insertion` (✗) **n'ont pas la même portée de traversée**. Ce qui est *validé* (✓) n'est pas intégralement *nettoyé* (✗).

### 2.2 Le point aveugle, vu de près

Soit le programme `let n = { let s = new shared Cell(1); s.n };`. Voici l'arbre HIR et qui le visite :

```
 VariableDecl  n                          ┌─ vu par drop_insertion ? ─┐
   └─ init: Expr::Block ◀───────────────  │  walk_stmt_rewrite NE      │
        ├─ stmt: VariableDecl  s          │  descend PAS dans          │
        │    └─ init: new shared Cell(1)  │  VariableDecl.init         │
        │                                 │       ⇒  s INVISIBLE        │
        └─ result: Expr::FieldAccess s.n  └────────────────────────────┘
                                                       │
                          ownership::check descend ───┘ (flow/walk/expr.rs:158)
                          escape::promote  descend ───┘ (promoter.rs:27)
                                                       │
                                            ⇒  s EST validé, EST promu,
                                               mais N'EST JAMAIS décrémenté
                                               ⇒  FUITE (refcount reste 1)
```

Et le cas tail du corps de fonction (`fn make(): Shared<Cell> { let c = new shared Cell(42); c }`), qui **est** visité mais mal nettoyé :

```
 FunctionBody  (HirBlock — visité par rewrite_block, mod.rs:356)
   ├─ stmt: VariableDecl  c = new shared Cell(42)        refcount(c) = 1
   └─ result: Local(c)
                 │
                 ▼   drop_insertion::rewrite_block hoist (mod.rs:393–413)
        ┌─────────────────────────────────────────────────────────────┐
        │  tmp = c            (hoist_into_temp — AUCUN inc)  rc(c)=1     │
        │  dec c              (mk_dec_stmt)                  rc(c)=1→0  ─┼──▶ free + dtor
        │  result = tmp                                                 │
        └─────────────────────────────────────────────────────────────┘
                 │
                 ▼   l'appelant lit `tmp`  ──────────────────────────────▶  ☠ USE-AFTER-FREE

  COMPARER au chemin `return c;`  (handle_stmt.rs CAS 2b) :
        referenced = {c}  ⇒  emit_exit_decs(out, {c})  SKIP c  ⇒  c renvoyé vivant  ⇒  ✓ correct
```

### 2.3 Architecture **cible** — tarir la source par une normalisation

**Principe directeur** : *aucun binding possédant ne doit subsister en position valeur au moment où les passes mutantes s'exécutent.* On insère une passe de **normalisation** `value_block_flatten` à l'étage [2] (pré-check), **avant** `refcount_balance`/`drop_insertion`. Elle réécrit tout `HirExprKind::Block` (et, par extension contrôlée, `If`/`Ternary`/`Match` en position valeur) en :

```
 AVANT (position valeur) :              APRÈS value_block_flatten (forme normalisée) :

   let n = {                              { let s = new shared Cell(1);     ◀─ statements hissés
             let s = new shared Cell(1);    let __v0 = s.n;                 ◀─ résultat matérialisé
             s.n                            } ;                                en temporaire
           } ;                            let n = __v0 ;                    ◀─ le `let` lit le temp
```

À l'issue de cette passe, le binding `s` vit dans un **bloc-statement ordinaire** (branche `Block(b)` de `walk_stmt_rewrite`, `rewrite.rs` — **traversée existante**) ; `drop_insertion`/`refcount_balance` le voient **sans aucune modification de leur logique**. Le défaut disparaît à la racine.

```
 PIPELINE CIBLE (extrait étages [2]–[3])

 [2] Pre-check transforms
       const_fold
       peephole
   ┌─▶ value_block_flatten   ◀── NOUVELLE PASSE (normalisation, pas une feature)
   │     • hisse les stmts des blocs-expressions au niveau statement
   │     • matérialise chaque résultat de bloc-valeur dans un temp
   │     • idempotente : un 2ᵉ passage ne change rien
   │     • ordre d'évaluation strictement préservé (cf. §2.4)
   │     escape::promote
   │       |
   │       v
   └─ [3] ownership::check
            ⟂ refcount_balance ▸ HirStmtRewrite ── voit désormais TOUT ── ✓ (inchangé)
            ⟂ drop_insertion   ▸ HirStmtRewrite ── voit désormais TOUT ── ✓ (inchangé)
                                  + appelle le helper unifié flush_scope_for_value_exit (§2.5)
```

### 2.4 Pourquoi placer `value_block_flatten` en [2] et pas ailleurs (ordre & légende)

```
 CONTRAINTES D'ORDONNANCEMENT (→ = "doit précéder")

   escape::collect ─────────────────────────────▶ value_block_flatten ?
        NON : escape voit déjà les blocs-expr (visit_expr) ; il peut tourner avant
              OU après l'aplatissement sans perte. On le laisse AVANT pour ne pas
              perturber l'analyse d'échappement par l'introduction de temporaires.

   value_block_flatten ─────────────────────────▶ refcount_balance      [IMPÉRATIF]
   value_block_flatten ─────────────────────────▶ drop_insertion        [IMPÉRATIF]
        Les passes mutantes doivent voir la forme APLATIE.

   const_fold / peephole ───────────────────────▶ value_block_flatten   [SOUHAITABLE]
        Replier les constantes AVANT réduit le nombre de blocs-valeur triviaux
        à hisser (un { 1 } se replie en 1 et n'a plus besoin d'aplatissement).
```

**Préservation de l'ordre d'évaluation (invariant non négociable)** : le hissage doit conserver l'ordre *textuel* d'évaluation des effets de bord. Pour un bloc-valeur en argument d'appel ou en sous-expression, le temporaire est introduit **au point de séquence le plus proche dominant l'usage**, jamais déplacé au-delà d'un autre effet de bord. (L'arbre d'appel de la Partie 3 détaille la règle cas par cas, notamment les arms de `match` qui terminent par un `return`.)

### 2.5 Unification du nettoyage de sortie-par-valeur

Même après l'aplatissement, on supprime la **divergence de fond** entre les deux sites de hoist en les faisant converger vers un helper unique :

```
 AVANT (deux sites divergents) :

   handle_stmt.rs:222   Return(e)      ──▶ logique A (3 cas, gardée POD + alias)   ✓
   mod.rs:393           block.result   ──▶ logique B (hoist + free-all, sans garde) ✗

 APRÈS (un seul helper, deux appelants) :

                         ┌───────────────────────────────────────────────┐
   Return(e)        ────▶│  flush_scope_for_value_exit(value, scope_locals)│
   block.result(e)  ────▶│    → classe le cas (POD / aliasé / non-aliasé)  │──▶ stmts émis
   (tout futur site)────▶│    → applique la stratégie correcte unique      │      uniformes
                         └───────────────────────────────────────────────┘
```

**Responsabilité** : ce helper devient le **seul** détenteur de la règle « comment quitter une portée en renvoyant une valeur sans corrompre ni fuir ». Tout site qui produit une valeur sortant d'une portée possédante l'appelle ; aucun ne réimplémente la logique. C'est l'application directe de la consigne « chaque tâche doit être là où elle est censée être ».

### 2.6 Effet de bord positif sur l'optimisation du HIR (consigne « optimiser plus facilement avant LLVM »)

La forme aplatie est **plus régulière** : tous les bindings vivent au niveau statement, tous les résultats de blocs-valeur sont des temporaires nommés. Les passes [4] (`licm`, `cse`, `dce`, `strength_reduce`) opèrent alors sur une représentation où **le data-flow est explicite au niveau statement**, sans avoir à raisonner sur des valeurs enfouies dans des blocs imbriqués. Cela lève aussi (⚠️ à confirmer par audit) le risque latent de `licm` sur les blocs-expr (§A.6), puisque ceux-ci n'existent plus quand `licm` tourne.

```
 BÉNÉFICE TRANSVERSE

   blocs-expr imbriqués          value_block_flatten          statements plats + temps nommés
   (data-flow implicite)   ───────────────────────────▶      (data-flow explicite)
                                                                     │
                                            licm / cse / dce raisonnent plus simplement
                                            + le point aveugle §A.6 disparaît mécaniquement
```

---

## 3. Plan algorithmique complet (arbre d'appel)

> Objectif : *ne laisser place à aucun imprévu.* Chaque fonction est nommée par ce qu'elle décide ou produit ; l'indentation est la **relation d'appel** ; la matrice finale prouve que **chaque cas** d'entrée atteint exactement une feuille.

### 3.1 Conventions de nommage

- `flatten_*` → réécriture (normalisation) ; produit une forme aplatie.
- `classify_*` → renvoie une énumération de cas (pas d'effet de bord).
- `emit_*` / `push_*` → produit des statements HIR.
- `is_* / reads_*` → prédicat booléen pur.
- `collect_*` → renvoie un ensemble (lecture seule).

### 3.2 Arbre d'appel — passe de normalisation `value_block_flatten`

```
value_block_flatten(program)                                  ── entrée de passe (étage [2])
│
├─ for each function f in program.functions:
│   └─ flatten_block_in_statement_position(f.body)            ── le corps EST un bloc-statement
│
└─ flatten_block_in_statement_position(block)                 ── réécrit un HirBlock "plat"
    │   // un bloc en position STATEMENT : ses stmts restent des stmts.
    │   // On ne hisse rien ICI ; on descend pour aplatir les VALEURS internes.
    │
    ├─ for each stmt in block.stmts:
    │   └─ flatten_value_blocks_in_statement(stmt) ─────────────┐
    │                                                           │
    └─ if let Some(result) = block.result:                      │
        └─ flatten_value_blocks_in_expression(result, &mut prelude_of_block)
            // un éventuel bloc-valeur en position result est aplati ;
            // son prélude (stmts hissés) est inséré en fin de block.stmts.
                                                                │
flatten_value_blocks_in_statement(stmt) ◀───────────────────────┘
│   // dispatch par catégorie de statement ; chaque sous-expression
│   // pouvant héberger un bloc-valeur est confiée à l'aplatisseur d'expression,
│   // qui REMONTE un "prélude" de statements à insérer AVANT stmt.
│
├─ VariableDecl(decl):
│     prelude = []
│     decl.init = flatten_value_blocks_in_expression(decl.init, &mut prelude)
│     emit_prelude_then(prelude, stmt)            // prélude AVANT le let → ordre préservé
│
├─ Expression(e):
│     prelude = []
│     e = flatten_value_blocks_in_expression(e, &mut prelude)
│     emit_prelude_then(prelude, stmt)
│
├─ Return(Some(e)):
│     prelude = []
│     e = flatten_value_blocks_in_expression(e, &mut prelude)
│     emit_prelude_then(prelude, Return(e))       // la valeur de retour devient un temp simple
│
├─ Throw(e):  // identique à Return : la valeur lancée est aplatie
│     … emit_prelude_then(prelude, Throw(e))
│
├─ If / While / DoWhile / For* / Synchronized / TryCatch:
│     // ces statements PORTENT des blocs-statements → on récurse structurellement,
│     // ET on aplatit l'expression de CONDITION / d'ITÉRATEUR (qui peut être un bloc-valeur).
│     flatten_condition_or_iterator_expressions(stmt)   // via flatten_value_blocks_in_expression
│     for each carried_block in stmt:
│        flatten_block_in_statement_position(carried_block)
│
└─ Break | Continue | Free | Drop* | SuperCall | … (sans sous-expression hébergeante):
      // rien à aplatir → ré-émis verbatim
      noop


flatten_value_blocks_in_expression(expr, prelude) -> expr     ── COEUR de la normalisation
│   // Renvoie une expression GARANTIE sans bloc-valeur en racine ni dans ses enfants,
│   // en accumulant dans `prelude` les statements à exécuter AVANT le point d'usage.
│
├─ classify_value_carrier(expr):
│   │
│   ├─ NotACarrier  (Local, Literal, FieldAccess pur, …):
│   │     // descendre dans les enfants au cas où un bloc-valeur s'y cache
│   │     for each child of expr:
│   │        child = flatten_value_blocks_in_expression(child, prelude)
│   │     return expr
│   │
│   ├─ ValueBlock(b):                              // HirExprKind::Block
│   │     return hoist_value_block(b, prelude)
│   │
│   ├─ ValueIf(cond, then_b, else_b):              // If en position valeur
│   │     return hoist_value_branches(cond, [then_b, else_b], prelude)
│   │
│   ├─ ValueTernary(cond, a, b):                   // Ternary en position valeur
│   │     return hoist_value_branches(cond, [a, b], prelude)
│   │
│   └─ ValueMatch(scrutinee, arms):                // Match en position valeur
│         return hoist_value_match(scrutinee, arms, prelude)
│
│
├─ hoist_value_block(b, prelude) -> Local(tmp):
│     flatten_block_in_statement_position(b)            // aplatir l'intérieur d'abord
│     for each s in b.stmts:  prelude.push(s)           // hisser les stmts du bloc
│     tmp = fresh_temp(b.result.ty)
│     if b.result is Some(r):
│        r = flatten_value_blocks_in_expression(r, prelude)
│        prelude.push( VariableDecl(tmp = r) )          // matérialiser le résultat
│     else:
│        prelude.push( VariableDecl(tmp = unit) )       // bloc-valeur unit
│     return Local(tmp)
│
├─ hoist_value_branches(cond, branches, prelude) -> Local(tmp):
│     cond = flatten_value_blocks_in_expression(cond, prelude)
│     tmp = fresh_temp(join_type(branches))             // type du point de jointure
│     // réécrire en if/else-STATEMENT qui ASSIGNE le temp dans chaque branche,
│     // ce qui supprime la position valeur :
│     emit_if_statement_assigning_temp(cond, branches, tmp, prelude)
│        └─ for each branch_block:
│              flatten_block_in_statement_position(branch_block)
│              ensure_branch_yields_into(tmp, branch_block)   // result → `tmp = result`
│     return Local(tmp)
│
└─ hoist_value_match(scrutinee, arms, prelude) -> Local(tmp):
      scrutinee = flatten_value_blocks_in_expression(scrutinee, prelude)
      tmp = fresh_temp(join_type(arms))
      emit_match_statement_assigning_temp(scrutinee, arms, tmp, prelude)
         └─ for each arm:
               flatten_block_in_statement_position(arm.body_as_block)
               classify_arm_termination(arm):
                  ├─ FallsThrough:  ensure_branch_yields_into(tmp, arm.body)  // result → tmp = result
                  └─ Terminates(return/throw/break):                          // arm qui sort
                        // PAS de "tmp = result" : l'arm ne rejoint jamais le point de jointure.
                        leave_arm_as_terminating(arm)
      return Local(tmp)
```

> **Points sensibles déjà couverts par l'arbre** :
> - **arm de `match` qui se termine par `return`/`throw`/`break`** → `classify_arm_termination` ⇒ on n'injecte **pas** d'assignation `tmp = …` (sinon code mort après terminateur). C'est exactement le cas que le codegen actuel gère déjà (cf. `match_expr.rs:385`, commentaire « An arm body that terminates the block… ») ; la normalisation le respecte.
> - **bloc-valeur `unit`** (sans `result`) → `hoist_value_block` matérialise quand même un temp `unit`, pour que les callers en slot phi aient une valeur (miroir de `cg.unit_placeholder()`).
> - **ordre d'évaluation** → tout passe par `prelude` inséré **avant** le point d'usage via `emit_prelude_then`, jamais après un effet de bord ultérieur.
> - **idempotence** → après un premier passage, `classify_value_carrier` ne renvoie plus que `NotACarrier` (plus aucun bloc en position valeur) ; un second passage est un no-op.

### 3.3 Arbre d'appel — helper unifié `flush_scope_for_value_exit`

Après l'aplatissement, **les sorties par valeur subsistantes** (le `Return(temp)` issu de la normalisation, et tout `return e` que l'auteur a écrit explicitement) passent par **un seul** helper, qui remplace la logique divergente de `handle_stmt.rs:222` et `mod.rs:393`.

```
flush_scope_for_value_exit(value, scope_locals, walker) -> Vec<HirStmt>
│   // value        : l'expression renvoyée (Return) ou yieldée (block.result)
│   // scope_locals : les bindings possédants de la portée qu'on quitte
│   // PRODUIT      : les stmts (hoist éventuel + décréments) + la sortie finale
│
├─ classify_value_exit(value, scope_locals, walker):
│   │
│   ├─ VoidExit                       // value == None (return; )
│   │     → drop_all(scope_locals)
│   │
│   ├─ PodReadingOwning               // is_returnable_pod(value.ty) && reads_owning_binding
│   │     // un scalaire copié ne peut pas aliaser la mémoire libérée
│   │     → hoist_then_drop_all(value, scope_locals)
│   │
│   ├─ AliasOnly                      // chaque binding lu PEUT aliaser le résultat
│   │     // ex. `c` dans `return c;` / tail `c`
│   │     → drop_all_except(scope_locals, aliased = collect_locals(value))
│   │        then yield value verbatim          ◀── CORRIGE l'UAF (A1) : l'alias N'est PAS libéré
│   │
│   └─ FreeableScratchHidden          // un scratch libérable se cache, hors alias du résultat
│         escaping = collect_exit_escaping_locals(value, …)
│         → hoist_then_drop_except(value, scope_locals, escaping)
│
├─ drop_all(locals):                  for l in locals.rev(): emit mk_dec_stmt(l)
├─ drop_all_except(locals, keep):     for l in locals.rev() if l ∉ keep: emit mk_dec_stmt(l)
├─ hoist_then_drop_all(value, locals):
│     (tmp, decl) = hoist_into_temp(value); emit decl; drop_all(locals); yield Local(tmp)
└─ hoist_then_drop_except(value, locals, keep):
      (tmp, decl) = hoist_into_temp(value); emit decl; drop_all_except(locals, keep); yield Local(tmp)
```

**Correspondance avec le code existant** (pour montrer que l'helper *absorbe* les trois cas déjà corrects de `Return` et *ajoute* la garde manquante au tail) :

| Cas de `classify_value_exit` | Équivalent actuel `Return` (correct) | Équivalent actuel `tail` (avant fix) |
|------------------------------|--------------------------------------|--------------------------------------|
| `VoidExit` | `handle_stmt.rs:275` | `mod.rs` branche `else` (decs) |
| `PodReadingOwning` | `handle_stmt.rs:237` (CAS 1) | **absent** → fix |
| `AliasOnly` | `handle_stmt.rs:266–270` (CAS 2b) | **absent** (le tail libérait l'alias) → **corrige l'UAF** |
| `FreeableScratchHidden` | `handle_stmt.rs:254–264` (CAS 2a) | **absent** → fix |

### 3.4 Matrice de couverture — preuve qu'aucun cas n'échappe

| # | Forme d'entrée | Type de la valeur | Atteint par | Feuille atteinte | Résultat |
|---|----------------|-------------------|-------------|------------------|----------|
| 1 | `return 42;` | POD, ne lit aucun owning | `flush` | `AliasOnly`→`drop_all_except(∅)` ≡ drop_all | ✅ tout libéré, retour scalaire |
| 2 | `return n;` (n POD lisant owning) | POD lisant owning | `flush` | `PodReadingOwning` | ✅ hoist + drop_all |
| 3 | `return c;` (c = Shared possédé) | pointeur, alias du résultat | `flush` | `AliasOnly` | ✅ c **non** libéré, renvoyé vivant |
| 4 | `{ …; c }` tail, c = Shared | pointeur, alias du résultat | normalisé → `Return(c)` → `flush` | `AliasOnly` | ✅ **UAF A1 corrigé** |
| 5 | `return f(scratch);` (scratch libérable) | pointeur, scratch non aliasé | `flush` | `FreeableScratchHidden` | ✅ hoist + drop sauf escaping |
| 6 | `let n = { let s=…; s.f };` | quelconque | `value_block_flatten`→`hoist_value_block` | stmts hissés, `s` au niveau stmt | ✅ **fuite A2 corrigée** (s vu par drop_insertion) |
| 7 | `let q = p;` dans un bloc-valeur | Shared alias | aplati → `let q=p` au niveau stmt | vu par `refcount_balance` | ✅ inc émis (**double-free A2 corrigé**) |
| 8 | `match x { A => {…; v}, _ => 0 }` valeur | join type | `hoist_value_match` | arms aplatis, `tmp = v` par arm fall-through | ✅ chaque arm nettoyé |
| 9 | `match x { A => return e, _ => v }` | join type | `hoist_value_match` + `classify_arm_termination` | arm A `Terminates` (pas de `tmp=`), arm _ `FallsThrough` | ✅ pas de code mort, sortie A correcte |
| 10 | `if c { a } else { b }` valeur | join type | `hoist_value_branches` | if-stmt assignant `tmp` | ✅ branches nettoyées |
| 11 | `cond ? a : b` valeur | join type | `hoist_value_branches` | idem ternaire | ✅ |
| 12 | bloc-valeur `unit` (`{ stmt; }`) | unit | `hoist_value_block` | `tmp = unit` | ✅ valeur de slot fournie |
| 13 | `return;` (void) | — | `flush` | `VoidExit` | ✅ drop_all, return None |
| 14 | bloc-valeur imbriqué dans un argument d'appel | quelconque | `flatten_value_blocks_in_expression` (descente enfants) | prélude avant l'appel | ✅ ordre préservé |

**Invariant de complétude** : `classify_value_carrier` est **exhaustif** sur les variants de contrôle-en-valeur (`Block/If/Ternary/Match`) + `NotACarrier` ; `classify_value_exit` est **exhaustif** sur (void / POD-owning / alias-only / scratch-caché). Tout `match` sur ces classifications doit rester **sans branche `_` fourre-tout** (même discipline que `rewrite.rs:115` : un nouveau variant force une décision de routage explicite plutôt qu'un pass-through silencieux).

---

## 4. Refactors transverses (duplication, responsabilités, constantes)

> Tous ces refactors sont **sans changement de comportement** ; ils servent l'objectif « rendre les bugs plus difficiles à introduire » et « centraliser ».

### 4.1 Helpers de chargement/constante LLVM (factorisation de motifs chaînés)

Comptages **hors tests** (✅, re-mesurés) dans `crates/axle_codegen/src` :

| Motif inkwell | Occurrences | Helper proposé | Emplacement |
|---------------|:-----------:|----------------|-------------|
| `build_load(` | 42 | `cg.load_ptr(ptr, label)` / `cg.load_int(ty, ptr, label)` | `ctx/llvm_helpers.rs` |
| `build_store(` | 38 | `cg.store(ptr, value)` | idem |
| `append_basic_block(` | 65 | `cg.new_block(name)` | idem |
| `position_at_end(` | 71 | (souvent jumelé) `cg.start_block(bb)` | idem |
| `into_int_value()` | 75 | `cg.as_int(value)` | idem |
| `opaque_ptr_type()` | 41 | *(helper déjà présent — généraliser l'usage)* | `ctx/llvm_helpers.rs:40` |
| `i32_type()` | 44 | — | — |
| `build_int_compare(` | 28 | `cg.icmp(pred, a, b, label)` | idem |
| `i32_type().const_int(id, false)` | 7 | **`cg.const_class_id(id)`** | idem |

Le helper `const_class_id` est particulièrement utile : le motif « id de classe en `i32` » est récurrent dans `exceptions/` (chargements `LL_TRY_VALUE_LOAD`/`LL_TRY_CLASS_LOAD`, comparaisons d'id) et sa centralisation fait du **format d'identifiant de classe** une décision unique (cohérent avec le Thème C).

**Discipline** : ces helpers rejoignent `ctx/llvm_helpers.rs` (où vivent déjà `opaque_ptr_type`, `undef_of`, `unit_placeholder`) — **pas** de nouveau module fourre-tout, on enrichit le porteur existant.

### 4.2 `build_call_checked` — supprimer l'avalement d'erreurs (Thème B)

```
// AVANT (4 sites) :
let _ = builder.build_call(f, args, "");                 // ☠ BuilderError jeté

// APRÈS :
cg.build_call_checked(f, args, label)?;                  // propage CodegenError

// EXCEPTION assumée et NOMMÉE (les 2 hints lifetime) :
cg.emit_lifetime_hint_best_effort(f, args);              // l'échec non-fatal est explicite
```

Responsabilité : un seul point convertit `BuilderError → CodegenError` (via le `From` existant `error/mod.rs:121`), et l'intention « best-effort » devient lisible au lieu d'être un `let _ =` ambigu.

### 4.3 Centralisation des chaînes hardcodées (consigne « errors.rs »)

- **Côté sema** : `SemanticError` est déjà bien structuré (constructeurs nommés type `drop_insertion_scope_imbalance`, `cleanup_local_type_missing`). À **poursuivre** : tout message littéral résiduel doit passer par un constructeur nommé, pas une `String` en ligne.
- **Côté codegen** : les **noms de symboles runtime** (`axle_has_exception`, `axle_native_throw`, intrinsics `llvm.lifetime.*`) sont des constantes implicites disséminées. Les regrouper dans un module `runtime_symbols.rs` (ou `errors.rs`/`symbols.rs`) — une seule source de vérité pour les noms ABI, ce qui réduit le risque de divergence nom-runtime (lié au Thème C).

### 4.4 Classes porteuses d'état (consigne « états dans le self, appels chaînés »)

Le `Walker` de `drop_insertion` est déjà une telle classe (état : `scopes`, `local_tys`, `array_drops`, `errors`, `fn_span`). La **nouvelle** passe `value_block_flatten` doit suivre le même patron :

```
struct ValueBlockFlattener<'a> {
    ids: &'a mut NodeIdAllocator,          // pour fresh_temp / fresh_id
    new_locals: Vec<HirLocal>,             // temporaires matérialisés
    prelude_stack: Vec<Vec<HirStmt>>,      // préludes par niveau (ordre d'éval)
}
// API chaînée :  flattener.flatten_block(&mut body).take_new_locals()
```

L'état (`prelude_stack`, `new_locals`) vit dans `self` ; l'appelant enchaîne sans threading manuel de paramètres — exactement le style demandé.

### 4.5 Unification déjà décrite (rappel)

`flush_scope_for_value_exit` (Partie 3.3) **est** le refactor de responsabilité majeur : il retire à `handle_stmt.rs` et à `mod.rs` la duplication de la règle de sortie-par-valeur et la place dans un détenteur unique. À implémenter **avec** la correction du Thème A, pas séparément.

### 4.6 Découpage de fichiers (consigne « fichiers pas trop longs »)

L'audit n'a **pas** trouvé de fichier excessivement long (max ≈ 630 lignes) ; le découpage thématique est déjà bon. **Aucun split n'est requis** pour l'existant. La seule addition de fichiers concerne la nouvelle passe :

```
crates/axle_sema/src/hir_passes/value_block_flatten/
├── mod.rs              // ValueBlockFlattener + entrée de passe
├── carrier.rs          // classify_value_carrier + hoist_value_block/branches/match
├── exit.rs             // flush_scope_for_value_exit + classify_value_exit  (déplacé depuis drop_insertion)
└── termination.rs      // classify_arm_termination
```

Nommage **thématique-action** (`value_block_flatten` = quoi + action), conforme à la consigne.

---

## 5. Plan de tests `.axle` à ajouter

> Contrainte de conception : rendre **observables** la fuite et le double-free, que la suite actuelle laisse silencieux. Le levier est un **destructeur qui incrémente un compteur global**, suivi d'une **assertion sur le compteur** — ainsi `fuite ⇒ compteur == 0 ⇒ échec`, `double-free ⇒ compteur == 2 ⇒ échec`, `correct ⇒ compteur == 1`. L'UAF se détecte par lecture de la valeur après retour (crash ou valeur corrompue).

### 5.1 `compile_pass/memory/tail_return_shared_uaf.axle` — cible **A1**

```ts
// Doit sortir 0 et imprimer 42. Avant fix : UAF (crash ou valeur != 42).
class Cell { n: i32; constructor(v: i32) { this.n = v; } }

fn make() : Shared<Cell> {
    let c = new shared Cell(42);
    c                                  // tail-expression : PAS de `return`
}

fn main() : i32 {
    let h = make();
    return h.n == 42 ? 0 : 1;          // lit après retour → révèle l'UAF
}
```

### 5.2 `compile_pass/memory/value_block_owning_leak.axle` — cible **A2 (fuite)**

```ts
// Le dtor incrémente un compteur ; on exige exactement 1 destruction.
class Cell {
    n: i32;
    constructor(v: i32) { this.n = v; }
    destructor() { g_drops = g_drops + 1; }
}
let g_drops: i32 = 0;

fn main() : i32 {
    let n = { let s = new shared Cell(7); s.n };   // bloc-valeur en initialiseur
    // fin de scope : s DOIT avoir été détruit exactement une fois
    return (n == 7 && g_drops == 1) ? 0 : 1;       // fuite ⇒ g_drops==0 ⇒ 1
}
```

### 5.3 `compile_pass/memory/value_block_alias_double_free.axle` — cible **A2 (double-free)** ⚠️

```ts
// Alias interne dans un bloc-valeur : 1 création, doit donner 1 destruction.
class Cell { n: i32; constructor(v: i32){ this.n = v; } destructor(){ g_drops = g_drops + 1; } }
let g_drops: i32 = 0;

fn main() : i32 {
    let outer = { let q = some_shared(); q };      // alias `let q = p` non incrémenté ?
    use(outer);
    return g_drops == 1 ? 0 : 1;                    // double-free ⇒ g_drops==2 ⇒ 1
}
```

### 5.4 `compile_pass/memory/match_arm_owning_block.axle` — cible **A2 via arm de `match`**

```ts
fn pick(k: i32) : i32 {
    return match k {
        0 => { let s = new shared Cell(1); s.n },  // owning dans le corps d'arm
        _ => { let s = new shared Cell(2); s.n },
    };
}
// + dtor-compteur : exiger g_drops == 1 par appel.
```

### 5.5 `compile_pass/memory/value_if_owning_branch.axle` — cible If/ternaire en position valeur

```ts
fn choose(b: bool) : i32 {
    let v = if b { let s = new shared Cell(10); s.n }
            else  { let s = new shared Cell(20); s.n };
    return v;                                       // chaque branche doit nettoyer son s
}
```

### 5.6 Tests de **non-régression** à conserver tels quels (🟢)

- `compile_pass/memory/shared_dtor_called.axle`, `shared_wrap_try_unwrap.axle`, `weak_upgrade_live.axle` — le chemin `return` POD et le drop de fin de scope restent corrects ; la correction ne doit pas les altérer.
- `compile_fail/ownership/*` — les programmes volontairement fautifs doivent **rester** `result.is_failed`. Comme `value_block_flatten` est placée à l'étage [2], donc **avant** l'`ownership::check` de l'étage [3], ce dernier s'exécute désormais sur la forme **aplatie**. ⚠️ **Vérifier** que l'aplatissement n'altère pas les diagnostics d'ownership : il faut garantir que le hissage **préserve les spans** et les relations de propriété, de sorte que les mêmes programmes échouent avec les mêmes diagnostics. Ces tests `compile_fail` sont précisément le garde-fou de cette propriété.

### 5.7 Tests **unitaires Rust** (au niveau passe, sans LLVM)

Indépendamment des `.axle`, ajouter des tests `#[cfg(test)]` sur `value_block_flatten` opérant sur du HIR construit à la main :

- `flatten_value_block_hoists_inner_statements` : un `Expr::Block` en init produit des stmts hissés + un temp.
- `flatten_is_idempotent` : `flatten(flatten(p)) == flatten(p)`.
- `flatten_preserves_evaluation_order` : effets de bord ordonnés (séquence de marqueurs).
- `terminating_match_arm_gets_no_yield_assignment` : un arm `=> return e` ne reçoit pas de `tmp = …`.
- `flush_alias_only_does_not_drop_returned_local` : régression directe de l'UAF A1 au niveau du helper unifié.

---

## 6. Synthèse priorisée

| Priorité | Thème | Statut | Action |
|:--------:|-------|--------|--------|
| **P0** | A — nettoyage des blocs-expressions | ✅ CONFIRMÉ (UAF + fuite) ; double-free ⚠️ | passe `value_block_flatten` + helper `flush_scope_for_value_exit` ; tests 5.1–5.5 |
| **P1** | A.6 — `licm` / `async_lowering` sur blocs-expr | ⚠️ À AUDITER | rejouer l'analyse de traversée ; l'aplatissement P0 neutralise probablement le risque |
| **P2** | C — identité d'exception cross-module | ⚠️ À VÉRIFIER (runtime) | garantir l'enregistrement des classes stdlib atteignables ou échec diagnostiqué |
| **P2** | D — portée de `defer` | ⚠️ À VÉRIFIER (spec) | confronter à la spec ; corriger seulement si divergence |
| **P3** | B — avalement d'erreurs builder | ✅ CONFIRMÉ (mineur) | `build_call_checked` + `emit_lifetime_hint_best_effort` |
| **P3** | 4.x — refactors (helpers, constantes) | — | factoriser les motifs inkwell ; centraliser symboles ABI |

**Ordre d'implémentation recommandé** : P0 d'abord (avec ses tests, qui doivent passer du rouge au vert), puis re-audit P1 sur la forme aplatie, puis P2/P3 indépendamment.

---

## Annexe — Ce qui est déjà excellent (calibrage honnête)

Pour qu'aucune « correction » ne dégrade l'existant, voici les forces vérifiées :

1. **Contrat « sema décide, codegen transcrit » respecté.** `block_expr` (codegen) n'émet aucun nettoyage propre : il transcrit fidèlement le HIR. Le bug A est donc **isolé dans sema**, ce qui rend la correction locale et sûre.
2. **`return_widening` est le bon modèle.** Il traite `body.result` **et** les `Return` (`return_widening.rs:45,57`). `drop_insertion` aurait dû suivre ce schéma symétrique — la cible (Partie 2) le lui apporte.
3. **Module exceptions soigné.** Ordre `finally_stack` correct (propagation d'un `return`/`throw` depuis le `finally`), `subclass_closure` transitif correct, dispatch multi-catch par union de fermetures. 🟢
4. **Hiérarchie d'erreurs Rust propre.** `CodegenError` + `From<BuilderError>` + helpers ; `SemanticError` à constructeurs nommés. Base saine pour les refactors B/4.3.
5. **Exhaustivité de routage volontaire.** `rewrite.rs:115` énumère explicitement les variants ré-émis verbatim « pour qu'un nouveau variant force une décision » — discipline que la Partie 3 reconduit (pas de `_` fourre-tout dans les `classify_*`).
6. **Découpage et conventions réels.** Fichiers ≤ ~630 lignes, ~30 watchdogs `check_*.sh` appliqués, panics de production quasi nuls. Le découpage existant **n'a pas besoin** d'être refait.

> En une phrase : la codebase est solide ; le seul défaut critique est une **asymétrie de portée de traversée** entre les passes qui *valident* la portée et celles qui la *nettoient*, et il se corrige proprement par une **normalisation** en amont plus l'**unification** d'un helper de sortie-par-valeur — sans aucune nouvelle fonctionnalité.
