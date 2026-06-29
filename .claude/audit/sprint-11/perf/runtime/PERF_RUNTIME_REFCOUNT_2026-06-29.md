# Perf runtime — Refcount

**Date:** 2026-06-29
**Lens:** perf

> Audit PERF/hot-path **uniquement** — pas une review de style. Cible : le coût
> des inc/dec de strong-count sur le chemin chaud `Shared<T>`. Consolidation, aucune
> modification de code. Toutes les optimisations proposées sont *semantics-preserving*
> et *memory-safe* : un refcount mal ordonné = UAF, donc chaque proposition garde la
> correction thread-safe d'`Arc` comme invariant non négociable.
>
> Sources lues : `crates/axle_runtime/src/refcount.rs` (intégral, 471 l.),
> `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs` (lowering inc/dec),
> `crates/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs.rs`
> (attributs LLVM des symboles runtime). Contexte :
> `.claude/docs/memory/tiers/shared-refcount.md`,
> `.claude/docs/memory/runtime/abi-attributes.md`.

---

## Résumé

L'implémentation runtime est déjà au niveau `std::sync::Arc` : `Relaxed` sur
l'inc, `Release` sur le dec, `fence(Acquire)` sur le dernier drop, abort-on-overflow.
**Le coût résiduel n'est pas dans l'ordering mais dans le fait qu'on paie le prix
fort d'`Arc` (atomique + appel out-of-line + garde null) sur *chaque* `Shared<T>`,
y compris ceux dont sema peut prouver qu'ils ne franchissent jamais une frontière
de thread.** Les trois plus gros gains sont des *faits à stamper en sema* qui
laissent le runtime choisir une variante moins chère ou qui suppriment l'opération.

| Prio | Finding | Levier |
|---|---|---|
| **P1-hot** | Atomique systématique même pour un `Shared<T>` thread-local prouvable | stamp sema `thread_escapes` → variante `Rc` non-atomique |
| **P1-hot** | inc/dec émis en `call` out-of-line, jamais inlinés (pas de `#[inline]`, pas d'émission inline codegen) | `#[inline]` runtime + émission `atomicrmw` inline en codegen |
| **P1-hot** | Garde `is_null()` sur chaque inc/dec d'un `HeapShared` prouvé non-null (`abi_attrs.nonnull`) | variante `_nonnull` ou émission sans garde quand non-`Nullable` |
| **P2** | Branche de drop (`dec == 1`) sans `branch_weights` — chemin froid non marqué | metadata `branch_weights` cold + `#[cold]` interne |
| **P2** | inc/dec redondants sur arg passé en *borrow* (le callee ne retient pas) | convention d'appel `consumes`/`borrows` par param |
| **P2** | Check overflow `prev == u32::MAX` sur chaque inc — branche présente, non froide | factoriser l'abort en helper `#[cold] #[inline(never)]` |
| **P3** | False sharing : compteurs header dans la même cache-line que le payload | (trade-off ABI — note seulement) |
| **P3** | `release_weak` relit `size:u64` à chaque dealloc (hors inc/dec, chemin free) | header déjà compact, aucune action |
| **P3** | `debug_assert!` d'alignement | zéro coût release — note de complétude |

---

## Findings

### [P1-hot] — **refcount.rs:190** (et symétrique **refcount.rs:225**) — atomique inconditionnel sur tout `Shared<T>`

**Coût.** `axle_refcount_increment` fait `(*header).strong.fetch_add(1, Relaxed)`
et le dec `fetch_sub(1, Release)`. Sur x86-64 c'est un `lock xadd` (≈ 15-25 cycles,
sérialise le store-buffer, verrouille la cache-line en état M) ; sur AArch64 une
boucle `ldaxr/stlxr`. **Ce coût est payé sur 100 % des `Shared<T>`**, alors que la
raison d'être de l'atomicité (`shared-refcount.md` §"Cross-thread sharing") est le
franchissement de `spawn`. Un `Shared<T>` qui ne quitte jamais son thread (le cas
courant : un graphe d'objets co-possédés dans une seule requête, jamais `spawn`é)
paie un `lock`-prefix par retain/release pour une garantie inutilisée. C'est
exactement la distinction `Rc` vs `Arc` de Rust : `Rc::clone` est un `inc` non
atomique (≈ 1 cycle), `Arc::clone` un `lock xadd`. Sur du refcount-churn intensif
(listes, arbres, passage par valeur en boucle) le facteur est typiquement **5-20×**
sur l'opération elle-même.

**Fix (sema stamp + variante runtime).** L'escape analysis sait déjà router
arena-vs-shared selon le franchissement de `spawn` (`shared-refcount.md` :
« A value produced in thread A's arena … must be re-allocated as `Shared<T>` ;
sema detects the flow »). Étendre ce fait en un booléen `thread_escapes` stampé
sur l'allocation / le binding `HeapShared` (faux par défaut → atomique conservateur ;
vrai dès qu'un flux atteint `spawn`, un champ d'un objet `spawn`é, ou une globale).
Quand `thread_escapes == false`, codegen route vers une paire de symboles runtime
non-atomiques `axle_rc_increment` / `axle_rc_decrement` opérant sur un `Cell<u32>`
(load + add + store simples, pas de `lock`). Le header reste binaire-compatible
(le compteur garde 4 octets ; seul l'accès change). **Soundness :** la variante
non-atomique n'est émise *que* sur le sous-graphe prouvé thread-local ; un seul flux
vers `spawn` rebascule tout le type en atomique. C'est un *fait sema* (« cet objet
ne franchit aucune frontière de thread »), pas un hack codegen — conforme CONV-001.

