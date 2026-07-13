# Codegen bugs — Injection du hash-seed (HashDoS)

**Date:** 2026-07-13

**Lens:** Le mécanisme d'injection de la clé de hachage résistante au HashDoS :
`emit_hash_seed_init` dans le prologue de `main`, les deux globales
`@axle_hash_seed_lo/_hi`, l'absence d'init statique pré-main (CONV
`check_hash_seed_before_use`), et la sûreté de leur lecture (ordre, concurrence,
non-recouvrabilité de la clé). Consolidation seule — aucun code modifié.
`file:line` réels ; incertitudes **(à confirmer)**.

Périmètre lu en entier :
- `crates/axle_codegen/src/hir_codegen/builtins/hash.rs`
- `crates/axle_codegen/src/hir_codegen/functions/emit_body.rs:119-127`
- `tools/check_hash_seed_before_use.sh`

Complément de la fiche `CODEGEN_GLOBAL_INIT` (qui couvrait l'ordre global du
prologue) : ici l'objet est **spécifiquement** la clé de hachage et sa sûreté
cryptographique/concurrente.

---

## Résumé

Le schéma est **correct et bien pensé**. La clé 128-bit `(k0, k1)` vit dans deux
globales module-local `internal`, zéro-initialisées (`hash_seed_global`,
`hash.rs:113-122`), et est remplie **une fois** au sommet du prologue de `main`
par `emit_hash_seed_init` (`hash.rs:146-160`) via **deux tirages indépendants**
de `__axle_stdlib_random_nextI64` (xoshiro256** seedé par `getrandom`). Le
double tirage est essentiel : `k0` sert de pré-XOR à l'entrée de SplitMix64,
`k1` de post-XOR à la sortie (`inline_mix_i64`, `hash.rs:178-211`). Comme
SplitMix64 est une bijection publique, une sortie observée sans `k1` fuirait
`k0` ; le masquage final par un `k1` **tiré séparément** (deux `call` distincts,
`hash.rs:153-158`) bloque l'inversion. Correct.

L'invariant d'ordre est gelé mécaniquement par `check_hash_seed_before_use.sh` :
(1) `emit_hash_seed_init` doit rester invoqué depuis `emit_body.rs`, (2) aucun
`llvm.global_ctors` / initialiseur statique ne doit être émis (il tournerait
AVANT le prologue de `main` et hasherait contre clé=0). Les deux checks sont
présents et actifs.

La lecture est propre : `load_hash_key` (`hash.rs:125-140`) charge les deux
globales via le `FnBuilder` gardé, `expect_int` (`hash.rs:174-176`) refuse toute
valeur non-`i64` en `IrError` typée plutôt qu'en panic, et les clés `f64`/`f32`
sont rejetées à la compilation (`hash.rs:106`, `msg::hash_key_unsupported_ty`).

Défauts : des **hypothèses d'ordre runtime** correctes mais non verrouillées
au-delà du grep (spawn de threads ; init du sous-système random ; existence de
`main`). Aucun **S1/S2** — mais les items ici touchent la **sûreté** (HashDoS),
pas seulement la robustesse, donc à traiter sérieusement.

Comptes : **0 S1**, **0 S2**, **3 S3**, **1 S4**.

---

## Findings

### [S3-001] hash.rs:113-122,157 — globales seed **non-atomiques** lues potentiellement depuis un thread `spawn`é : sûr aujourd'hui, mais repose sur « écrit une fois avant tout spawn »
**Problème.** `@axle_hash_seed_lo/_hi` sont des `internal global i64` ordinaires
(pas `atomic`, pas `thread_local`). `emit_hash_seed_init` fait un `store` simple
(`hash.rs:157`). Un thread créé par `spawn` qui appelle `hash_key` lit ces
globales avec un `load` simple (`hash.rs:129-138`).

**Pourquoi ça compte.** La sûreté repose sur un happens-before : le `store` du
prologue de `main` précède **toute** création de thread (le prologue tourne
avant la première instruction du corps de `main`, donc avant tout `spawn`), et
après ça les globales sont **lues seulement**. Un partage read-only avec
happens-before via la création de thread n'est pas une data race — donc sain.
**Mais** cette sûreté n'est garantie que tant que : (a) aucune ré-écriture du
seed n'existe (une seule écriture, dans main), (b) aucun `spawn` ne peut
survenir avant le prologue. Rien ne le vérifie hors du raisonnement — un futur
« re-seed » hook (déjà évoqué par le watchdog) casserait (a) et introduirait une
écriture concurrente non-atomique. **(à confirmer)** qu'aucun chemin runtime ne
ré-écrit les globales seed.

**Correction.** Documenter l'invariant de concurrence dans le `//!` de `hash.rs`
(écrit-une-fois-avant-tout-spawn ⇒ lecture read-only sûre). Si un re-seed est un
jour ajouté, passer les globales en accès atomique relaxed OU en `thread_local`
avec re-tirage par thread.

**Réf.** `hash.rs:113-122,129-138,157`.

---

### [S3-002] hash.rs:146-160 — `emit_hash_seed_init` dépend de l'init du sous-système random ; si `nextI64` requiert un état seedé, l'ordre d'init random ↔ prologue n'est pas gardé
**Problème.** Le prologue tire `__axle_stdlib_random_nextI64` deux fois pour
remplir le seed (`hash.rs:151-158`). Cela suppose que le générateur xoshiro256**
est déjà utilisable au moment de ce premier tirage — soit qu'il se seed
lui-même paresseusement depuis `getrandom` au premier appel, soit qu'un init
runtime a déjà tourné.

