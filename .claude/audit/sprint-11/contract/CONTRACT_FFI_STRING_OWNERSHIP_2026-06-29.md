# Contrat sema↔codegen — Propriété des strings FFI

**Date:** 2026-06-29

**Lens:** CONTRACT for FFI STRING OWNERSHIP (double-free/leak hotspot). sema stampe quels locals possèdent un buffer alloué par FFI (`HirLocal::owns_ffi_string`) ; codegen lit le flag pour émettre `axle_string_free` à la sortie de scope. Audit de **complétude** (les formes d'aliasing/échappement non-`Local` — ternaire, `??`, match-valeur, re-binding `let u = t` — doivent retirer le flag) et de **drift** (codegen libère selon sa propre logique). Point faible confirmé : vérifier la reachability et le site de free exact. Mémoire-only, aucune édition, citations `fichier:ligne`, `(à confirmer)` quand non exécuté.

---

## Résumé

Le contrat repose sur **deux passes sema découplées** et **un site de free codegen** :

1. `returns_owned_string` (`crates/axle_sema/src/hir_analyses/returns_owned_string.rs`) — côté **producteur** : marque une fn `String` dont *tout* chemin de retour est un *owning producer* (concat / appel natif / appel à une fn déjà owning / littéral / lecture d'un local qui *holds owned*). Le caller peut free le résultat.
2. `ffi_string_ownership` (`crates/axle_sema/src/hir_analyses/ffi_string_ownership.rs`) — côté **consommateur** : marque `let s = <producer>()` via `owns_ffi_string`, puis **disqualifie** s'il est réassigné, retourné, échappe dans un lvalue longue-durée, est posé dans un agrégat, ou *moved* dans un paramètre `own`.
3. Codegen (`crates/axle_codegen/src/hir_codegen/ctx/cleanup_chain.rs:113` → `:82` `free_owned_ffi_slot`, appelé depuis `exit.rs:89` et `ctx/cleanup/unwind_chain.rs`) — émet `axle_string_free` pour **tous** les locals flaggés, à chaque sortie, **avant** le terminateur, donc **avant** que la valeur de retour (déjà matérialisée) ne soit rendue. Le free codegen est **inconditionnel** : il ne consulte aucune analyse d'aliasing de la valeur retournée — la seule protection est le flag posé/retiré par la passe sema.

**Le free codegen lit le flag tel quel ; la seule barrière contre le double-free sur le retour est le disqualifieur de `ffi_string_ownership`.** Or ce disqualifieur est **asymétrique** : sur les chemins d'échappement par *assignation/agrégat* il fait un **walk profond du sous-arbre** (`collect_candidate_reads`, ligne 123), mais sur les chemins de **retour / tail / re-binding `let`** il ne teste qu'un `HirExprKind::Local` **nu** (lignes 301-307, 311-317). Comme `HirExprKind` possède des variantes valeur `Ternary` / `Match` / `MatchType` / `NullCoalesce` / `Block` (`crates/axle_hir/src/expr/family.rs:104-108`), tout retour *enveloppant* un local flaggé, ou tout *alias* `let u = s; return u;`, échappe à la disqualification → **le buffer est libéré à la sortie ET rendu au caller = double-free / use-after-free**.

Verdict : **2 trous S1 (double-free/UAF) confirmés au niveau logique** (reachability `(à confirmer)` faute d'exécution), **1 trou de contrat S2** (absence de propagation d'alias, racine du S1), **2 dettes S3** (fuites en direction sûre + drift doc). La direction conservatrice de la passe (« droper le flag → fuite, jamais dangle ») est respectée pour les formes *couvertes*, mais les formes valeur non-`Local` la **contournent dans le mauvais sens** (flag conservé → double-free), ce qui est précisément l'accident que le commentaire d'en-tête prétend impossible (`ffi_string_ownership.rs:16-20`).

---

## Matrice de couverture

Forme produisant/aliasant une string FFI possédée → le flag `owns_ffi_string` est-il **retiré** quand il le faut ? → un `axle_string_free` est-il émis (et combien de fois au total, caller inclus) ?

| # | Forme (dans une fn user) | Candidat flaggé ? | Disqualifié quand il le faut ? | Free émis | Verdict |
|---|---|---|---|---|---|
| C1 | `let s = native_cwd();` jamais relu hors scope | oui | n/a (doit rester) | 1× scope-exit | ✅ correct (test `flags_owned_native_string`) |
| C2 | `let s = a + b;` (StringConcat) idem | oui (`produces_owned_string:253`) | n/a | 1× | ✅ |
| C3 | `let s = make_owned();` (`make_owned` `returns_owned_string`) | oui (`:256`) | n/a | 1× côté caller, retour disqualifié côté producteur | ✅ (transfert sain) |
| C4 | `s = ...;` réassignation | oui puis **retiré** | oui (`lvalue_write_target:323`) | 0 (fuite sûre) | ✅ S3-leak |
| C5 | `return s;` (Local nu) | oui puis **retiré** | oui (`visit_stmt` Return `:311-317`) | 0 ici, caller free | ✅ |
| C6 | tail de bloc `… ; s` (Local nu) | oui puis **retiré** | oui (`visit_block` `:301-307`) | 0 | ✅ |
| C7 | `obj.f = s` / `arr[i] = s` / `*p = s` | oui puis **retiré** | oui (`escapes_via_lvalue` + deep walk `:357-361`) | 0 | ✅ |
| C8 | `StructInit{f:s}` / `ArrayInit[s]` / `ArrayRepeat(s)` / `EnumCtor(s)` | oui puis **retiré** | oui (deep walk `:363-380`) | 0 | ✅ |
| C9 | `consume(own s)` (param `own`) | oui puis **retiré** | oui (`arg_is_moved:105`) | 0 (callee possède) | ✅ |
| C10 | `inspect(s)` (param borrowed) | oui (reste) | n/a (reste) | 1× scope-exit | ✅ (test `passed_to_borrowed_param_stays_flagged`) |
| **C11** | **`return cond ? s : other;`** (`Ternary`) | oui — **PAS retiré** | **NON** (Return teste `Local` nu seulement) | 1× scope-exit **+** caller free | 🔴 **S1 double-free/UAF** `(à confirmer)` |
| **C12** | **`return s ?? other;`** (`NullCoalesce`) | oui — **PAS retiré** | **NON** | idem C11 | 🔴 **S1** `(à confirmer)` |
| **C13** | **`return match x { _ => s };`** (`Match`/`MatchType`) | oui — **PAS retiré** | **NON** | idem C11 | 🔴 **S1** `(à confirmer)` |
| **C14** | **tail/return `{ …; s }`** (`Block` en valeur, tail enveloppé non-`Local`) | oui — **PAS retiré** si le tail du `Block`-expr n'est pas directement vu par `visit_block` du corps | **partiel** | possible double-free | 🟠 **S2** `(à confirmer)` |
| **C15** | **`let u = s; return u;`** (alias dans un local non-candidat) | `s` oui — **PAS retiré** ; `u` non-candidat | **NON** (`let u = s` n'est pas un arm d'échappement ; `return u` ne nomme pas `s`) | 1× sur `s` à l'exit **+** caller free de `u`(=buffer de `s`) | 🔴 **S1 double-free** `(à confirmer)` |
| C16 | `let s = cond ? native() : x;` (init ternaire) | **non** (`produces_owned_string` ne voit que Concat/Call/Local) | n/a | 0 | 🟡 S3-leak (sûr) |
| C17 | `let s = obj.toString();` (méthode native `String`) | **non** (`produces_owned_string:254` ne matche que `HirCallTarget::Function`) | n/a | 0 | 🟡 S3-leak (sûr) |
| C18 | `print(native_cwd());` (temporaire jamais lié) | **non** (jamais un `let`) | n/a | 0 | 🟡 S3-leak (sûr) |

Lecture : les lignes ✅ couvrent l'échappement par **assignation/agrégat/argument** via un walk profond. Les lignes 🔴 (C11-C15) exploitent l'**asymétrie** : retour/tail/re-binding ne testent qu'un `Local` **nu**, alors que le free codegen est inconditionnel sur le flag.

---

## Findings

### S1-1 — Double-free via alias-puis-retour `let u = s; return u;` (C15)

**Reachability `(à confirmer)`** — logiquement certain à la lecture du code ; pas de sample exécuté.

Chemin :
```
fn make() : String {        // returns_owned_string = true
    let t = native_cwd();   // t : candidat flaggé owns_ffi_string
    let u = t;              // u : init = Local(t) → PAS un produces_owned_string → u non-candidat
    return u;               // Return(Some(Local(u))) → u ∉ candidates → ne disqualifie PAS t
}
```

- Côté `ffi_string_ownership` : `collect_candidates` (`ffi_string_ownership.rs:204`) ne flagge `u` que si son init est `produces_owned_string` ; `Local(t)` ne l'est pas (`:252-262`) → seul `t` est candidat. Le `Disqualifier` (`:283-393`) ne disqualifie `t` que sur : write-target (`:323`), Return/tail `Local` nu (`:311-317`/`:301-307`), ou les arms Call/Assign/agrégat (`:345-382`). **Aucun** ne couvre « `t` lu dans l'init d'un `let u = t` » ni « `u` (alias de `t`) retourné ». Donc `t.owns_ffi_string = true` survit.
- Côté codegen : à la sortie de `make`, `emit_owned_ffi_string_frees` (`cleanup_chain.rs:113`→`:82`) libère le buffer de `t` **avant** le terminateur (`exit.rs:89` précède la matérialisation du retour ; l'agent de recherche confirme « the return value itself is not freed … the cleanup chain runs before the function terminator »). `make` retourne `u`, qui est **le même pointeur** que `t`, désormais dangling.
- Côté caller : `let s = make();` est flaggé (car `make.returns_owned_string == true`, `ffi_string_ownership.rs:158-161`) → `s` est re-libéré à la sortie du caller. **Double-free** (et UAF si `u`/`s` est lu entre-temps).

Aggravant : ce schéma est **exactement** celui que `returns_owned_string` supporte délibérément via `holds_owned_locals` (`returns_owned_string.rs:131`, `is_owning_producer` → `HirExprKind::Local(id) => holds_owned.contains(id)` `:207`) et son test `test_returns_owned_classifies_producers_and_propagates` cas 2 (`let t = concat; return t`). Les deux passes **se contredisent** : l'une déclare le retour aliasé « owning » (donc le caller free), l'autre **omet** de retirer le flag du local source (donc le producteur free aussi).

**Fix proposé (mémoire-only, non appliqué)** : dans `disqualified_locals`, traiter toute **lecture d'un candidat dans l'init d'un autre `VariableDecl`** comme un échappement (droper le flag → fuite sûre), OU propager la candidature à l'alias. Le plus simple et cohérent avec C7/C8 : faire passer l'init de `let u = …` par `collect_candidate_reads` quand on ne peut pas prouver que l'alias ne s'échappe pas.

### S1-2 — UAF/double-free via retour enveloppé `return cond ? s : … ;` (C11-C13)

**Reachability `(à confirmer)`** — dépend de la forme HIR exacte d'un ternaire/`??`/match en position retour ; les variantes existent (`expr/family.rs:104-108` : `Ternary`, `Match`, `MatchType`, `NullCoalesce`, `Block`).

`disqualified_locals` ne disqualifie sur `Return(Some(e))` que si `e.kind` est **directement** `HirExprKind::Local(LocalId(id))` (`ffi_string_ownership.rs:311-317`) ; idem pour le tail de bloc (`:301-307`). Un `Ternary` / `NullCoalesce` / `Match` enveloppant un `Local(candidat)` n'est pas un `Local` → **non disqualifié**. Codegen matérialise la valeur (le pointeur de `s`), puis `emit_owned_ffi_string_frees` libère `s`, puis rend le pointeur dangling → caller UAF/double-free (même mécanique que S1-1).

**Smoking gun (asymétrie interne)** : la *même* passe fait pourtant un walk profond pour l'échappement par assignation/agrégat (`collect_candidate_reads`, appelé `:358,:361,:365,:369,:374,:378`). Le retour aurait dû utiliser la même mécanique. La correction est mécanique : remplacer le test `Local`-nu de `visit_stmt`/`visit_block` par `collect_candidate_reads(e, …)` sur l'expression retournée / le tail.

### S2-1 — Trou de contrat : aucune propagation d'alias (`escapes_via_lvalue(Local) == false`)

`escapes_via_lvalue` (`ffi_string_ownership.rs:269-278`) classe un store **vers un `Local`** comme non-échappant, justifié (`:267-268`, `:328-335`) par « ce local n'est jamais lui-même un candidat, donc aucun second free n'est émis pour lui ». La justification est **incomplète** : elle prouve l'absence de *second free direct sur l'alias*, mais ignore que **l'alias peut à son tour s'échapper** (retour, store dans un champ, passage en argument) en emportant le buffer hors du scope pendant que la source reste flaggée. C'est la racine commune de S1-1 (alias par `let`) et d'un store `t = s; return t;` (alias par `Assign(Local)`). La passe ne maintient aucun graphe d'alias ; elle suppose une équivalence « free unique à l'exit, donc plus aucune utilisation » qui casse dès que l'alias franchit la frontière du scope.

### S3-1 — Fuites en direction sûre (formes non reconnues comme producteurs) (C16-C18)

`produces_owned_string` (`ffi_string_ownership.rs:247-262`) ne reconnaît que `StringConcat`, `Call(HirCallTarget::Function)` natif/owning. Ne sont **pas** flaggés (donc jamais libérés → fuite, mais memory-safe) :
- init ternaire/`??`/match : `let s = c ? native() : x;` (C16) ;
- **appel de méthode native renvoyant `String`** : `HirCallTarget::Method{…}` n'est pas matché (`:254` ne couvre que `Function`) — pertinent car la stdlib expose des méthodes `String` natives (C17) ;
- temporaires non liés : `print(native_cwd())` (C18).
Direction conservatrice respectée (fuite, pas dangle), mais ce sont des trous réels de récupération mémoire à documenter/combler.

### S3-2 — Drift doc (CONV-035)

`.claude/docs/memory/README.md:43` : « strings returned from a `#[axle_native]` shim flagged `owns_ffi_string` are released by `axle_string_free` at scope exit and at every loop-exit edge ». La passe couvre **aussi** `StringConcat` et les fns user `returns_owned_string` (`ffi_string_ownership.rs:153-161,:253`), non mentionnés. La doc sous-décrit le périmètre stampé → à resynchroniser dans le même commit que tout correctif.

---

## Canaux de drift

1. **Free codegen inconditionnel vs. disqualifieur partiel** — `free_owned_ffi_slot` (`cleanup_chain.rs:82`) libère tout local flaggé sans rejouer aucune analyse d'aliasing de la valeur retournée ; il **fait confiance** au flag. Toute incomplétude du disqualifieur sema devient directement un double-free runtime. (C'est conforme à CONV-001 « codegen lit le fait », mais le « fait » est sous-spécifié.)

2. **Deux passes, deux notions d'« owning return » divergentes** — `returns_owned_string` traite `return <Local qui holds_owned>` et la propagation call-graph comme owning ; `ffi_string_ownership` ne retire le flag que sur `Local` **nu**. Le producteur dit « le caller free » alors que la source interne reste flaggée → double comptabilité. Les deux devraient partager la **même** définition d'« échappement par valeur retournée ».

3. **Asymétrie deep-walk / shallow-match au sein d'une même passe** — `collect_candidate_reads` (profond) sur assign/agrégat ; test `Local`-nu (superficiel) sur return/tail/let-init. Aucun garde-fou mécanique ne signale l'incohérence (pas de watchdog dédié ; `check_no_unwrap`/`check_no_panic_family` ne couvrent pas la sémantique d'ownership). Risque de régression silencieuse à chaque nouvelle variante `HirExprKind` valeur.

4. **Pas de réutilisation de la taxonomie `ExprFamily`** — `expr/family.rs` fournit `ExprFamily::ControlFlow` (Ternary/Match/NullCoalesce/Block) et `Place` (Local/Field/Index…). Le disqualifieur ré-énumère des variantes à la main au lieu de router via la famille/projection (`super::project`), ce qui aurait forcé la prise en compte des formes ControlFlow.

5. **Reachability non verrouillée par le corpus** — aucun sample `tests/samples/**` ni invariant ne cible l'ownership FFI-string (`grep` négatif). Les seuls tests sont unitaires dans les deux passes et exercent uniquement les formes nues/couvertes. Les cas C11-C15 ne sont gardés par rien → un correctif sans sample resterait non protégé (CONV-034).

---

## Synthèse priorisée

| Prio | ID | Sévérité | Lieu | Essence | Direction de correctif |
|---|---|---|---|---|---|
| 1 | S1-1 | 🔴 double-free | `ffi_string_ownership.rs:204-262,283-393` ↔ `returns_owned_string.rs:131-210` | `let u = s; return u;` : source flaggée non retirée + caller free → 2 free | Router l'init de `VariableDecl` lisant un candidat par `collect_candidate_reads` (droper = fuite sûre) ou propager l'alias |
| 2 | S1-2 | 🔴 UAF/double-free | `ffi_string_ownership.rs:301-317` | `return`/tail enveloppé (`Ternary`/`Match`/`NullCoalesce`/`Block`) non disqualifié vs free inconditionnel | Remplacer le test `Local`-nu par `collect_candidate_reads` sur l'expr retournée et le tail |
| 3 | S2-1 | 🟠 trou de contrat | `ffi_string_ownership.rs:269-278,328-335` | `escapes_via_lvalue(Local)=false` ignore l'échappement *différé* de l'alias | Modéliser la propagation d'alias, ou disqualifier toute source aliasée dans un local |
| 4 | S3-1 | 🟡 fuite | `ffi_string_ownership.rs:247-262` | méthode native `String`, init ternaire, temporaires non liés non flaggés | Étendre `produces_owned_string` (au moins `HirCallTarget::Method` natif) ; tracer les temporaires |
| 5 | S3-2 | 🟡 doc | `.claude/docs/memory/README.md:43` | périmètre stampé sous-décrit (omet Concat + fns user owning) | Resync doc avec la passe (CONV-035) |

Avant tout correctif : ajouter un sample compile-and-run reproduisant C11 et C15 (un `#[axle_native]` `String` shim → `return cond ? s : "x"` et `let u = s; return u;`) pour transformer ces `(à confirmer)` en verts/rouges mesurés, et verrouiller la non-régression (CONV-034). Le corpus `cargo test -p axle_cli --test integration` rendrait un double-free visible comme `exit None`/SIGSEGV.

**Note de cohérence** : la passe est par ailleurs solide sur les formes qu'elle couvre (C1-C10), avec une direction conservatrice explicite et des tests unitaires alignés ; le défaut est strictement la **non-application du walk profond aux chemins de valeur retournée / re-binding**, là où le free codegen reste inconditionnel.
