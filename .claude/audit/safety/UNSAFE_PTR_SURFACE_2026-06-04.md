# Audit adversarial — surface `unsafe` / `ptr<T>` & sûreté mémoire du code de surface Axle

> Jury de soutenance. Présomption de culpabilité, **preuve ou rien**, **VÉRIFIÉ** distingué de **SOUPÇONNÉ**.
> Aucun numéro de ligne, symbole, variante ou bug n'est inventé : chaque localisation citée a été lue.
> **Contrainte d'environnement honnêtement déclarée :** aucun toolchain LLVM/inkwell dans le bac à sable d'audit. Je n'ai **exécuté aucun binaire**. Les constats codegen/runtime sont établis au niveau **source/IR/spec** par lecture ; là où la conséquence observable dépend de l'exécution, je le dis et je fournis la chaîne de *reachability*.
> **Périmètre.** La *surface du langage* (code `.axle` utilisateur + stdlib) côté sûreté mémoire : le bloc `unsafe`, le type `ptr<T>`, les casts `i64 ↔ ptr`, le déréférencement de pointeur, les transitions `own ↔ Shared<T>`. **Hors périmètre** : la soundness interne sema↔codegen déjà couverte par `AUDIT_SOUNDNESS_SEMA_CODEGEN_2026-06-01.md` (constats 001/002/004) — référencée, non dupliquée.

---

## 0. Méthode et état de couverture

### 0.1 Échelle de sévérité

- **S1 — Critique.** UB mémoire atteignable depuis du code utilisateur (write arbitraire, UAF, débordement), ou garantie de sûreté annoncée mais non tenue par construction.
- **S2 — Correctness.** Bug fonctionnel observable, ou décision dont la sûreté repose sur une preuve humaine non vérifiée par l'outil.
- **S3 — Architecture / contrat.** Mécanisme spécifié mais non câblé, ou garantie « confinable / grep-able » fausse. Trou de contrat plutôt que crash immédiat.
- **S4 — Hygiène.** Friction, perf, dette, ergonomie.

### 0.2 Watchdogs / invariants mécaniques

Les watchdogs `tools/check_*.sh` ciblent la conformité **interne** (layering, labels, ABI, panic, longueurs). **Aucun** d'eux ne couvre la surface `unsafe`/`ptr` : il n'existe pas de `check_no_raw_ptr_outside_unsafe.sh`, ni de gate équivalent. **Conclusion de plancher : la conformité mécanique ne dit rien sur la sûreté mémoire de la surface.** Le verdict se joue donc entièrement sur le contenu sémantique.

### 0.3 Fichiers lus intégralement (base des constats VÉRIFIÉ)

```
crates/axle_parser/src/statements/mod.rs            (traitement Token::Unsafe, l.47-54)
crates/axle_ast/src/types.rs                        (marqueur unsafe — absent, l.30 doc only)
crates/axle_hir/src/ty/mod.rs                       (ptr<T> — l.95 doc only)
crates/axle_sema/src/hir_builder/expr/coerce/type_ops.rs   (cast ptr↔i64, l.213)
crates/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs (shared_transition_call, l.31-38, 187+)
crates/axle_codegen/src/hir_codegen/alloc/transitions.rs   (emit_share_owned/try_unwrap — stubs, l.22-40)
crates/axle_codegen/src/hir_codegen/expr/dispatcher.rs     (routage ShareOwned/TryUnwrapShared, l.116-117)
crates/axle_stdlib/axle/text/encoding.axle          (__putByte/__getByte + 17 blocs unsafe)
crates/axle_stdlib/axle/text/text.axle              (StringBuilder, 14 blocs unsafe)
crates/axle_stdlib/axle/io/io.axle                  (13 blocs unsafe)
crates/axle_stdlib/axle/collections/collections.axle (1 bloc), ffi/libc/mem.axle (1 bloc)
tests/samples/compile_pass/generics/vec_generic_unsafe_ptr.axle
.claude/docs/memory/{philosophy, tiers/shared-refcount, tiers/dynamic-arrays}.md
.claude/docs/memory/ownership/{keywords, flow-lattice, transitions, escape-analysis}.md
.claude/docs/memory/runtime/{abi-attributes, allocator-routing}.md
.claude/docs/sema/typing/{bounds-analysis, nullable-narrowing}.md
.claude/docs/language.md  (§ C interop, § « Parsed but not implemented »)
```