**Pourquoi ça compte.** Si `nextI64` dépend d'un état global random initialisé
par un mécanisme **séparé** (et non lazy-on-first-call), et que cet init ne
tourne pas avant le prologue de `main`, les deux premiers tirages renverraient
un état non-seedé (potentiellement zéro ou constant) → seed prévisible →
HashDoS malgré tout le dispositif. Le watchdog `check_hash_seed_before_use.sh`
gèle l'absence d'`llvm.global_ctors` **côté codegen**, mais ne dit rien de la
manière dont le runtime Rust seed son xoshiro. **(à confirmer)** que
`axle_stdlib::…::nextI64` seed son PRNG paresseusement (lazy/`Once`) au premier
appel, sans dépendre d'un init pré-main.

**Correction.** Vérifier côté `axle_stdlib`/`axle_runtime` que `nextI64` fait un
lazy-seed idempotent (`OnceLock`/`getrandom` au premier appel). Sinon, garantir
que l'init random est émis/appelé avant `emit_hash_seed_init` dans le prologue.

**Réf.** `hash.rs:151-158` ; dépendance runtime `nextI64` (hors codegen).

---

### [S3-003] hash.rs:113-122 vs emit_body.rs:125 — le global seed est **créé et lu** paresseusement à chaque site `hash_key`, mais **écrit** seulement si `uses_hash_key ⇒ main émis` ; le lien n'est pas structurel
**Problème.** `hash_seed_global` est get-or-create : n'importe quel
`inline_mix_i64`/`call_hash_string` crée le global (zéro-init) et le lit
(`hash.rs:129-138`). L'**écriture** de la vraie valeur n'a lieu que dans le
prologue de `main`, gardée par `emit_body.rs:125` (`if hir.uses_hash_key`) et
`emit_body.rs:99` (`if f.name == MAIN`).

**Pourquoi ça compte.** Deux gardes doivent coïncider pour que le seed soit
réellement écrit : `uses_hash_key == true` **et** une fonction `main` existe et
est émise. Si un `hash_key` est atteignable mais que (i) le flag `uses_hash_key`
est un faux-négatif (drift sema/codegen, cf. `CODEGEN_GLOBAL_INIT` S3-002), ou
(ii) l'unité n'a pas de `main` (cf. `CODEGEN_GLOBAL_INIT` S3-001), alors le
global reste à **zéro** et `hash_key` hashe contre clé=0 — HashDoS silencieux,
aucun diagnostic. Le watchdog vérifie que l'**appel** à `emit_hash_seed_init`
existe dans `emit_body.rs`, pas qu'il est **atteint** pour tout programme qui
utilise `hash_key`.

**Correction.** Un test end-to-end : compiler un programme qui utilise
`hash_key`, dumper l'IR, et asserter que le prologue de `main` contient bien les
deux `store @axle_hash_seed_*` (pas seulement leur déclaration). Verrouille le
lien « site hash_key ⇒ seed effectivement écrit ».

**Réf.** `hash.rs:113-122,129-138` ; gardes `emit_body.rs:99,125`.

---

### [S4-001] hash.rs:97-105 — clé user-class via `ptrtoint` : identité de pointeur comme base de hachage, dépendante de l'allocation
**Problème.** Aucun (choix documenté). Une instance de classe user est hachée
par `ptrtoint` de son handle (`hash.rs:97-104`), puis passée dans le même
mélange SplitMix64 keyé. Sémantique = `hashCode` d'identité (deux `new T(...)`
distincts → hachages distincts même à champs égaux).

**Pourquoi ça compte.** Correct et documenté (`hash.rs:89-96`). Signalé pour
l'inventaire : le hachage d'objet dépend de l'adresse d'allocation, donc non
reproductible entre exécutions — attendu pour une identité, mais à garder en
tête si un `HashMap<UserClass, V>` devait un jour vouloir une égalité
structurelle. Le mélange inline « smear » les bits bas pour éviter un probing
pathologique sur allocation monotone.

**Correction.** Aucune.

**Réf.** `hash.rs:89-105`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | hash.rs:113-122,157 | globales seed non-atomiques lues depuis threads `spawn` ; sûr car écrit-une-fois-avant-spawn, non verrouillé | documenter l'invariant ; atomique/thread-local si re-seed un jour |
| S3-002 | 🟡 S3 | hash.rs:151-158 | dépend de l'init du PRNG random ; si non-lazy, seed prévisible | confirmer lazy-seed idempotent de `nextI64` |
| S3-003 | 🟡 S3 | hash.rs:113-122 / emit_body.rs:99,125 | seed **écrit** seulement si `uses_hash_key ∧ main` ; sinon clé=0 silencieuse | test IR : `hash_key` ⇒ `store @axle_hash_seed_*` présent dans main |
| S4-001 | 🔵 S4 | hash.rs:89-105 | clé user-class = `ptrtoint` (identité, dépend de l'alloc) | RAS (documenté) |

**Verdict de la passe : APPROVED (aucun bloquant).** Le dispositif HashDoS est
correct : clé 128-bit à deux tirages indépendants, masquage `k1` post-bijection
non-recouvrable, injection unique au sommet du prologue de `main`, invariant
« aucune init pré-main » gelé par watchdog, et lectures gardées (`expect_int`,
rejet des clés flottantes). Les trois S3 ne sont **pas** des trous exploitables
aujourd'hui mais des **hypothèses d'ordre runtime non verrouillées au-delà du
grep** — et comme elles touchent la sûreté (une clé nulle = HashDoS silencieux,
sans diagnostic), elles méritent d'être confirmées en priorité : (a) lazy-seed
idempotent de `nextI64`, (b) `uses_hash_key ⇒ store du seed effectivement émis`,
(c) aucune ré-écriture concurrente du seed.
