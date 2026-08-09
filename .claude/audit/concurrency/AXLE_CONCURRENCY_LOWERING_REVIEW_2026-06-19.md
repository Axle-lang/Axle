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

## 1. Qui possède la struct d'arguments quand le spawn échoue

Le contrat implicite est « allouée par le site d'appel, libérée par le thunk, une
fois ». Il ne dit rien du cas où **le thread ne démarre jamais** — création de thread
refusée par l'OS après que `pack_args` a alloué. Deux issues, opposées : personne ne
libère (fuite), ou le chemin d'erreur libère pendant que le thunk tourne quand même
(double-free / use-after-free).

C'est le point classique des modèles « alloue en A, libère en B » : la poignée de main
doit nommer le propriétaire **sur le chemin d'échec**, pas seulement sur le chemin
nominal. Trois réponses acceptables, mais il en faut une, écrite : le site d'appel
libère si le spawn échoue ; ou le runtime avorte le process sur échec (auquel cas la
fuite est sans objet — mais il faut le dire) ; ou le handle porte la propriété.

Cas voisin déjà inscrit au ledger vivant : `spawn new Class()` dont le ctor throw fuit
le `self_ptr` malloc'é (`roadmap/README.md`, thunk F-01).

## 2. Le widening du résultat en `i64`

Le résultat de la cible est widené vers l'ABI handle uniforme `i64`
(`widen_value_to_i64`). Pour un type retourné signé plus étroit, le widening doit être
un `sext` : un `zext` transformerait un `i32` négatif en grand positif, et le
récepteur du handle lirait une valeur fausse — sans crash, donc sans signal. Le test
qui tranche tient en une ligne : une task qui retourne un entier négatif, dont
l'`await` doit rendre exactement cette valeur.

Le sujet est le même que celui du rapport casts (`sext` vs `zext` gouverné par un fait
de flot) ; ici la valeur traverse en plus une frontière de thread.

## 3. Les cleanups de la cible doivent tourner dans le thunk

Le thunk n'émet pas les cleanups de la fonction **externe** — correct. La symétrie doit
tenir : ceux de la **cible** (une fn spawnée qui a ses propres `defer`, ses
owned-strings) doivent s'exécuter, sur le thread spawné. C'est probablement acquis —
la cible est une fonction émise normalement, avec sa propre sortie — mais rien ne
l'observe. Un `spawn` d'une fonction qui crée un owned-string et le libère en `defer`,
avec un compteur de drop, ferme la question dans un sens ou dans l'autre.