**Gain attendu.** Sur un workload single-thread dominé par le retain/release
(le cas majoritaire hors serveur), suppression du `lock`-prefix sur chaque inc/dec.
Mesurable par un bench `Shared`-churn (`axle bench` sur une boucle d'aliasing).
Ordre de grandeur : −60 à −90 % du coût de l'opération atomique, soit le gain
dominant de cet audit. (à confirmer par micro-bench — pas de baseline chiffrée ici.)

**Ref.** `shared-refcount.md` §"Cross-thread sharing" + §"Public ABI" ;
modèle `Rc`/`Arc` ; cross-ref escape analysis (`hir_passes::escape`).

---

### [P1-hot] — **refcount.rs:123-198 / 207-246** + **alloc/refcount.rs:46-48,77-79** — inc/dec out-of-line, jamais inlinés

**Coût.** Les fonctions sont `#[no_mangle] pub extern "C"` **sans `#[inline]`**, et
codegen les émet en `RuntimeCall::new(...).build(...)` → un `call @axle_refcount_increment`
réel (`alloc/refcount.rs:46-48`). Conséquence : autour d'un unique `lock xadd` on paie
la séquence d'appel complète — matérialisation du pointeur dans le registre d'argument
de la convention C, `call`/`ret`, barrière d'optimisation (LLVM ne voit pas le corps,
donc ne peut pas prouver que l'inc et le dec d'un même pointeur dans un même scope
s'annulent, ni hisser l'opération hors d'une boucle). Pour une opération dont le cœur
utile fait *une* instruction, l'overhead d'appel domine. `runtime_attrs.rs:275-294`
stampe bien `nounwind`/`nofree`/`willreturn` (ce qui aide le folding autour du call),
mais **aucun `inline`** : LLVM ne peut pas inliner un `call` vers un symbole défini
dans un staticlib séparé sans LTO inter-crate, et rien n'y invite.

**Fix (deux pistes, cumulables).**
1. *Runtime, bon marché :* ajouter `#[inline]` sur `axle_refcount_increment` /
   `axle_refcount_decrement` (et les helpers). Sans LTO cela reste un `call` (le
   `#[no_mangle]` impose un symbole exporté), mais **si** la release des binaires
   générés active ThinLTO/cross-language LTO le corps devient inlinable au call site.
   (à confirmer : LTO activé sur les binaires Axle produits ?)
2. *Codegen, le vrai gain :* émettre l'inc directement en IR — un `atomicrmw add
   ptr, i32 1 monotonic` (le `Relaxed` du runtime) suivi de la garde overflow froide,
   au lieu d'un `call`. Le dec devient `atomicrmw sub ... release` + `fence acquire`
   conditionnel + la diamond de drop existante. LLVM voit alors l'atomique, peut
   l'élider/le hisser (un inc immédiatement suivi du dec correspondant disparaît, cf.
   l'ARC-optimizer d'ObjC), et le `call` disparaît. C'est une *politique d'émission*
   (le fait « ceci est un retain atomique » est déjà stampé par `RefcountInc`/`RefcountDec`).

**Gain attendu.** Suppression de l'overhead d'appel (≈ 5-15 cycles : spill/reload du
pointeur + `call`/`ret`) par inc/dec, et — piste 2 — déblocage de l'élision LLVM des
paires inc/dec adjacentes. Combiné au P1 non-atomique, l'inc thread-local devient un
`add`/`store` inline. (à confirmer.)

**Ref.** `alloc/refcount.rs:38-50` (émission via `RuntimeCall`) ;
`runtime_attrs.rs:275-294` (attributs, pas d'inline) ;
`abi-attributes.md` (les attributs débloquent les opts au call site).

---

### [P1-hot] — **refcount.rs:167-169 / 208-210** — garde `is_null()` sur un `HeapShared` prouvé non-null

**Coût.** Chaque inc/dec démarre par `if user_ptr.is_null() { return; }`. Or
`abi-attributes.md` établit qu'un `HeapShared` non-`Nullable` est `nonnull` par
construction (`is_nonnull_pointer()` couvre `HeapShared`), et `refcount_balance`
(`shared-refcount.md` §"Drop pipeline") insère `RefcountInc(Local(src))` /
`RefcountDec(Local(id))` sur des **locals typés `HeapShared`** — donc non-null. La
garde est une branche systématiquement *not-taken* : prédite, certes, mais elle
occupe une entrée du prédicteur, allonge le corps (anti-inline), et empêche LLVM de
traiter le pointeur comme `nonnull` à l'intérieur. Seul le chemin `Nullable<Shared<T>>`
(p. ex. la récupération après `Weak::upgrade`, `shared-refcount.md`) a réellement
besoin de la garde.

**Fix.** Deux options, toutes deux pilotées par un *fait sema déjà disponible*
(`abi_attrs.nonnull` / la non-nullabilité du type de `inner`) :
- variante runtime `axle_refcount_increment_nonnull` (sans la garde) émise quand
  `inner.ty` n'est pas `Nullable<…>` ; la variante générale reste pour le chemin
  nullable ;
- ou, couplé à la piste « émission inline » du finding précédent, n'émettre la
  garde null *que* lorsque `inner.ty` est `Nullable`. Codegen lit la non-nullabilité,
  ne la redérive pas (CONV-001).

**Gain attendu.** Une branche supprimée par inc et par dec sur le chemin chaud
(la majorité — les `Nullable<Shared>` sont minoritaires), + pointeur `nonnull`
exploitable par LLVM. Petit en absolu, mais multiplié par la fréquence des inc/dec
et synergique avec l'inlining (corps plus court = inline plus probable). (à confirmer.)

**Ref.** `abi-attributes.md` (`nonnull` ⇐ `HeapShared`, table §"Derivation rules") ;
`shared-refcount.md` §"Drop pipeline" (locals `HeapShared`).

---

### [P2] — **alloc/refcount.rs:98-106** + **refcount.rs:239** — branche de drop sans `branch_weights`

**Coût.** Le dec retourne `i32`, et codegen émet `icmp eq i32 %rc, 1` puis
`build_conditional_branch(is_zero, drop_bb, end_bb)` (`alloc/refcount.rs:98-106`)
**sans metadata `!prof branch_weights`**. Côté runtime, `if prev == 1 { fence; 1 }
else { 0 }` (`refcount.rs:239-244`) est lui aussi un `if` nu. Le dernier-drop est
l'événement *rare* (la grande majorité des dec ne libèrent pas) : c'est un chemin
froid. Sans poids, LLVM peut placer `drop_bb` (dtor + `axle_shared_free`, du code
volumineux) sur la ligne d'icache chaude, et ne le marque pas pour l'exclusion
d'inlining. Le chemin chaud (« pas le dernier ») n'est alors pas garanti
straight-line.

**Fix.** Attacher `branch_weights` (chaud = `end_bb`, froid = `drop_bb`) sur le
`build_conditional_branch` du dec — c'est le pendant exact de la politique
`cold`/`branch_weights` déjà appliquée aux gardes overflow/OOM/bounds (cf. le
catalogue `cold` de `runtime_attrs.rs:117-162` pour les chemins throw/panic). Côté
runtime, marquer la branche `prev == 1` froide (factorisation de la queue de drop
ou hint `cold`). Le fait « le drop est froid » est statique et universel pour le
refcount, donc stampable sans analyse de flot.

**Gain attendu.** Meilleure disposition de code (drop hors icache chaud), chemin
chaud du dec en straight-line, inlining des appelants amélioré. Pas de changement
sémantique. (à confirmer par lecture asm `--emit=asm`.)

**Ref.** `runtime_attrs.rs` §`cold` (l. 42-48 + entrées throw/panic) ;
`alloc/refcount.rs:96-106` (branche émise sans poids).

---

### [P2] — **refcount.rs:166 / 207** (origine sema) — inc/dec redondants sur un argument passé en *borrow*

**Coût.** `refcount_balance` insère « a matching `RefcountInc(Local(src))` … [au]
call argument passed to a `HeapShared` parameter » (`shared-refcount.md` §"Drop
pipeline"). Donc passer un `Shared<T>` à `fn f(c : Shared<Cache>)` émet un inc avant
l'appel et un dec à la fin du scope du callee (ou de l'argument). Mais si le callee
ne fait que **lire/emprunter** la ref (cas dominant : il l'utilise le temps de
l'appel sans la stocker dans un champ, une globale, ou la renvoyer), et que
l'appelant détient déjà une ref vivante qui *survit* à l'appel, alors la paire
inc/dec est du pur overhead : deux opérations atomiques (donc deux `lock xadd` —
voir P1) pour un net-zéro. C'est la distinction +1 (*consume*) vs +0 (*borrow*) que
font Swift/ObjC-ARC.

**Fix (convention d'appel stampée).** Étendre l'analyse d'ownership pour classer
chaque paramètre `HeapShared` en `consumes` (le callee retient : stocke dans un
champ/global, renvoie, `spawn`) vs `borrows` (usage local borné par l'appel).
`refcount_balance` n'insère l'`RefcountInc`/`RefcountDec` que pour les paramètres
`consumes` ; les `borrows` passent le pointeur tel quel (l'appelant garantit la
durée de vie). Le fait `consumes`/`borrows` est un attribut sema par-paramètre,
voisin de `ParamAbiAttrs` (`abi-attributes.md`) — codegen le lit, ne le décide pas.
**Soundness :** par défaut `consumes` (conservateur, comportement actuel) ; `borrows`
n'est attribué que si l'analyse prouve la non-rétention *et* que la ref de l'appelant
domine l'appel.

**Gain attendu.** Élimination de 2 ops atomiques par appel-borrow de `Shared` — très
fréquent dans le code passant des graphes partagés en lecture. Synergique avec P1
(les ops évitées sont précisément les atomiques chères). (à confirmer par bench.)

**Ref.** `shared-refcount.md` §"Drop pipeline" (`refcount_balance` insère sur arg) ;
`abi-attributes.md` (motif « sema décide un attribut par-param, codegen lit ») ;
modèle ARC borrow/consume.

---

### [P2] — **refcount.rs:194-196 / 288 / 236-238** — gardes abort sur le chemin chaud non marquées froides

**Coût.** Chaque inc fait `if prev == u32::MAX { abort() }` (l. 194-196), chaque dec
`if prev == 0 { abort() }` (l. 236-238), chaque downgrade idem (l. 288). Ces
branches sont *unreachable en pratique* (4 milliards de refs avant OOM) mais
présentes dans le corps : compare + branche conditionnelle après l'atomique, sur le
chemin chaud. LLVM peut deviner la direction, mais rien ne le lui dit, et le corps de
l'abort (`std::process::abort()`) n'est pas factorisé en helper froid.

**Fix.** Factoriser l'abort en `#[cold] #[inline(never)] fn refcount_overflow() -> !`
appelé depuis la branche `unlikely`. C'est exactement la discipline d'`Arc` (le
check overflow appelle un chemin `#[cold] abort`). Garde la garde de sûreté
(anti-UAF en cas de wrap) tout en sortant son corps du chemin chaud, et donne à
LLVM le hint de direction. Couplé à l'émission inline du P1-hot #2, ces gardes
deviennent des branches froides explicites.

**Gain attendu.** Chemin chaud inc/dec en straight-line, corps plus court (meilleur
inline), zéro perte de sûreté. Marginal seul, mais c'est une condition pour que
l'inlining du P1-hot #2 produise un corps minimal. (à confirmer.)

**Ref.** politique `cold` de `runtime_attrs.rs:42-48` ; modèle `Arc::clone` overflow.

---

### [P3] — **refcount.rs:62-72** — false sharing compteurs/payload

**Coût.** `Header { strong, weak, size }` (16 o) précède immédiatement le payload
(`shared-refcount.md` §"Layout"). Le payload commence à l'offset 16 ; sur une
cache-line de 64 o, les compteurs et les premiers ≤48 octets du payload **partagent
la même ligne**. Pour un objet *read-mostly* fortement partagé entre cœurs, chaque
retain/release (write atomique sur `strong`) invalide la cache-line du payload sur
les autres cœurs (false sharing) → trafic de cohérence MESI sur des lectures de
payload pourtant immuables. `Arc` a structurellement le même défaut, donc ce n'est
pas une régression, mais c'est un coût réel sous contention multi-thread.

**Fix.** Aucun gratuit : aligner le payload sur une cache-line séparée coûterait
48 octets/objet et **casserait l'ABI 16-octets** documentée comme « zero ABI cost »
(`shared-refcount.md` §"Layout"). À ne traiter, le cas échéant, que via un opt-in
(`@cache_aligned` sur la classe) stampé en sema. **Note seulement** — le trade-off
mémoire ne justifie pas un changement global.

**Gain attendu.** Conditionnel (uniquement objets partagés cross-thread en
lecture intensive). Hors scope d'une optimisation par défaut. (à confirmer si un
workload le justifie.)

