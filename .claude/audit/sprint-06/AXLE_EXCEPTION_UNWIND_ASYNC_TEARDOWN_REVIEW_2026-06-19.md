# Revue exceptions / unwind / teardown async — `codegen` + `sema`

> **Date** : 19 juin 2026
> **Thématique** : correction du modèle d'exceptions par *polling* et des chemins de nettoyage sur throw / annulation de coroutine.
> **Sévérité** : correction (sûreté mémoire sur chemin d'erreur) — **haute**.
> **Risque de régression des corrections** : faible (durcissement + tests ; aucune réécriture du modèle).
> **Note** : aucun bug actif prouvé — ce rapport **cartographie les invariants load-bearing** du modèle et propose leur vérification ciblée.

---

## 1. Le modèle : polling, pas `invoke`/`landingpad`

**Fichiers** : `codegen/hir_codegen/exceptions/{dispatch,post_call_check,throw,try_catch,unwind,try_layout}.rs`.

Mécanique (documentée dans le code) :
1. `throw` écrit `(ptr, class_id)` dans des thread-locals runtime + lève le flag `axle_has_exception`.
2. **Après chaque appel de fonction utilisateur**, `emit_post_call_unwind_check` insère un poll `axle_has_exception()`.
3. Sur hit : soit on route vers le `dispatch_bb` du try-scope courant (compare `class_id` à la *subclass closure* stampée par sema), soit on lance `emit_unwind_propagation` (cleanups + `return undef`), et le **caller** repollera frame par frame.
4. Pour `main` : `axle_unhandled_exception()` + `unreachable` (exit 1).

C'est un choix **délibéré** (pas de tables d'unwind, hot-path = un load + branche froide). La correction repose sur **trois invariants** ci-dessous.

---

## 2. Invariant A — « tout appel pouvant throw est suivi d'un poll »

### Dépendance

Le poll est **omis** quand l'appelé est prouvé `nounwind` (analyse `may_throw` de sema → attribut LLVM). Donc :

> Si `may_throw` produit un **faux négatif** (déclare une fonction non-throwing alors qu'elle peut throw), codegen **n'insère pas** le poll après son appel ⇒ une exception levée par cette fonction **n'est jamais récupérée** par le caller ⇒ propagation silencieusement perdue (comportement faux : le `catch` ne s'exécute pas, ou le process ne sort pas).

C'est l'invariant le plus critique : la **sûreté du modèle d'exceptions est couplée à la correction (côté conservateur) de `may_throw`**.

### Risque précis

`may_throw` est un point fixe. Les pièges classiques d'un tel fixpoint :
- **appels indirects / dispatch d'interface** : si `may_throw` ne propage pas le « peut throw » à travers un appel virtuel/interface, faux négatif.
- **fonctions natives / FFI** : une `native fn` qui throw (ex. allocation OOM → `IllegalStateException`) doit être marquée throwing. Le pipeline documente que `axle_arena_allocate` etc. *raise*. Vérifier que `may_throw` les classe throwing.
- **constructeurs / destructeurs synthétiques** : `synth_dtor` crée des dtors ; s'ils peuvent throw (free d'un champ qui throw) et que `may_throw` tourne avant/après leur création de façon incohérente, faux négatif.

### Recommandation

1. **`may_throw` doit être conservateur par défaut** : toute cible *inconnue* ou *indirecte* (interface dispatch, FFI sans annotation, fonction non encore analysée dans le fixpoint) → `may_throw = true`. Vérifier que c'est le cas (lecture ciblée de `may_throw::compute`).
2. **Test de non-régression** : un fixture `.axle` où une fonction throw est appelée *à travers* un dispatch d'interface, avec un `catch` attendu qui s'exécute → vérifie le poll est bien inséré. Idem pour un throw depuis une `native fn` (OOM simulé).
3. **Assertion de débogage** : en `#[cfg(debug)]`, à l'émission, si un appel est suivi *sans* poll alors que l'appelé n'a pas l'attribut `nounwind`, paniquer localement. Transforme un faux-négatif `may_throw` en crash de dev plutôt qu'en throw perdu en prod.

---

## 3. Invariant B — « les cleanups mémoire sont sur le chemin d'unwind »

### Dépendance

`emit_unwind_propagation` exécute « la chaîne de cleanup » (`unwind_chain`) avant `emit_unwind_terminator`. Pour que ce soit correct, **tout** cleanup vivant à l'instant du throw doit être sur cette chaîne :
- mutex `synchronized` (unlock),
- `defer` enregistrés,
- frees owned-string (`owned_ffi_strings`),
- `RefcountDec` / `DropArray` / etc. des bindings en scope.