Sous-systèmes **non lus** (zone de risque non levée — ne pas conclure à l'absence de bug) : `bounds/**` (preuve d'élision réelle), `hir_codegen/mem/index/**` (émission de la garde OOB sur `T[]` dynamique), tout `binary/**`.

---

## 1. VERDICT

**NON. La surface du langage n'offre pas la sûreté mémoire que son vocabulaire (`unsafe`, `ptr<T>`) laisse croire.**

Racine unique et **structurelle** : **le mot-clé `unsafe` n'a aujourd'hui aucun effet sémantique.** Le parser le réduit à un bloc ordinaire (`crates/axle_parser/src/statements/mod.rs:47-54`), et son propre commentaire l'admet : *« syntactic marker that lowers to a plain block today. Sema gates (raw-pointer deref, pointer ↔ i64 casts, bounds-check elision) ride on this block once they land. »* L'AST et le HIR ne portent **aucun** marqueur `unsafe`. Conséquence directe : le déréférencement de pointeur brut et le cast `i64 → ptr<T>` sont **autorisés partout**, y compris hors de tout `unsafe`. La propriété de confinement (« tout le code dangereux est grep-able dans des blocs `unsafe` ») — qui est le seul argument de sûreté restant quand on a renoncé au borrow checker — **est fausse**.

S'y ajoutent : (a) un write mémoire arbitraire trivialement atteignable depuis du code utilisateur via le cast `i64 → ptr<T>` ; (b) l'unique mécanisme spécifié pour la sûreté **temporelle** sans borrow checker (`own ↔ Shared<T>`) est un **stub codegen** ; (c) les trous spatiaux/d'aliasing déjà actés par l'audit soundness restent ouverts.

| # | Sév. | Statut | Conséquence | Une phrase |
|---|---|---|---|---|
| **U-001** | S1 | VÉRIFIÉ (code) | confinement faux | `unsafe` est cosmétique : parser → bloc nu, aucun marqueur AST/HIR, aucun gate sema. |
| **U-002** | S1 | VÉRIFIÉ (code) | write mémoire arbitraire | `(adresse) as ptr<T>` + `*p = v` compile en code 100 % « safe » ; adresse + offset + valeur libres. |
| **U-003** | S1 | VÉRIFIÉ (code+spec) | sûreté temporelle absente | `Shared::wrap` / `Shared::try_unwrap` (seul outil UAF-safe sans borrow checker) renvoient `CodegenError::Unsupported`. |
| **U-004** | S2 | VÉRIFIÉ (code) | sûreté = preuve humaine | Les buffers stdlib (`encoding`, `text`, `io`) sont des `i64`+`ptr` manuels ; leur non-débordement n'est garanti que par revue, pas par l'outil. |
| **U-005** | S2 | VÉRIFIÉ (spec) | UAF possible même avec slice | Propager la longueur tue le spatial, pas le temporel : refcount-cycle leak + pas de `Weak<T>` ; borrow non suivi au-delà de la fonction. |
| **U-006** | S3 | RENVOI | UB mémoire / miscompile | Hérité de l'audit soundness : promotion stack d'un emprunt qui s'échappe (001), `noalias` sur `own` aliasés (002), double-free sur réassignation (004). |

Tant qu'**U-001/U-002/U-003** subsistent, le verdict surface reste **NON**.

---

## 2. CARTE DE CONFIANCE

Légende : **V** = vérifié par lecture ligne à ligne / **R** = jugé correct après lecture / **S** = soupçonné, non tranché / **∅** = non lu.