**Ref.** `shared-refcount.md` §"Layout" ; modèle `Arc` (même limite).

---

### [P3] — **refcount.rs:110-113** — relecture de `size` au dealloc

**Coût.** `release_weak` relit `(*header).size` pour reconstruire le `Layout`
(l. 110-113). C'est sur le chemin **free**, pas inc/dec, et c'est délibéré
(`shared-refcount.md` §"Public ABI" : éviter une taille fournie par l'appelant →
mismatch `Layout`). Le coût est une lecture de 8 octets sur une ligne déjà chaude
(on vient de toucher le compteur weak). Négligeable.

**Fix.** Aucun — la sûreté (pas de `Layout` mismatch) prime sur l'épargne d'un load.
Header déjà compact (16 o).

**Gain attendu.** Nul / contre-productif à toucher.

**Ref.** `shared-refcount.md` §"Public ABI" ("recovered from the header").

---

### [P3] — **refcount.rs:173-178 / 211-216 / 258-263 / 303-308** — `debug_assert!` d'alignement

**Coût.** Les gardes `debug_assert!((user_ptr as usize).is_multiple_of(ALIGN), …)`
sont **compilées hors** des builds release : **zéro coût** sur le chemin chaud livré.
Mentionné uniquement pour complétude (un lecteur pourrait les croire chaudes).

