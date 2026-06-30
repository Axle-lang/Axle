# Sûreté mémoire & modèle de cleanup — `sema` / `codegen`

> **Date** : 24 juin 2026
> **Rapport** : 05 / 06 — la consigne « aucune merde à propos de la mémoire, des pointeurs ». Recense les double-free / fuites latents, propose un **modèle de cleanup unique**, et précise comment le kernel L0 verrouille l'absence de pointeurs bruts.
> **Sévérités** : **S1** sûreté-mémoire (crash / corruption) · **S2** fuite déterministe.
> **Contrainte** : iso-sémantique. Le contrat *sema décide, codegen transcrit* est respecté : toute décision de libération est un **stamp sema** lu par codegen.

---

## Légende

```
  SEMA (décide)  ──▶  stamp posé sur le HIR        CODEGEN (transcrit)  ──▶  émet la libération
  ◆  foyer unique de décision          ✗  trou actuel (fuite / double-free conditionnel)
  ✓  contrat gardé par construction
```

---

## 0. État d'entrée — ce qui est déjà sûr

```
  .unwrap() / panic! en production  ............... 0
  raw pointer hors unsafe (.axle)  ................ 0  (check_no_raw_ptr_outside_unsafe.sh ✓)
  double-free tripwire (corpus integration)  ...... vert sur HEAD
  EmitState anti-leak  ............................ assert_per_function_state_clean (piles LIFO)
  freeze IdTable / mcg.functions  ................. gardé (FunctionId stable entre pass 2 et 3)
```

La sûreté mémoire **de base** est bonne. Les trois findings ci-dessous sont des **fragilités
conditionnelles** : sûres *aujourd'hui* parce qu'une hypothèse externe tient, mais qui
basculeront en bug si cette hypothèse change. C'est exactement la « merde mémoire » à supprimer
*avant* qu'elle ne survienne.

---

## 1. [S1-latent] `synth_dtor` libère les champs **hérités**

### 1.1 Source

`crates/axle_sema/src/hir_builder/synth_dtor.rs:237-244` (commentaire-garde **dans le code**) :

```
fields est la layout APLATIE base-first (prepend_base_fields), donc ce dtor libère
aussi les champs hérités d'une sous-classe. SÛR seulement tant que codegen ne chaîne
jamais base→derived (vérifié : aucun site d'appel de dtor de base dans axle_codegen).
Si codegen chaîne un jour les dtors de base, les champs hérités sont libérés DEUX FOIS
→ double-free.
```

### 1.2 Nature

Double-free **conditionnel**. La sûreté repose sur une propriété *non exprimée dans le type*
(« codegen ne chaîne pas les dtors »). Le jour où une feature d'héritage multi-niveau ajoute le
chaînage, le double-free apparaît sans qu'aucun test ne le réclame. C'est une bombe à
retardement documentée — la pire forme de dette mémoire (silencieuse jusqu'au déclenchement).

### 1.3 Correction — chacun libère ses propres champs, chaîne la base

```
  AVANT                                            APRÈS  ◆
  free(tous les champs aplatis base-first)         free(champs PROPRES seulement)
    sûr ssi codegen ne chaîne pas ✗                  + appel explicite du dtor de base
    double-free si chaînage ajouté                   contrat « chacun libère les siens » ✓

  fn synth_dtor_for_class(class)
    ├─ fn own_field_range(class) = [base_len..]      base_len = field_layouts[base].len()
    ├─ free(fields[ own_field_range ])               ← champs PROPRES uniquement
    └─ emit_super_dtor_call(base)                     ← chaînage explicite, récursif jusqu'à la racine
```

Le préfixe hérité a une **longueur connue** (`field_layouts[base]`). Libérer `fields[base_len..]`
et émettre `super.__dtor()` rend le double-free **non-représentable** quel que soit l'avenir du
chaînage. Le contrat passe de « sûr par accident » à « sûr par construction ».

---

## 2. [S2] Fuite de slot owned-FFI-string par itération de boucle

### 2.1 Source

`crates/axle_codegen/src/hir_codegen/ctx/cleanup` + `stmt/break_continue.rs` / `stmt/var_decl.rs`
(champs `owns_ffi_string`). Un slot owned-FFI-string est libéré **une fois par itération** alors
que sa portée est la boucle entière.

### 2.2 Nature

Fuite **déterministe**, proportionnelle au nombre d'itérations (pas un crash, mais une
consommation mémoire qui croît linéairement — inacceptable pour un usage prod / serveur).

### 2.3 Correction — la portée du slot = la boucle, stampée par sema

```
  SEMA (décide)  ◆
    fn stamp_loop_owned_string_scope(loop)   portée du slot = boucle, pas itération
  CODEGEN (transcrit)
    fn emit_unwind_cleanup(cg, Loop)         libère UNE fois en SORTIE de boucle
```

---

## 3. [S2] Fuite des locals possédés sur l'unwind d'`await`

### 3.1 Source

`async_lowering` : `await_op` passe `call_id: None`, donc le `CallIdCollector` ne stampe pas les
nœuds `Await`. Sur le chemin d'unwind déclenché par un `await` qui propage une exception, les
locals possédés en vol ne sont pas libérés.

### 3.2 Nature

Fuite sur **chemin d'erreur asynchrone** — d'autant plus pernicieuse qu'elle ne se manifeste que
lorsqu'une exception traverse un `await`, donc rarement testée.

### 3.3 Correction — stamper l'edge d'unwind de l'await

