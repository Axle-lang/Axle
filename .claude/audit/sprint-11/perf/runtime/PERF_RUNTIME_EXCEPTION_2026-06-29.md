# Perf runtime — Exception/unwind

**Date:** 2026-06-29
**Lens:** perf

Audit de coût du modèle d'exception/unwind du runtime Axle, côté
`crates/axle_runtime/src/exception/` (slot thread-local + primitives
throw/poll/take), avec le contrat `may_throw` côté codegen comme
contre-référence. Lentille : le happy path est-il *vraiment* zéro-coût,
le poll `__axle exception-pending` est-il un load bon-marché + branche
prédictible, et le coût d'allocation/dispatch sur le chemin throw.
Lecture seule, sémantique préservée. Aucune modif appliquée.

Le modèle est un **polling MVP** (pas de setjmp/longjmp, pas de
table-based EH, pas de landingpad) : `__axle_throw` planque
`(ptr, class_id)` dans un slot thread-local et **retourne normalement** ;
codegen émet `call i1 @axle_has_exception()` après chaque appel à un
callee `may_throw=true`, et branche sur le résultat. C'est intrinsèquement
bon pour le happy path (aucun setup avant un appel, aucune allocation
d'objet exception sur le chemin non-throwing), mais le coût se déplace
**sur le poll** émis à chaque call-site may-throw.

---

## Résumé

| Prio | Finding | Coût | Chemin |
|---|---|---|---|
| **P1-hot** | `axle_has_exception()` est un **appel de fonction out-of-line** dans la staticlib (pas un load TLS inliné), émis après chaque appel may-throw | call/ret + résolution TLS + load par poll, sur le chemin chaud de toute fonction may-throw | hot |
| **P2** | Deux slots thread-local distincts (`CURRENT_EXCEPTION` + `CURRENT_EXCEPTION_CLASS_ID`), chacun via son propre `.with()` → 2 résolutions de clé TLS par primitive | 2× accès TLS dans `__axle_throw`, `axle_take_exception`, et le take-into-SSA de l'unwind | tiède/froid |
| **P2** | `readonly` coarse sur le poll empêche le folding de polls consécutifs au-delà d'un appel ; pas de `memory(inaccessiblemem: read)` (inkwell 0.9) | polls redondants non éliminés ; ordonnancement bridé | hot |
| **P3** | `axle_native_throw` (+ `marshal::raise`) : malloc d'un buffer message frais + free du précédent (+ 2 `CString`) **par throw natif** | ~3 malloc + 1 free par raise natif | froid |
| **P3** | Unwind-edge : codegen appelle `CURRENT_EXCEPTION_CLASS_ID` **puis** `TAKE_EXCEPTION` = 2 appels out-of-line + 2 accès TLS là où un take combiné `(ptr, class)` suffirait | 2 appels par edge d'unwind | froid |
| **OK** | Happy path confirmé zéro-coût (poll skip si `!may_throw`), branche unwind tagguée cold (`branch_weights`), `nounwind` appliqué partout, `panic=abort` (pas de tables d'unwind) | — | — |

---

## Findings

### [P1-hot] — **crates/axle_runtime/src/exception/slot.rs:34-37** (poll out-of-line)

```rust
#[no_mangle]
pub unsafe extern "C" fn axle_has_exception() -> bool {
    CURRENT_EXCEPTION.with(|c| !c.get().is_null())
}
```

**Coût.** Le poll est émis par codegen comme `call i1 @axle_has_exception()`
après **chaque** appel à un callee `may_throw=true`
(`exceptions/post_call_check.rs:51-57`). C'est un **vrai appel de
fonction** vers un symbole de `libaxle_runtime.a` : la fonction ne peut
pas être inlinée dans l'IR utilisateur parce que la staticlib est
pré-compilée et qu'il n'y a **pas de LTO cross-langage** entre l'IR
généré et l'archive runtime (le LTO de `Cargo.toml:125` ne s'applique
qu'au sein du workspace Rust, pas à la frontière IR-généré→staticlib).
Chaque poll paie donc : overhead call/ret (push args/return addr,
saut indirect non-prédit la 1ʳᵉ fois), barrière d'optimisation (LLVM
doit considérer les clobbers d'un appel externe sur les registres
caller-saved), puis à l'intérieur un accès thread-local + load pointeur
+ test `is_null`. L'idéal documenté par le commentaire codegen lui-même
(`post_call_check.rs:20-21` : « The hot path (no exception) becomes a
single load + zero-branch ») n'est **pas** atteint : ce n'est pas un
load inliné mais un appel.

Sur une fonction may-throw qui appelle N callees may-throw dans une
boucle (p.ex. un parseur, une chaîne de validations qui throw), c'est N
appels de poll par itération en plus des N appels métier — potentiellement
un doublement du nombre d'instructions de contrôle sur le chemin chaud.

**Fix.** Le fait à exposer est l'**adresse du slot**, pas une fonction.
Deux pistes, par ordre de préférence :

1. **Exposer le flag de présence comme un symbole TLS global**
   (`#[no_mangle] #[thread_local] static __axle_exception_pending: u8`)
   et faire émettre par codegen un `load i8` + `icmp ne 0` **inline** au
   call-site au lieu du `call`. Codegen lit déjà le fait `may_throw`
   stampé par sema (CONV-001) pour décider d'émettre le poll ; le passage
   d'un `call` à un `load` de global TLS ne change pas qui décide — c'est
   une politique d'émission LLVM (cf. `pipeline.md` LLVM emission policies),
   pas un hack de re-dérivation. Le slot reste l'autorité ; seul le mode
   de lecture devient un load direct, supprimant l'overhead call/ret et
   la barrière d'optimisation. Gros gain sur les fonctions may-throw
   chaudes.
2. À défaut, activer un chemin LTO/inline cross-frontière (émettre
   `axle_has_exception` en `available_externally` / `linkonce_odr` dans
   l'IR généré, ou linker la bitcode runtime — `RUNTIME_BITCODE` existe
   déjà, `runtime/README.md:35`) pour que l'inliner LLVM voie le corps du
   poll et le réduise à un load TLS.

**Gain attendu (à confirmer par bench).** Élimination de l'overhead
call/ret par poll sur le chemin chaud may-throw ; sur une boucle
appelant des fonctions may-throw, suppression d'un appel par appel
métier. À mesurer sur un sample « fonction qui appelle N callees
may-throw en boucle, aucune exception levée » via `axle bench`.
**Ref.** `slot.rs:34-37`, `post_call_check.rs:20-27,51-57`,
`runtime_attrs.rs:85-96`, `exceptions.md` §"Post-call check".

---

### [P1-hot/P2] — **runtime_attrs.rs:85-96** + **post_call_check.rs:20-27** (folding de polls bridé)

```rust
( sym::HAS_EXCEPTION, RuntimeAttrSet {
    nounwind: true, nofree: true, nosync: true, willreturn: true,
    readonly: true, ..STUB } ),
```

**Coût.** Le poll porte bien `readonly` (le commentaire de
`post_call_check.rs:22-27` qui dit « the attribute is absent » est
**imprécis** : `readonly` *est* stampé ; ce qui manque c'est le
qualificatif fin `memory(inaccessiblemem: read)`). Avec le coarse
`readonly`, LLVM considère que le poll **lit toute la mémoire** : il ne
peut donc pas (a) fusionner deux polls séparés par un appel intermédiaire
(l'appel peut écrire le slot — correct), mais surtout (b) il ne peut pas
réordonner/hisser le poll par-dessus des stores du caller à de la mémoire
sans rapport, ni prouver qu'un poll juste après un callee `nounwind`
prouvé non-throwing est mort. Le slot est en réalité **inaccessible** au
caller (thread-local privé du runtime) : `memory(inaccessiblemem: read)`
dirait à LLVM « ce poll ne lit aucune mémoire que ton code touche »,
débloquant l'élimination de polls consécutifs et un meilleur
ordonnancement.

**Fix.** Quand inkwell exposera le builder `memory(...)` typé (LLVM 18 a
retiré `argmemonly`/`inaccessiblememonly` au profit de l'attribut typé),
stamper `memory(inaccessiblemem: read)` sur `HAS_EXCEPTION` /
`CURRENT_EXCEPTION_CLASS_ID`. Tant que le builder manque, la piste P1
(load TLS inline) rend ce point caduc : un `load` de global TLS porte
nativement la bonne sémantique d'aliasing via `!tbaa`/`!invariant` et
LLVM le fold/CSE sans attribut de fonction. **À confirmer** que la
suppression de l'appel rend le folding « gratuit ».

**Gain attendu.** Élimination des polls redondants sur des séquences sans
appel intermédiaire ; meilleur ordonnancement sur le chemin chaud.
Secondaire tant que P1 n'est pas fait (le coût dominant reste l'appel).
**Ref.** `runtime_attrs.rs:70-76,85-107`, `post_call_check.rs:20-27`.

---

### [P2] — **slot.rs:16-25,48-56,80-83** (deux slots TLS, deux résolutions de clé)

```rust
thread_local! {
    static CURRENT_EXCEPTION: Cell<*mut u8> = const { Cell::new(null_mut()) };
    static CURRENT_EXCEPTION_CLASS_ID: Cell<u32> = const { Cell::new(NO_CLASS_ID) };
}
```

**Coût.** L'état d'une exception en vol est un couple `(ptr, class_id)`
toujours écrit/lu **ensemble**, mais réparti sur **deux** thread-locals
distincts. Chaque primitive paie donc deux accès TLS séparés (deux
`.with()`, deux résolutions de clé, deux loads/stores) :
`__axle_throw` écrit les deux (`slot.rs:81-82`), `axle_take_exception`
en lit/efface deux (`slot.rs:49-54`), et le take-into-SSA de l'unwind
appelle `CURRENT_EXCEPTION_CLASS_ID` puis `TAKE_EXCEPTION` (deux symboles
runtime → deux accès TLS). Les deux Cells sont `const`-init donc LLVM
peut générer un accès TLS direct (pas de `__tls_get_addr` guard), mais
ça reste deux adressages TLS distincts au lieu d'un.

**Fix.** Fusionner en un seul thread-local :
`static CURRENT: Cell<(*mut u8, u32)>` (ou un petit `#[repr(C)]
struct ExcSlot { ptr, class }`). `__axle_throw` fait un store unique,
`axle_take_exception` un load+clear unique. Sémantiquement identique
(au plus une exception en vol par thread, invariant déjà documenté
`slot.rs:7-9`). Bonus : `axle_has_exception` peut lire le seul slot
fusionné. Combiné avec P1, le flag de présence peut même devenir le
champ `class_id != NO_CLASS_ID` ou un byte dédié.

**Gain attendu.** Une résolution TLS au lieu de deux dans `__axle_throw`
(chemin throw, tiède) et dans `take_exception` (unwind, froid) — gain
modéré, surtout structurel/lisibilité. Le throw lui-même n'est pas le
hot path. **À confirmer** que LLVM ne fusionnait pas déjà les deux accès
const-TLS adjacents.
**Ref.** `slot.rs:16-25,48-56,66-67,80-83`, `post_call_check.rs:140-166`.

---

### [P3] — **native_throw.rs:123-135** + **marshal/exception.rs:107-124** (alloc par throw natif)

```rust
let fresh = crate::marshal::alloc_string_raw(msg_bytes);   // malloc
MESSAGE_BUF.with(|cell| *cell.borrow_mut() = MsgBuf(fresh)); // drop => free du précédent
```

**Coût.** Chaque `axle_native_throw` matérialise le message en string
length-prefixée fraîche (`alloc_string_raw` = un `malloc`) et libère le
buffer précédent au `Drop` de `MsgBuf` (un `free`). En amont,
`marshal::raise` (`exception.rs:116-117`) alloue **deux** `CString`
(`class_c`, `msg_c`) par raise. Un throw natif déclenché par la stdlib
coûte donc ~3 `malloc` + 1 `free` + un `RefCell::borrow_mut` + accès TLS
`PLACEHOLDER`/`MESSAGE_BUF`. C'est le **chemin exceptionnel** (froid par
définition), donc acceptable en première intention, mais une boucle
serrée `try { ...native op that throws... } catch` (validation, parsing
tolérant aux fautes) paie cette allocation par itération.

**Fix.** (1) Réutiliser le buffer message quand la taille tient
(stratégie de recyclage analogue à `frame_pool`, `runtime/README.md:24`)
au lieu de free+malloc systématique — réécrire en place si
`cap >= len`. (2) `marshal::raise` : éviter les deux `CString`
intermédiaires en passant les `&str` + longueurs directement à une
variante de `axle_native_throw` qui prend `(ptr,len)` au lieu de
NUL-terminé (le registry et le placeholder n'ont pas besoin du NUL).
Sémantique préservée (même message, même class_id, même slot).

**Gain attendu.** ~3 malloc + 1 free → ~0 alloc par throw natif répété
de taille bornée. Pertinent seulement pour du code dont le chemin
exceptionnel est chaud ; nul sur le happy path. **À confirmer** par un
bench « N throws natifs caught en boucle ».
**Ref.** `native_throw.rs:105-135,288-300`, `marshal/exception.rs:107-124`,
`marshal.rs:97-116`.

---

### [P3] — **post_call_check.rs:140-166** + **slot.rs:48-68** (take-into-SSA en deux appels)

**Coût.** Sur l'edge d'unwind (froid), `take_exception_into_ssa` émet
**deux** appels runtime out-of-line — `CURRENT_EXCEPTION_CLASS_ID`
(non-clearing) puis `TAKE_EXCEPTION` (clear) — soit 2 call/ret + 2
accès TLS, là où l'info `(ptr, class)` pourrait être ramenée en un seul
appel `take` retournant le couple. Les deux primitives existent séparées
parce que le dispatch chain a besoin de lire la class **sans** clear
(`exceptions.md` §"Catch dispatch" : compare avant de committer), mais
sur l'edge d'unwind on clear immédiatement après, donc le split coûte un
appel de trop.

**Fix.** Ajouter une primitive `axle_take_exception_full() -> (ptr, u32)`
(ou via out-param) qui lit les deux champs et clear en un seul accès TLS,
utilisée par l'edge d'unwind ; garder `CURRENT_EXCEPTION_CLASS_ID`
non-clearing pour le seul cas dispatch-compare. Avec le slot fusionné
(P2), c'est un load+clear unique. Froid → gain marginal en wallclock,
mais réduit le nombre de symboles franchis sur la propagation.

**Gain attendu.** 1 appel + 1 accès TLS économisés par edge d'unwind
(chemin froid). Faible impact wallclock ; surtout cohérence avec P2.
**Ref.** `post_call_check.rs:140-166`, `slot.rs:48-68`.

---

### [OK / non-régression] — points déjà optimaux à préserver

- **Happy path zéro-coût confirmé.** Codegen n'émet le poll que pour les
  callees `may_throw=true` (sema stampe le fait, CONV-001 ;
  `exceptions.md:80-83`). Un appel prouvé non-throwing ne paie **aucun**
  poll, **aucun** setup. C'est le levier central — à protéger : toute
  régression de l'analyse `effects::may_throw` qui sur-marquerait des
  fonctions ferait apparaître des polls partout. **Ref.**
  `sema/analyses/effects.md`, `exceptions.md` §"Post-call check".
- **Branche unwind tagguée cold.** `branch_weights::attach(...,
  BranchProfile::ExceptionUnwind)` (1/2000) pousse le bloc de propagation
  hors du chemin chaud (`post_call_check.rs:69-74`). Bien.
- **`nounwind` partout.** Tous les symboles exception portent `nounwind`
  (`runtime_attrs.rs:88,100,111,123,132,140,148,156`) → LLVM élide les
  tables d'unwind ; cohérent avec `panic = "abort"` (`Cargo.toml:135`)
  qui drop ~1 MB de `.pdata`/landing pads.
- **`verbose_enabled()` mis en cache** via `OnceLock` (`native_throw.rs:25-28`)
  → un seul load atomique par throw natif, pas un lock d'environnement.
  Déjà optimal.
- **Placeholder per-thread réutilisé** (`native_throw.rs:189-194`) au lieu
  d'un `malloc` d'objet exception par throw natif — seul le *buffer
  message* réalloue (cf. P3).
- **Pas de setjmp/longjmp, pas de landingpad, pas de table-based unwind.**
  Le modèle polling n'a aucun setup pré-appel ni objet exception alloué
  sur le happy path (`mod.rs:1-24`).

---

## Synthèse priorisée

1. **[P1-hot] Le poll `axle_has_exception()` est un appel out-of-line, pas
   un load TLS inliné** (`slot.rs:34-37`, `post_call_check.rs:51-57`).
   C'est le seul coût *chaud* du modèle : il frappe chaque call-site
   may-throw, y compris quand aucune exception n'est jamais levée. Fix
   prioritaire : exposer le flag de présence comme **symbole TLS global**
   et faire émettre par codegen un `load i8` + `icmp` inline (politique
   d'émission LLVM, pas une re-dérivation — le slot reste l'autorité),
   ou linker la bitcode runtime pour que l'inliner voie le corps. Gain le
   plus probant ; à mesurer sur une boucle d'appels may-throw sans throw.

2. **[P2] Folding/ordonnancement bridé par le `readonly` coarse**
   (`runtime_attrs.rs:85-96`) — résolu *gratuitement* par le fix P1 (un
   `load` TLS se fold nativement) ; sinon attendre le builder
   `memory(inaccessiblemem: read)` d'inkwell. Corriger au passage le
   commentaire imprécis de `post_call_check.rs:22-27` (« attribute absent »
   alors que `readonly` est bien stampé).

3. **[P2] Deux slots TLS séparés** (`slot.rs:16-25`) → fusionner en un
   `Cell<(*mut u8, u32)>` : une résolution TLS au lieu de deux dans
   `__axle_throw`/`take`. Structurel, gain modéré, prépare P1 et P3.

4. **[P3] froids** : alloc par throw natif (`native_throw.rs:123-135`,
   `marshal/exception.rs:107-124` — recycler le buffer + éviter les 2
   `CString`) et take-into-SSA en deux appels (`post_call_check.rs:140-166`
   — primitive `take_full` combinée). Impact wallclock faible (chemin
   exceptionnel), à traiter après P1/P2.

Tous les fixes préservent la sémantique (au plus une exception en vol par
thread, même class_id, même message) et la sûreté mémoire. Le contrat
`may_throw` (sema décide, codegen lit) reste l'autorité : aucun fix ne
re-dérive un fait en codegen — P1 change seulement le **mode de lecture**
du slot (load vs call), pas qui décide d'émettre le poll. Gains marqués
« à confirmer » : non mesurés (lentille consolidation, pas de Bash bench).