**Fix.** Aucun — comportement correct (dev-only).

**Gain attendu.** Nul.

**Ref.** `refcount.rs:170-178` (commentaire « Dev-only »).

---

## Synthèse priorisée

L'ordering atomique est déjà optimal (calqué `Arc` : `Relaxed`/`Release`/`fence
Acquire`) — **ne pas y toucher, c'est ce qui garde la correction thread-safe**. Le
gain perf est ailleurs : on paie le prix d'`Arc` partout, et sema possède les faits
pour le réduire sans rien casser.

**Ordre d'attaque (impact décroissant, tous semantics-preserving) :**

1. **[P1-hot] Variante non-atomique `Rc` pour `Shared` thread-local** (refcount.rs:190/225).
   Stamp sema `thread_escapes` (extension de l'escape analysis qui route déjà
   arena↔shared sur `spawn`) → symboles `axle_rc_increment/decrement`. **Le gain
   dominant** : supprime le `lock`-prefix sur le cas majoritaire single-thread.
   Soundness : par défaut atomique, un seul flux vers `spawn` rebascule.

2. **[P1-hot] Émettre inc/dec en `atomicrmw` inline + `#[inline]` runtime**
   (alloc/refcount.rs:46-48 ; refcount.rs:123/207). Supprime l'overhead d'appel et
   débloque l'élision LLVM des paires inc/dec adjacentes. Synergique avec (1) : l'inc
   thread-local devient un `add` inline.