| Sous-système | Statut | Justification |
|---|---|---|
| Gate `unsafe` (parser → sema) | **V** | `statements/mod.rs:47` : `Token::Unsafe → parse_block → StatementKind::Block`. Le commentaire déclare les gates « once they land ». Pas de variante AST/HIR `Unsafe`. |
| Cast `ptr ↔ i64` | **V** | `coerce/type_ops.rs:213` : coercition normale, commentée « needed by user `unsafe` code ». Aucune restriction de contexte. |
| Deref `*p` / write `*p = v` | **V** | Présent dans `text.axle` (l.170-174, 225-232, 300-303), `encoding.axle` (l.41-54). Lowering inconditionnel, pas de garde de provenance ni de bornes. |
| Transitions `own ↔ Shared<T>` | **V** | Dispatch sema présent (`method.rs:31-38`, `shared_transition_call` l.187) ; codegen `transitions.rs:22-40` renvoie `unsupported(...)`. Mécanisme **non livré**. |
| Tableaux bornés `T[N]` (statique) | **R** | `bounds-analysis.md` : `Checked`/`Elided` stampé, garde `icmp uge → axle_panic_oob` ou élision sur preuve. Sûr **spatialement** sur ce qui passe par le tableau. |
| Tableaux dynamiques `T[]` (header) | **S** | Doc : header `[capacity|length]` + garde via `length` au `ptr-8`. **Non vérifié** que l'émission codegen de la garde existe réellement (`mem/index/**` non lu). |
| Refcount `Shared<T>` (sûreté temporelle) | **R (théorie) / V (trou)** | Le modèle est sain *en théorie* ; **vérifié** que les cycles fuient et qu'il n'y a pas de `Weak<T>` (`shared-refcount.md`). |
| Flow lattice ownership E0501-E0508 | **R** | Couvre use-after-move / double-consume / refcount imbalance. **Ne couvre pas** l'aliasing mutable ni l'escape d'emprunt (`flow-lattice.md` : « branch-aware, not value-aware », « no region inference »). |
| Null deref | **R** | `memory.md` : *« a null deref miscompiles by design »* — la sûreté repose entièrement sur la discipline sema (narrowing + `nonnull`). Choix assumé. |

---

## 3. CONSTATS DÉTAILLÉS

### U-001 — `unsafe` est cosmétique (S1, VÉRIFIÉ)

**Localisation.** `crates/axle_parser/src/statements/mod.rs:47-54`.

```rust
// `unsafe { ... }` — syntactic marker that lowers to a
// plain block today. Sema gates (raw-pointer deref,
// pointer ↔ i64 casts, bounds-check elision) ride on
// this block once they land.
Token::Unsafe => {
    self.advance();
    let block = self.parse_block()?;
    Ok(self.make_stmt(StatementKind::Block(Box::new(block)), ...))
}
```

**Preuve complémentaire.** Aucune variante `Unsafe` dans `axle_ast` ni `axle_hir` (seules mentions : commentaires doc `axle_ast/src/types.rs:30`, `axle_hir/src/ty/mod.rs:95`). `grep` d'un gate (`requires_unsafe`, `outside_unsafe`, `unsafe context`) dans `axle_sema/src` : **zéro résultat de code**. Aucun sample `compile_fail` du type « deref hors unsafe ».

**Conséquence.** Le bloc `unsafe` ne change strictement rien à ce que sema autorise. Tout ce qu'on peut écrire dedans, on peut l'écrire dehors. La promesse implicite « le danger est marqué et confiné » est **non tenue**. C'est le constat le plus grave car il invalide la seule ligne de défense restante d'un langage sans borrow checker : la *traçabilité* du code dangereux.

**Reachability.** Immédiate, statique, sans exécution : il suffit de lire le routage du parser.

---

### U-002 — Write mémoire arbitraire en code « safe » (S1, VÉRIFIÉ)

**Chaîne.** `type_ops.rs:213` autorise `i64 → ptr<T>` comme coercition ordinaire. Le deref-write `*p = v` est lowering sans garde (cf. `encoding.axle:41-43`). Combiné à U-001 :

```axle
fn poke(addr : i64, v : i32) : void {
    let p : ptr<i8> = addr as ptr<i8>;   // accepté hors unsafe
    *p = v as i8;                        // write à une adresse arbitraire
}
```

Adresse libre, offset libre (un simple `addr + k`), valeur libre. C'est exactement le scénario décrit en revue (« je peux appeler avec une adresse aléatoire et écrire ce que je veux »). **Confirmé : oui, on peut.** Le compilateur n'oppose ni provenance, ni bornes, ni contexte.