Le `drop_insertion` (sema) stampe d'ailleurs « per-call-site unwind cleanups » (`call_site_unwind_cleanups`) — codegen les rejoue sur le chemin d'unwind.

### Risque précis

Le couplage `drop_insertion` (sema) ↔ `unwind_chain` (codegen) est **par-call-site** : pour chaque appel, sema calcule l'ensemble des cleanups à émettre si cet appel throw. Si cet ensemble est **incomplet** (un binding owned créé *après* l'appel précédent mais *avant* celui-ci n'est pas inclus), alors un throw à ce point **fuit** ce binding. Inversement, un cleanup compté **deux fois** sur deux chemins d'unwind imbriqués ⇒ **double-free**.

### Recommandation

1. **Test de leak-on-throw** : fixture où un binding owned (string / array / Shared) est vivant, suivi d'un appel qui throw, avec `catch` ⇒ vérifier (snapshot HIR ou compteur de cleanups codegen) qu'**exactement un** cleanup de ce binding est émis sur le chemin d'unwind.
2. **Test de double-cleanup** : try imbriqués + throw routé vers le try externe ⇒ vérifier que les cleanups du try interne abandonné sont émis **une fois** (les snapshots `cleanup_depth`/`finally_depth` de `TryScope` sont précisément là pour ça — les tester end-to-end).
3. **Réutiliser l'assertion d'unicité-free** du rapport 05 §3 : elle attrape aussi les doubles cleanups d'unwind.

---

## 4. Invariant C — « la coroutine libère ses champs owned-string à la fin/annulation »

### Dépendance

`async_lowering` (sema) réécrit un `async fn` en machine à états ; les locaux flaggés `owns_ffi_string` deviennent des **champs de frame** que la coroutine doit libérer sur **teardown** (complétion **et** annulation). Le commentaire de `frame.rs` : « the coroutine must free these on teardown ». Et `ffi_string_ownership` **doit** tourner **avant** `async_lowering` (sinon le matcher `let x = <native call>` ne voit plus le shape, cf. rapport 01) pour stamper `owns_ffi_string` à temps.

### Risque précis

Deux chemins de teardown : **complétion normale** et **annulation** (task tuée / future droppée). Un leak classique : libérer les champs sur complétion mais **pas** sur annulation (ou inversement, double-free si les deux chemins libèrent sans coordination). De plus, si une coroutine est annulée **au milieu** (certains champs owned-string pas encore initialisés), le teardown doit ne libérer que les champs **actifs** selon l'état courant de la machine — un free d'un champ non-initialisé = crash.

### Recommandation

1. **Test de leak async** : `async fn` qui crée un owned-string, `await`, retourne ⇒ vérifier le free du champ à la complétion.
2. **Test d'annulation** : `async fn` créant un owned-string, annulée avant complétion ⇒ vérifier free sur le chemin d'annulation, **et** absence de free pour un champ owned-string déclaré *après* le point d'annulation (non encore initialisé).
3. **Vérifier l'ordre de phase** (rapport 01) : `ffi_string_ownership` **avant** `async_lowering` est un invariant dont la violation = leak de **tous** les owned-string async. Ajouter un `debug_assert` que `analyses_run.ffi_string_ownership == true` à l'entrée d'`async_lowering::run`.

---

## 5. Détails de robustesse observés (positifs à préserver)

- `emit_post_call_unwind_check` **skippe** le poll si le bloc courant est déjà terminé (tail-call wrappé) — bon, évite du code mort.
- `emit_unwind_terminator` distingue `main` (`unhandled_exception` + `unreachable`) du reste (`return undef`) — comportement utilisateur correct préservé.
- `rethrow_exception` route vers un try-scope externe si dispo, sinon abort runtime — pas de throw silencieusement avalé.

Ces trois points montrent que le modèle est soigné ; le rapport vise à **verrouiller par des tests** ce qui est aujourd'hui garanti par la seule discipline.

---

## 6. Synthèse

| Invariant | Dépend de | Si violé | Durcissement |
|-----------|-----------|----------|--------------|
| A — poll après tout appel throwing | `may_throw` conservateur | throw perdu (catch muet) | may_throw conservateur sur indirect/FFI + test interface-throw + assert debug |
| B — cleanups sur chemin d'unwind | `drop_insertion` call-site | leak / double-free on throw | test leak-on-throw + test try imbriqué + assert unicité-free (R05§3) |
| C — teardown async libère owned-string | `ffi_string_ownership` avant async | leak / free de champ non-init | test complétion + annulation + assert ordre de phase |

**Priorité** : A (faux-négatif `may_throw` = throw silencieusement perdu, le plus insidieux) → B → C. Aucune action ne modifie le modèle ; toutes le **verrouillent**.