3. **[P1-hot] Élider la garde `is_null` sur `HeapShared` non-`Nullable`**
   (refcount.rs:167/208). Fait `nonnull` déjà disponible (`abi_attrs`). Branche
   supprimée + pointeur `nonnull` exploitable, corps plus court (pro-inline).

4. **[P2] `branch_weights` cold sur la diamond de drop** (alloc/refcount.rs:98-106 ;
   refcount.rs:239). Le dernier-drop est froid ; le marquer sort le dtor+free de
   l'icache chaud. Zéro changement sémantique, lecture asm pour valider.

5. **[P2] Convention `borrows`/`consumes` par paramètre `HeapShared`**
   (origine `refcount_balance`). Élide les paires inc/dec sur les args empruntés
   (net-zéro actuel) — précisément les atomiques chères. Attribut sema voisin de
   `ParamAbiAttrs`, défaut conservateur `consumes`.

6. **[P2] Abort overflow/underflow en helper `#[cold] #[inline(never)]`**
   (refcount.rs:194/236/288). Conditionne un corps inliné minimal pour (2). Garde la
   sûreté anti-UAF.

7. **[P3] False sharing / relectures / debug_assert** : notes, pas d'action par
   défaut (trade-off ABI, sûreté, ou zéro-coût release).

**Invariant transversal :** chaque proposition (1)(3)(5) est un *fait stampé en sema*
lu par codegen (CONV-001), jamais une dérivation côté codegen ; (2)(4)(6) sont des
politiques d'émission/runtime qui préservent l'ordering `Arc`. **Aucune ne relâche un
ordering atomique** — relâcher `Release`→`Relaxed` sur le dec serait un UAF, et
n'est pas proposé. Toutes nécessitent une baseline `axle bench` (churn de `Shared`)
avant/après pour confirmer le gain hors bruit ; les chiffres ci-dessus sont des
ordres de grandeur (à confirmer), pas des mesures.