**Atténuant partiel (insuffisant).** Les helpers stdlib concernés (`__putByte`, `__getByte`) sont **privés au fichier** (`fn __…`, non `public`), donc l'API publique de la stdlib ne les expose pas. Mais comme l'utilisateur peut écrire son propre cast (U-001), l'atténuant ne couvre pas le langage.

**Conséquence classée.** UB mémoire / corruption / segfault, atteignable trivialement.

---

### U-003 — La sûreté temporelle (`own ↔ Shared<T>`) est un stub (S1, VÉRIFIÉ)

**Localisation.** `crates/axle_codegen/src/hir_codegen/alloc/transitions.rs:22-40`.

```rust
pub(in crate::hir_codegen) fn emit_share_owned<...>(...) -> Result<BasicValueEnum, CodegenError> {
    Err(unsupported("Shared::wrap(own) codegen — inkwell corps not yet emitted"))
}
pub(in crate::hir_codegen) fn emit_try_unwrap<...>(...) -> Result<BasicValueEnum, CodegenError> {
    Err(unsupported("Shared::try_unwrap codegen — inkwell corps not yet emitted"))
}
```

Le dispatcher route bien `HirExprKind::ShareOwned` / `TryUnwrapShared` vers ces fonctions (`expr/dispatcher.rs:116-117`), et la dispatch sema existe (`method.rs:31-38`). **Donc** `Shared::wrap` / `Shared::try_unwrap` **passent sema mais ne produisent aucun binaire** — `CodegenError::Unsupported`.

**Pourquoi c'est S1.** Sans borrow checker, le **seul** outil *sûr* pour la durée de vie (« la zone reste vivante tant qu'un handle vit ») est le refcount `Shared<T>` + la reprise `Shared → own` via `try_unwrap`. Tant que ces deux transitions ne sont pas émises, la sûreté temporelle de la surface repose **uniquement** sur la discipline humaine et l'escape analysis function-local. La pièce maîtresse du modèle est absente du binaire.

---

### U-004 — Les buffers stdlib sont sûrs *par preuve humaine*, pas par l'outil (S2, VÉRIFIÉ)

**Inventaire (vérifié).** 46 occurrences `unsafe` dans la surface, concentrées : `encoding.axle` (17), `text.axle` (14), `io.axle` (13), `mem.axle` (1), `collections.axle` (1).

**Motif type.** `encoding.axle:181-198`, `hexEncode` :

```axle
let buffer : i64 = 0;
unsafe { buffer = libc_malloc(srcLen * 2) as i64; }
...
while (pos < srcLen) {
    __putByte(buffer, pos * 2,     ...);   // pos*2     < srcLen*2  ✔ (preuve humaine)
    __putByte(buffer, pos * 2 + 1, ...);   // pos*2 + 1 < srcLen*2  ✔ (preuve humaine)
}
```

Le code **est** correct *en contexte* : la boucle est bornée par `srcLen`, donc l'écriture reste dans `srcLen*2` octets. Mais cette preuve est **dans la tête de l'auteur**, pas dans le compilateur. `__putByte` pris isolément est une arme chargée (U-002). Toute régression future de l'invariant de boucle déborde silencieusement. C'est du C, avec la discipline d'un humain.

---

### U-005 — Propager la longueur tue le spatial, pas le temporel (S2, VÉRIFIÉ par spec)

Même en adoptant une *slice* `(ptr, len)` (proposition de revue : « interdire le cast, n'emprunter qu'à une ressource, propager la longueur ») :

- **Spatial réglé** : `s[i]` borné par `s.len`.
- **Provenance réglée** : pas d'adresse fabriquée si le cast est banni.
- **Temporel NON réglé** : une slice empruntée peut survivre à la libération du propriétaire. `shared-refcount.md` est explicite — le refcount fort **ne casse pas les cycles** (fuite) et **il n'y a pas de `Weak<T>`** (header 16 o = `[strong | size]`, pas de slot faible). Et `flow-lattice.md` : « no region inference ; reference lifetimes are not tracked beyond the borrow's owning scope ». Donc l'emprunt qui s'échappe d'une fonction n'est pas suivi.

