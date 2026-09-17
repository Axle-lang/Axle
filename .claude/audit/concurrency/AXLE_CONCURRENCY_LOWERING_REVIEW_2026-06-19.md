# Revue lowering concurrence — `codegen` (spawn / thunk / coro / await)

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction (sûreté mémoire cross-thread) — haute.
> Aucun bug actif n'était prouvé : cartographie d'invariants et des tests qui les
> tiennent.

Le modèle est inchangé et sain : `pack_args` matérialise une struct heap d'arguments,
le thunk l'unpack et la libère, `SpawnArgsLayout` est threadé des deux côtés — donc
pack et unpack lisent la **même** description, un accord structurel et non
conventionnel. Le thunk contourne délibérément `declare_function` (il ne doit pas
décaler l'index gelé) et `emit_function_exit` (les defer/arena appartiennent à la
fonction externe, pas au thread spawné) ; les deux sont documentés au bon endroit.

L'invariant « un local vivant à travers un `await` survit » a désormais son corpus
(`async_fn_multi_await`, `async_string_concat_multi_suspension`,
`async_autovec_loop_in_frame`, `async_owned_string_teardown`) : un oubli de transport
sur la frame rougirait à l'exécution.

---


## 2. Aucun échantillon ne fait revenir un entier négatif d'une tâche

La double projection du widening est fermée : une seule dérivation
(`concurrency/abi64_map.rs::abi64_encoding_of`) alimente la paire
`widen_to_abi64` / `narrow_from_abi64` du kernel, et la loi de réciprocité est
testée avec un témoin `i8` négatif et un `i64` négatif pleine largeur — un
passage du bras signé au `zext` casse ce test.

Ce qui reste est la moitié corpus : aucun échantillon de
`tests/samples/compile_pass/concurrency/` ne fait renvoyer un entier **négatif**
par une tâche `spawn`ée pour vérifier que l'`await` rend exactement lui.


## 3. Les cleanups de la cible doivent tourner dans le thunk

Le thunk n'émet pas les cleanups de la fonction **externe** — correct. La symétrie doit
tenir : ceux de la **cible** (une fn spawnée qui a ses propres `defer`, ses
owned-strings) doivent s'exécuter, sur le thread spawné. C'est probablement acquis —
la cible est une fonction émise normalement, avec sa propre sortie — mais rien ne
l'observe. Un `spawn` d'une fonction qui crée un owned-string et le libère en `defer`,
avec un compteur de drop, ferme la question dans un sens ou dans l'autre.
