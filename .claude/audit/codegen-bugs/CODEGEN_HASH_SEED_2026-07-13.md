# Codegen bugs — Injection du hash-seed (HashDoS)

**Date:** 2026-07-13

**Lens:** Le mécanisme d'injection de la clé de hachage résistante au HashDoS :
`emit_hash_seed_init` dans le prologue de `main`, les deux globales
`@axle_hash_seed_lo/_hi`, l'absence d'init statique pré-main (CONV
`check_hash_seed_before_use`), et la sûreté de leur lecture (ordre, concurrence,
non-recouvrabilité de la clé). Consolidation seule — aucun code modifié.
`file:line` réels ; incertitudes **(à confirmer)**.

Périmètre lu en entier :
- `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/hash.rs`
- `crates/3-codegen/axle_codegen/src/hir_codegen/functions/emit_body.rs:121-133`
- `tools/watchdogs/check_hash_seed_before_use.sh`

Complément de la fiche `CODEGEN_GLOBAL_INIT` (qui couvrait l'ordre global du
prologue) : ici l'objet est **spécifiquement** la clé de hachage et sa sûreté
cryptographique/concurrente.

---

## Résumé

Le schéma est **correct et bien pensé**. La clé 128-bit `(k0, k1)` vit dans deux
globales module-local `internal`, zéro-initialisées (`hash_seed_global`,
`hash.rs:155-172`), et est remplie **une fois** au sommet du prologue de `main`
par `emit_hash_seed_init` (`hash.rs:196-210`) via **deux tirages indépendants**
de `__axle_stdlib_random_nextI64` (xoshiro256** seedé par `getrandom`). Le
double tirage est essentiel : `k0` sert de pré-XOR à l'entrée de SplitMix64,
`k1` de post-XOR à la sortie (`inline_mix_i64`, `hash.rs:218-249`). Comme
SplitMix64 est une bijection publique, une sortie observée sans `k1` fuirait
`k0` ; le masquage final par un `k1` **tiré séparément** (deux `call` distincts,
`hash.rs:203-208`) bloque l'inversion. Correct.

L'invariant d'ordre est gelé mécaniquement par
`tools/watchdogs/check_hash_seed_before_use.sh` : (1) `uses_hash_key` a un
écrivain, sous `hir_analyses/` seulement, et `hash_key_usage` est dans le
planning des analyses, (2) `emit_hash_seed_init` reste invoqué depuis
`emit_body.rs`, (3) aucun `llvm.global_ctors` / initialiseur statique n'est
émis (il tournerait AVANT le prologue de `main` et hasherait contre clé=0).

La lecture est propre : `load_hash_key` (`hash.rs:175-190`) charge les deux
globales via le `FnBuilder` gardé, `expect_int` (`hash.rs:223-225`) refuse toute
valeur non-`i64` en `IrError` typée plutôt qu'en panic, et les clés `f64`/`f32`
sont rejetées à la compilation (`hash.rs:148`, `msg::hash_key_unsupported_ty`).
Le générateur qui fournit les deux tirages se seed lui-même à la première
utilisation depuis l'entropie de l'OS
(`OnceLock` + `getrandom`, `crates/5-stdlib/axle_stdlib/native/numeric/random.rs:44-62,
77-80`), donc le prologue n'a aucun init runtime à ordonner devant lui.

Défaut : une **hypothèse de concurrence** correcte mais non verrouillée
au-delà du raisonnement (écrit-une-fois-avant-tout-spawn). Aucun **S1/S2** —
mais l'item touche la **sûreté** (HashDoS), pas seulement la robustesse.

Comptes : **0 S1**, **0 S2**, **1 S3**, **1 S4**.

---

## Findings

### [S3-001] hash.rs:155-172,207 — globales seed **non-atomiques** lues potentiellement depuis un thread `spawn`é : sûr aujourd'hui, mais repose sur « écrit une fois avant tout spawn »
**Problème.** `@axle_hash_seed_lo/_hi` sont des `internal global i64` ordinaires
(pas `atomic`, pas `thread_local`). `emit_hash_seed_init` fait un `store` simple
(`hash.rs:207`). Un thread créé par `spawn` qui appelle `hash_key` lit ces
globales avec un `load` simple (`hash.rs:179-188`).

**Pourquoi ça compte.** La sûreté repose sur un happens-before : le `store` du
prologue de `main` précède **toute** création de thread (le prologue tourne
avant la première instruction du corps de `main`, donc avant tout `spawn`), et
après ça les globales sont **lues seulement**. Un partage read-only avec
happens-before via la création de thread n'est pas une data race — donc sain.
**Mais** cette sûreté n'est garantie que tant que : (a) aucune ré-écriture du
seed n'existe (une seule écriture, dans main), (b) aucun `spawn` ne peut
survenir avant le prologue. Rien ne le vérifie hors du raisonnement — un futur
« re-seed » hook (déjà évoqué par le watchdog) casserait (a) et introduirait une
écriture concurrente non-atomique. Le linkage `internal` interdit au runtime de
nommer ces globales, et `emit_hash_seed_init` est le seul site qui y écrit.

**Correction.** Documenter l'invariant de concurrence dans le `//!` de `hash.rs`
(écrit-une-fois-avant-tout-spawn ⇒ lecture read-only sûre). Si un re-seed est un
jour ajouté, passer les globales en accès atomique relaxed OU en `thread_local`
avec re-tirage par thread.

**Réf.** `hash.rs:155-172,179-188,207`.

---

### [S4-001] hash.rs:134-147 — clé user-class via `ptrtoint` : identité de pointeur comme base de hachage, dépendante de l'allocation
**Problème.** Aucun (choix documenté). Une instance de classe user est hachée
par `ptrtoint` de son handle (`hash.rs:142-147`), puis passée dans le même
mélange SplitMix64 keyé. Sémantique = `hashCode` d'identité (deux `new T(...)`
distincts → hachages distincts même à champs égaux).

**Pourquoi ça compte.** Correct et documenté (`hash.rs:134-141`). Signalé pour
l'inventaire : le hachage d'objet dépend de l'adresse d'allocation, donc non
reproductible entre exécutions — attendu pour une identité, mais à garder en
tête si un `HashMap<UserClass, V>` devait un jour vouloir une égalité
structurelle. Le mélange inline « smear » les bits bas pour éviter un probing
pathologique sur allocation monotone.

**Correction.** Aucune.

**Réf.** `hash.rs:134-147`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | hash.rs:155-172,207 | globales seed non-atomiques lues depuis threads `spawn` ; sûr car écrit-une-fois-avant-spawn, non verrouillé | documenter l'invariant ; atomique/thread-local si re-seed un jour |
| S4-001 | 🔵 S4 | hash.rs:134-147 | clé user-class = `ptrtoint` (identité, dépend de l'alloc) | RAS (documenté) |

**Verdict de la passe : APPROVED (aucun bloquant).** Le dispositif HashDoS est
correct : clé 128-bit à deux tirages indépendants, masquage `k1` post-bijection
non-recouvrable, injection unique au sommet du prologue de `main`, invariant
« aucune init pré-main » gelé par watchdog, et lectures gardées (`expect_int`,
rejet des clés flottantes). Le S3 restant n'est **pas** un trou exploitable
aujourd'hui mais une **hypothèse de concurrence non verrouillée au-delà du
raisonnement** — et comme elle touche la sûreté (une clé nulle = HashDoS
silencieux, sans diagnostic), elle mérite d'être écrite dans le `//!` du
module : écrit-une-fois-avant-tout-spawn ⇒ lecture read-only sûre.