**Conclusion.** Sans borrow checker, seules deux options *sûres* coexistent : emprunt **non-échappant** (gratuit, à couvrir par escape analysis) ou co-possession **`Shared`** (atomique + cycle-leak). Il n'existe pas de troisième voie gratuite.

---

### U-006 — Renvoi audit soundness (S3, RENVOI)

Non re-vérifié ici ; déjà acté par `AUDIT_SOUNDNESS_SEMA_CODEGEN_2026-06-01.md` et toujours ouvert :

- **001** — `new T()` passé en `borrowed`/`mut` promu `StackAlloc`, rien n'interdit au callee de le retenir → dangling. Aucun *check d'escape d'emprunt* dans `hir_checks/ownership/`.
- **002** — `let b = a; f(a, b)` vers deux params `own` → `noalias` faux en IR (`abi-attributes.md` stampe `noalias` sur la base d'unicité non prouvée) → miscompilation potentielle.
- **004** — collapse d'origine `drop_insertion` couvre la *déclaration* mais pas la *réassignation* → double-free.

Ces trois-là interagissent avec la surface : `noalias` mal posé (002) est d'autant plus dangereux que `ptr` brut et aliasing ne sont pas contrôlés (U-001/U-002).

---

## 4. ARCHITECTURE CIBLE

Objectif : ramener la surface à « sûre par défaut, danger explicitement marqué *et vérifié* », sans réintroduire un borrow checker complet. Trois axes, dérivés directement de la discussion de revue.

### 4.1 Axe A — Rendre `unsafe` réel (ferme U-001/U-002)

1. **Marqueur HIR.** Introduire `HirStmtKind::UnsafeBlock(Box<HirBlock>)` (ou un drapeau `in_unsafe` propagé sur le scope). Le parser arrête de réduire `unsafe` à un `Block` nu.
2. **Gate sema.** Nouveau check `hir_checks/unsafe_gate.rs` : les opérations « brutes » ne sont légales **que** sous un scope `unsafe`. Opérations gated :
   - deref de `ptr<T>` (`*p`, `*p = v`),
   - cast `i64 → ptr<T>` et `ptr<T> → i64` (`type_ops.rs:213`),
   - appel d'une fn FFI `extern "C"` (à discuter — cf. 4.4).
3. **Code d'erreur.** Allouer `E0707 raw_op_outside_unsafe` (la plage E0700-E0706 est documentée comme « unimplemented features » ; E0707 est libre).
4. **Watchdog CI.** `tools/check_no_raw_ptr_outside_unsafe.sh` (ou un test `compile_fail`) qui prouve que la garantie tient — sinon U-001 réapparaît silencieusement.

> Effet : la propriété « le code dangereux est confiné et grep-able » devient **vraie**. C'est le prérequis de tout le reste.

### 4.2 Axe B — `Buffer` borné possédé pour les longues plages (ferme U-004)

La conclusion de revue (« autant passer directement un `Buffer` ») est la **bonne** : on supprime le pointeur brut du jeu plutôt que de le sécuriser.

- **Type.** Réutiliser `i8[]` / `u8[]` (tableau dynamique Axle), header `[capacity|length]` déjà spécifié (`dynamic-arrays.md`). Pas de nouveau type nécessaire pour le cas octets.
- **Réécriture stdlib.** `__putByte(buffer:i64, offset:i64, value)` → `buf[offset] = value as i8` sur un `i8[]`. Disparition des 17 `unsafe` d'`encoding.axle`, des 14 de `text.axle`, des 13 d'`io.axle` (à confirmer cas par cas — certains restent FFI, cf. 4.4).
- **Sûreté obtenue** : spatial (header), provenance (impossible de fabriquer un `i8[]`), et temporel *en grande partie* (propriétaire unique, free déterministe par `drop_insertion`, pas d'adresse qui s'échappe).
- **Perf.** Le coût est le bounds-check par accès. `bounds-analysis.md` documente déjà l'élision sur index prouvé pour `T[N]` ; **étendre l'élision aux `T[]` dynamiques** via plage d'induction (`for i of 0..buf.length`) ramène la perf au niveau de l'`unsafe` *sur les cas prouvables*. C'est l'item décisif (cf. plan §5).

### 4.3 Axe C — `Shared<T>` pour ce qui échappe + finir les transitions (ferme U-003/U-005)

- **Câbler `emit_share_owned` / `emit_try_unwrap`** (le squelette IR est décrit dans `transitions.md` : `axle_shared_alloc` + memcpy + stamp RTTI + `libc::free` pour wrap ; diamant `refcount_dec → branch == 1` pour try_unwrap). Sans ça, la sûreté temporelle reste théorique.
- **Règle d'usage.** `Buffer` qui **ne s'échappe pas** → `i8[]` emprunté, gratuit. `Buffer` qui **traverse un `spawn` / est stocké long-terme** → `Shared<i8[]>` (atomique, sûr). C'est le split `&[T]` / `Arc<[T]>` de Rust.
- **Limites à documenter** (ne pas masquer) : cycle-leak et absence de `Weak<T>`. Pour des buffers plats, sans objet.

### 4.4 Axe D — Couture FFI : la seule `unsafe` irréductible

`extern "C"` rend des `ptr` opaques (`language.md` § C interop : `ptr<T>` est *le pont FFI*). On ne peut pas l'éviter, mais on le **confine** :

- Une primitive unique `unsafe { slice_from_raw(ptr, len) }` (= `slice::from_raw_parts` de Rust) : l'humain certifie une fois la validité+taille, et tout le code en aval redevient `i8[]` borné.
- `libc_malloc` / `libc_free` restent derrière `unsafe`, encapsulés dans des constructeurs/destructeurs de `Buffer` prouvés une fois.

### 4.5 Casts « safe » (complément)

- **Garder** le `as` numérique : déjà à moitié sûr (float→int rejeté E0001 → `Math::round`/`truncToInt` ; ÷0 littérale E0019).
- **Bannir** hors `unsafe` : `i64 → ptr<T>`, `ptr<T> → i64`.
- **Remplacer** les conversions risquées par des opérations nommées vérifiées : `Buffer.toString()` / `Buffer.fromString(s)` faisant la copie bornée en interne (au lieu de `buffer as ptr` + `stringFromBytes`).

---

## 5. PLAN DE MIGRATION ORDONNÉ

Légende effort : **S** ≤ 1 j, **M** 1-5 j, **L** 1-2 sem, **XL** > 2 sem.

| Ordre | Action | Axe | Effort | Débloque | Risque |
|---|---|---|---|---|---|
| 1 | `HirStmtKind::UnsafeBlock` + propagation `in_unsafe` sur scope | A | M | tout le reste | faible |
| 2 | `hir_checks/unsafe_gate.rs` + `E0707` + sample `compile_fail` | A | M | U-001/U-002 | **moyen** (peut casser des `.axle` existants → migration §3) |
| 3 | `tools/check_no_raw_ptr_outside_unsafe.sh` | A | S | tripwire | faible |
| 4 | Élision bounds-check sur `T[]` dynamique (plage d'induction) | B | M | perf de la migration `Buffer` | moyen (soundness de l'élision — un faux positif = OOB) |
| 5 | Réécrire `encoding.axle` en `i8[]` (module pilote, 17 `unsafe` → 0) | B | M | preuve de concept | faible |
| 6 | Idem `text.axle` (`StringBuilder`) + `io.axle` | B | L | gros des `unsafe` | moyen |
| 7 | Câbler `emit_share_owned` / `emit_try_unwrap` (codegen réel) | C | L | U-003, sûreté temporelle | **élevé** (memcpy + refcount + free, soundness critique) |
| 8 | `slice_from_raw` + encapsulation FFI (`Buffer.fromRaw`) | D | M | confinement FFI | moyen |
| 9 | Casts nommés vérifiés (`Buffer.toString`/`fromString`) | D | S | retrait `buffer as ptr` | faible |
| 10 | Reprise des constats soundness 001/002/004 (escape-check d'emprunt) | (renvoi) | XL | U-006 | élevé |

**Chemin critique minimal pour clore le verdict surface :** 1 → 2 → 3 (ferme U-001/U-002), puis 7 (ferme U-003). Les axes B/D sont la *réduction de surface* qui rend la migration vivable, pas un prérequis de sûreté.

---

## 6. PRÉ-REQUIS & DÉPENDANCES CACHÉES

- **`T[]` générique « dégrade »** (roadmap `remaining.md` §3.2) : `vec_generic_unsafe_ptr.axle` n'utilise `ptr<T>` brut *que parce que* les collections sur `T` arbitraire n'ont pas de tableau générique fonctionnel. L'axe B sur **octets concrets** (`i8[]`/`u8[]`) n'a pas ce blocage et peut démarrer immédiatement ; l'axe B générique attend la mono des types tableau.
- **Soundness 002 (`noalias`)** doit être traitée *avant ou avec* l'axe A : tant que l'aliasing n'est pas contrôlé, ouvrir/restreindre `ptr` ne suffit pas à empêcher la miscompilation.
- **L'élision bounds-check (action 4)** est soundness-critique : un seul faux positif expose un OOB. À gater par preuve formelle de plage, pas par heuristique.

---

## 7. TRIPWIRES & INVARIANTS À POSER

1. `unsafe` **doit** porter un effet sémantique (marqueur HIR) — sinon U-001 régresse. Test : un deref `*p` hors `unsafe` **doit** échouer (`E0707`).
2. `i64 → ptr<T>` et `ptr<T> → i64` **doivent** être refusés hors `unsafe`. Sample `compile_fail` dédié.
3. Après migration `Buffer`, `grep -rn "as ptr" crates/*/axle` **doit** ne renvoyer que des sites sous `unsafe` à la couture FFI. Watchdog dédié.
4. Une fois `emit_share_owned`/`emit_try_unwrap` câblés, retirer le `unsupported(...)` et ajouter un sample `compile_pass` end-to-end (wrap → try_unwrap → réutilisation `own`).
5. Documenter explicitement, dans `philosophy.md`, ce que la surface **ne** garantit **pas** : aliasing mutable, use-after-free temporel hors `Shared`, cycle-leak. La franchise est déjà l'usage du dépôt — la maintenir.

---

## 8. ANNEXE — Tableau « avant → après »

| Aujourd'hui (VÉRIFIÉ) | Cible |
|---|---|
| `unsafe { }` = bloc nu, zéro effet (`parser:47`) | `HirStmtKind::UnsafeBlock` + gate sema `E0707` |
| `addr as ptr<i8>; *p = v` accepté hors `unsafe` | refusé hors `unsafe` ; encapsulé dans `slice_from_raw` à la FFI |
| `__putByte(i64, offset, v)` + 17 `unsafe` (`encoding.axle`) | `buf[offset] = v` sur `i8[]`, 0 `unsafe`, borné + élidé sur preuve |
| `Shared::wrap` / `try_unwrap` → `CodegenError::Unsupported` | corps inkwell émis ; sûreté temporelle réelle |
| Sûreté = preuve humaine (boucles `pos*2 < srcLen*2`) | Sûreté = vérification outil (header + élision) |
| Confinement du danger : **faux** | Confinement : **vrai** (grep `unsafe` = exhaustif) |

---

## 9. CONCLUSION

La surface Axle annonce, par son vocabulaire (`unsafe`, `ptr<T>`, `Shared<T>`), un modèle « sûr par défaut, danger marqué ». **Trois faits vérifiés contredisent cette annonce** : `unsafe` est cosmétique (U-001), le write arbitraire est trivialement atteignable (U-002), et l'unique mécanisme de sûreté temporelle sans borrow checker est un stub (U-003). La voie de réparation n'exige pas un borrow checker : (A) rendre `unsafe` réel, (B) remplacer les pointeurs bruts par des `Buffer` bornés possédés sur les longues plages, (C) finir les transitions `Shared`, (D) confiner la seule `unsafe` irréductible à la couture FFI. C'est exactement la trajectoire que la discussion de conception a fait émerger, et elle s'aligne sur la migration « native → Axle » déjà inscrite au roadmap. Le travail est en grande partie **soustractif** (retirer du `ptr` brut, marquer le danger), pas une réécriture du langage.

**Verdict : NON aujourd'hui ; OUI atteignable via le chemin critique 1 → 2 → 3 → 7.**
