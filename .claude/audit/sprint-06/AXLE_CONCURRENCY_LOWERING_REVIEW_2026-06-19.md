# Revue lowering concurrence — `codegen` (spawn / thunk / coro / await)

> **Date** : 19 juin 2026
> **Thématique** : correction du lowering `spawn` / coroutines / `await` et cycle de vie de la mémoire associée (struct d'args, handle ABI, frame).
> **Sévérité** : correction (sûreté mémoire cross-thread) — **haute**.
> **Risque de régression** : faible (durcissement + tests ; pas de réécriture du modèle).
> **Note** : aucun bug actif prouvé ; cartographie d'invariants + tests recommandés.

---

## 1. Architecture observée (soignée)

**Fichiers** : `concurrency/{spawn,spawn_args_layout,thunk,coro_create,await_op,raw_alloc}.rs`.

- **`spawn`** : `pack_args` matérialise une **struct heap** portant les arguments, passe son pointeur au runtime de threads ; un **thunk** `__axle_spawn_thunk_<n>` (`i64 (*mut u8)`) tourne sur le thread spawné, **unpack** les args, dispatch vers la cible (fn libre ou ctor), **free la struct**, widen le résultat en `i64` (ABI handle uniforme).
- **Invariant pack/unpack partagé** : `SpawnArgsLayout` est threadé des deux côtés → pack et unpack lisent les champs de la **même** struct, pas chacun d'un slice reconstruit. **Excellent** (rend l'accord structurel, pas conventionnel).
- **Le thunk contourne `declare_function`** délibérément (adressé par `FunctionValue`, jamais par `FunctionId` ⇒ ne shifte pas l'index gelé `mcg.functions`). Documenté.
- **Le thunk ne route pas par `emit_function_exit`** : `EmitState` (defer/cleanup/arena) appartient à la fonction **externe** contenant le `spawn`, pas au thunk. Documenté.

Ces trois invariants sont corrects et bien expliqués. Le rapport identifie ce qui les **menace**.

---

## 2. Invariant A — cycle de vie de la struct d'args

### Le fait

`pack_args` **alloue sur le heap** la struct d'args ; le **thunk la free** après unpack. Le contrat implicite : « la struct est libérée exactement une fois, par le thunk, après que le thread a démarré ».

### Risque précis

Que se passe-t-il si **le thread ne démarre jamais** ? Si `axle_thread_spawn` (ou équivalent) **échoue** (OOM thread, limite système atteinte) **après** que `pack_args` a alloué la struct mais **avant** que le thunk ne tourne :

- la struct heap **n'est jamais freée** ⇒ **leak**,
- ou pire, si le code de gestion d'erreur de spawn free la struct **et** que le thunk tourne quand même (course) ⇒ **double-free / use-after-free**.

C'est le point classique des modèles « alloue côté A, libère côté B » : le **chemin d'échec de la poignée de main** A→B doit décider qui possède la struct.

### Recommandation

1. **Vérifier le chemin d'échec de `spawn`** dans `spawn.rs` : si l'appel runtime de création de thread peut retourner une erreur (handle nul / code d'erreur), qui free la struct ? Le contrat doit être explicite : « si spawn échoue, le **site d'appel** free la struct (le thunk ne tournera pas) ; si spawn réussit, le **thunk** free (le site d'appel ne touche plus à la struct) ».
2. **Test** : simuler un échec de spawn (si le runtime expose un point d'injection) ⇒ vérifier free unique de la struct, pas de leak ni double-free.
3. Si le runtime **abort** sur échec de spawn (pas de retour d'erreur), documenter ce choix — le leak devient sans objet (process meurt), mais il faut l'écrire.

---

## 3. Invariant B — handle ABI & table de handles

### Le fait

Résultat widené en `i64` pour une **ABI handle uniforme** ; les docs mentionnent `NEXT_HANDLE` **overflow-checked** côté runtime.

### Risque

- **Réutilisation de handle** : si un handle `i64` est recyclé après libération d'une task, un `TaskIsAlive(old_handle)` pourrait répondre sur une **nouvelle** task ayant repris l'id (ABA). Vérifier que le runtime gère ce cas (génération/tag, ou non-réutilisation).
- **Widening du résultat en i64** : si la cible retourne un type < 64 bits **signé** négatif, le widening doit être `sext` (pas `zext`), sinon le récepteur du handle lit une valeur fausse. Confirmer le kind de widening dans le thunk.

### Recommandation

1. Tracer le widening du résultat dans `thunk.rs` (sext vs zext selon signedness du type retourné).
2. Test : task retournant un `i32` négatif ⇒ `await` récupère la valeur correcte (pas un grand positif).

---

## 4. Invariant C — frame de coroutine (cross-ref exceptions)

`coro_create` + frame async : déjà couvert sous l'angle teardown owned-string dans `AXLE_EXCEPTION_UNWIND_ASYNC_TEARDOWN_REVIEW` §4. Rappel des risques spécifiques concurrence :
- **état de la machine au point de suspension** : `await` doit sauvegarder/restaurer tous les locaux vivants à travers le point de suspension ; un local vivant **non** transporté sur la frame ⇒ valeur perdue / lecture de pile réutilisée.
- **double `await`** (`E0510`, `double_await::check`) protège contre attendre deux fois le même future — vérifier qu'il a un test `compile_fail` (il est dans la liste des **24 codes non couverts** ? — non, `E0510` n'y est pas, donc couvert ; bien).

### Recommandation

Test : `async fn` avec un local vivant **à travers** un `await` ⇒ vérifier qu'il survit (valeur correcte après reprise). C'est le test qui attrape un oubli de transport de local sur la frame.

---

## 5. Invariant D — le thunk ne doit pas émettre les cleanups de la fonction externe

### Le fait (positif, à verrouiller)

Le thunk **n'utilise pas** `emit_function_exit` pour ne pas émettre les `defer`/`synchronized`/arena de la fonction **externe**. Correct : ces cleanups appartiennent au contexte appelant, pas au thread spawné.

### Risque symétrique

L'inverse doit aussi tenir : si la **cible** du spawn (la fn/ctor exécutée dans le thunk) a **ses propres** defers/cleanups, ceux-là **doivent** s'exécuter (dans le thunk). Vérifier que le dispatch du thunk vers la cible passe bien par un chemin qui exécute les cleanups **de la cible** (probablement parce que la cible est une vraie fonction émise normalement, donc avec ses propres cleanups). À confirmer.

### Recommandation

Test : `spawn` d'une fonction qui crée un owned-string et le `defer free` ⇒ vérifier que le free s'exécute sur le thread spawné (pas de leak cross-thread).

---

## 6. Synthèse

| Invariant | Risque | Durcissement | Priorité |
|-----------|--------|--------------|----------|
| A — struct args (alloc site / free thunk) | leak ou double-free si spawn échoue | clarifier propriété sur échec + test | **haute** |
| B — handle ABI / widening i64 | valeur fausse (zext d'un négatif), ABA | sext correct + test négatif | moyenne |
| C — frame coro (locals vivants à travers await) | valeur perdue | test local-through-await | **haute** |
| D — cleanups de la cible dans le thunk | leak cross-thread | test defer dans fn spawnée | moyenne |

**Cœur** : A et C. Le modèle est bien conçu ; ces tests verrouillent les deux frontières où la mémoire change de thread (struct d'args, frame de coroutine), exactement la zone « aucune merde mémoire » du mandat.