```
  SEMA (décide)  ◆
    fn stamp_await_call_id(await_node)   await_op reçoit un call_id RÉEL (≠ None)
      └─ CallIdCollector stampe le nœud Await ⇒ codegen connaît l'edge d'unwind
  CODEGEN (transcrit)
    fn emit_unwind_cleanup(cg, Await)    libère les locals possédés via l'edge stampé
```

---

## 4. La cause de fond commune — un contrat de cleanup éparpillé

Les trois trous partagent **une** cause : le contrat de libération n'est porté par **aucune
structure unique**. Il est réparti entre sema (qui stampe : `owns_ffi_string`, dtors, drops) et
codegen (qui émet : `emit_free`, `emit_drop_*`), avec des **trous aux jointures** — héritage
(§1), boucle (§2), await (§3).

```
  ACTUEL — décision dispersée                       CIBLE — un foyer de décision  ◆
  ───────────────────────────                       ──────────────────────────────
  synth_dtor décide (champs aplatis) ✗              fn stamp_cleanup_edges(program)   ◆ UNE passe sema
  owns_ffi_string décidé ailleurs ✗                   ├─ stamp_own_field_dtor(class)    (§1)
  await call_id = None ✗                              ├─ stamp_loop_owned_string_scope  (§2)
  → trous aux jointures                               └─ stamp_await_call_id            (§3)
                                                    codegen : fn emit_unwind_cleanup(edge)
                                                      transcrit l'edge stampé, ne décide rien   ✓
```

`stamp_cleanup_edges` devient une **passe `axle_sema_pass`** ordonnée dans la table (rapports
02 / 03), foyer unique des trois stamps. Codegen ne fait que transcrire l'edge — contrat
fondateur respecté.

---

## 5. Arbre d'appel du modèle de cleanup (cible)

```
SEMA                                                CODEGEN
────                                                ───────
fn synthesize_destructors()                         fn emit_drop_owned_object(cg, obj)        [stmt dispatcher]
  └─ fn synth_dtor_for_class(class)                   ├─ fn emit_drop_own_fields(cg, class)   ◆ champs PROPRES
       ├─ fn own_field_range(class) = [base_len..]    └─ fn emit_super_dtor_call(cg, base)    ◆ chaînage explicite
       └─ free(champs PROPRES)  ◆

fn stamp_cleanup_edges(program)   ◆ UN endroit       fn emit_unwind_cleanup(cg, edge)
  ├─ stamp_loop_owned_string_scope(loop)               ├─ Loop  : libère en sortie de boucle   (§2) ✓
  └─ stamp_await_call_id(await)                         └─ Await : libère via l'edge stampé     (§3) ✓
```

---

## 6. Tests de régression à écrire (filets nommés)

Chacun est un `compile_pass` exécuté sous `cargo test -p axle_cli --test integration` (un
double-free s'y voit comme `exit None` / `SIGSEGV`).

```
  test_synth_dtor_frees_inherited_field_exactly_once     (double-free §1)
  test_await_unwind_frees_owned_locals                   (fuite asynchrone §3)
  test_loop_owned_string_freed_once_on_exit              (fuite par itération §2)
```

---

## 7. Le kernel L0 et les pointeurs bruts

La consigne « aucune merde de pointeurs » s'applique aussi aux crates à extraire. Verrous :

```
  axle_sema_pass      : #![forbid(unsafe_code)]   — fn pointers, aucune arithmétique de pointeur
  axle_sema_dataflow  : #![forbid(unsafe_code)]   — collections safe, aucune indirection brute
  axle_codegen_llvm   : #![forbid(unsafe_code)]   — n'expose que des opérations LLVM safe ; les GEP
                        généraux (inkwell-unsafe) RESTENT côté codegen, confinés (8 sites)
```

`axle_codegen_llvm` n'expose **pas** de `gep` brut générique : il fournit `struct_gep` (safe) ;
les rares `in_bounds_gep` (8 sites) restent dans codegen, là où le contexte HIR justifie
l'opération. Le kernel bas niveau ne propage donc aucune surface de pointeur brut.

---

## 8. Synthèse

| # | Finding | Sév. | Source | Correction | Garde |
|---|---|---|---|---|---|
| §1 | synth_dtor libère champs hérités | **S1-lat** | synth_dtor.rs:237 | champs propres + chaînage base | `own_field_range` + test |
| §2 | fuite owned-ffi-string par itération | **S2** | ctx/cleanup, var_decl | portée = boucle (stamp sema) | test régression |
| §3 | fuite locals sur unwind await | **S2** | async_lowering (call_id:None) | stamp call_id de l'await | test régression |
| — | contrat cleanup éparpillé | cause | sema+codegen | `stamp_cleanup_edges` (1 passe) | foyer unique ◆ |

---

## 9. Conclusion

La sûreté mémoire de base est bonne (zéro unwrap/panic, zéro raw-ptr hors unsafe, tripwire
double-free vert). Mais trois fragilités **conditionnelles** subsistent, toutes dues à un
contrat de libération **éparpillé** entre sema et codegen avec des trous aux jointures. La
correction est structurelle : un **foyer unique** de décision (`stamp_cleanup_edges`, une passe
`axle_sema_pass`) qui stampe les trois edges, codegen se contentant de transcrire. Le double-free
de `synth_dtor` devient non-représentable (champs propres + chaînage explicite), les deux fuites
sont fermées par un stamp de portée, et trois tests de régression nommés verrouillent le tout.
Le kernel L0 (`#![forbid(unsafe_code)]` sur les trois crates) garantit qu'aucune surface de
pointeur brut n'est introduite par l'extraction.
