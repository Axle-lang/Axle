# Audit — `axle_codegen::hir_codegen::runtime` (déclaration runtime, AbiResolver, C-ABI)

**Périmètre.** `crates/axle_codegen/src/hir_codegen/runtime/{mod.rs, call_builder.rs, synchronized.rs}`, plus le point de déclaration partagé `ProgramCodegen::declare_runtime_fn` (`ctx/program_codegen.rs`), le `AbiResolver` (`abi_resolver.rs`) et le shim d'attributs (`ctx/runtime_attrs.rs`). Lecture croisée de tous les appelants de `RuntimeCall` et confrontation aux signatures réelles côté `axle_runtime`.

**Thématique.** Déclaration des fonctions runtime, résolution ABI, conformité des signatures C-ABI, sûreté du chemin `declare → build_call`.

**Sévérité dominante.** S2 — une lacune structurelle (absence de vérification de type sur la déclaration idempotente) qui peut transformer une divergence de signature en IR corrompu silencieux ; pas de S1 actif (le périmètre est sain côté sûreté mémoire pure).

**Risque de régression des corrections proposées.** Faible. La correction principale (durcir `declare_runtime_fn`) est une garde additionnelle qui ne change aucun chemin nominal ; les autres sont des durcissements iso-sémantiques (diagnostic au lieu de silence) ou de la dette de tests.

---

## Ce qui est SAIN (à ne pas « corriger »)

Avant les findings, calibrage honnête pour éviter une correction destructrice :

- **CONV-005 respecté intégralement.** Aucun symbole ABI inline dans le périmètre. Tout passe par `axle_common::abi::symbol::*` (`PANIC_MSG`, `PANIC_OOB`, `MUTEX_LOCK`, `MUTEX_UNLOCK`, `THROW`, `ARENA_*`, `SHARED_*`, …). Le `AbiResolver` n'a aucun fallback codé en dur : une clé inconnue renvoie `Err(internal_err(...))` (`resolve_runtime`, `abi_resolver.rs:81`), un rôle non enregistré aussi (`resolve_internal:42`). Excellent.
- **CONV-006 respecté.** Tous les labels LLVM passent par `crate::labels::LL_*` ; pas de `format!("…")` de label au site.
- **CONV-021/023 respectés au sens strict.** Pas de `panic!`/`unreachable!`/`todo!`, pas de `.unwrap()` nu (un seul `unwrap_or_default()`, voir Finding 4). Les chemins faillibles propagent via `?`.
- **Signatures confrontées au runtime — cohérentes** sur tous les symboles examinés :
  - `__axle_throw(ptr, i32)` ↔ `RuntimeReturn::Void + arg_ptr + arg(i32)` (throw.rs:168, unwind.rs:103, runtime `slot.rs:80` `(*mut u8, u32)`). Les deux sites THROW sont identiques entre eux → pas de collision de type.
  - `axle_panic_oob(i64, i64)` ↔ `arg_int(idx_i64) + arg_int(len_v)` (gep.rs:256-277, runtime `panic.rs:92`). Les deux opérandes sont bien des i64 (`load_dynamic_array_len` charge en i64, le sext de l'index est en i64).
  - `axle_arena_mark() -> u64` ↔ `RuntimeReturn::Basic(i64)` (arena_inline.rs:158).
  - `axle_mutex_lock/unlock(*const c_void)` ↔ `arg_ptr` (synchronized.rs, cleanup/dispatch.rs:29, runtime `mutex.rs:127/171`).
  - `axle_refcount_decrement(*mut u8) -> i32` ↔ `RuntimeReturn::Basic(i32)` (refcount.rs:77, runtime `refcount.rs:207`).
- **Le contrat noreturn est géré correctement.** `axle_panic_msg`/`axle_panic_oob`/`axle_unhandled_exception` renvoient `!` côté runtime mais sont déclarés `Void` côté codegen, suivis d'un `build_unreachable()` explicite (`emit_panic_msg:175`, `emit_oob_guard:225`). C'est l'idiome correct : LLVM modélise le « diverge » par le `unreachable` placé derrière l'appel.
- **Sûreté mémoire du périmètre.** Aucun `unsafe`, aucun deref, aucun cast de pointeur brut, aucune arithmétique de pointeur ici. Le module ne fait qu'émettre de l'IR. Le seul flux pointeur (`emit_panic_msg`) interne une chaîne `\0`-terminée dédupliquée via `cstring_cache` puis la passe au runtime, dont le `axle_panic_msg` borne la lecture à 4096 octets (`panic.rs:61`) — pas de walk non borné. Sain.
- **Équilibre de la pile de cleanup dans `synchronized`.** Le pop inconditionnel avant la propagation du `body_result?` (synchronized.rs:40-42) est correct et bien commenté : il évite qu'une `Err` du corps laisse une frame `MutexUnlock` orpheline. Bonne défense.

---

## Findings

### Finding 1 — `declare_runtime_fn` renvoie la fonction cachée SANS vérifier que le type déclaré coïncide (drift de signature silencieux)

**Le fait.**
```rust
// ctx/program_codegen.rs:311
pub(in crate::hir_codegen) fn declare_runtime_fn(
    &mut self,
    symbol: &str,
    fn_ty: inkwell::types::FunctionType<'ctx>,
) -> inkwell::values::FunctionValue<'ctx> {
    if let Some(f) = self.mcg.module.get_function(symbol) {
        return f;                       // <-- fn_ty IGNORÉ si déjà déclaré
    }
    let fn_val = self.mcg.module.add_function(symbol, fn_ty, None);
    apply_runtime_purity_attrs(self.context, symbol, fn_val);
    fn_val
}
```
La déclaration est idempotente *par nom uniquement*. Si deux sites appellent `RuntimeCall::new(cg, symbol::X, …)` avec des `fn_ty` différents (nombre/type d'arguments ou type de retour distincts), le **second site obtient le `FunctionValue` du premier**, mais `build_call` (`call_builder.rs:120`) construit l'appel contre la signature stockée — pas celle que le site croit utiliser.

**Pourquoi c'est un risque ou un bug.**
Aujourd'hui tous les sites d'un même symbole sont cohérents (vérifié manuellement, cf. section SAINE), donc le bug est **latent**, pas actif. Mais c'est précisément le genre de drift que le contrat « sema décide, codegen transcrit » cherche à rendre impossible : un futur site qui déclare `symbol::THROW` avec, disons, `(ptr) -> void` au lieu de `(ptr, i32) -> void` ne produirait **aucune erreur de compilation**. inkwell construirait l'appel avec un nombre d'arguments incohérent → soit assertion inkwell en `--debug`, soit IR invalide rattrapé seulement par `module.verify()` (qui n'est pas dans le build AOT par défaut, cf. note mémoire « fuzzing_verify_gate »), soit, pire, un appel qui passe le mauvais nombre d'arguments en registre et corrompt la pile à l'exécution. C'est un canal de drift exactement analogue à CONV-005, mais sur la *forme* du symbole plutôt que sur son *nom*.

**Correction / durcissement proposé (iso-sémantique).**
Sur le chemin cache-hit, comparer le type de la fonction existante à `fn_ty` et renvoyer une erreur typée en cas de divergence, au lieu de renvoyer silencieusement l'ancienne. Comme `declare_runtime_fn` renvoie aujourd'hui un `FunctionValue` nu (pas un `Result`), deux options iso-sémantiques :
- (a) en `debug_assert_eq!(f.get_type(), fn_ty, …)` — capte le drift en développement/CI sans coût release et sans changer la signature publique. C'est l'option minimale, alignée sur l'esprit CONV-027 (`assert!` runtime pour un contrat write-once).
- (b) plus robuste : faire renvoyer `Result<FunctionValue, CodegenError>` et propager via `?` dans `RuntimeCall::build`. Le diagnostic vit déjà dans `error::msg` (ajouter `runtime_signature_conflict(symbol)`). Coût : toucher la signature de `declare_runtime_fn` et de `build`/`build_basic`. Reste iso-sémantique (chemin nominal inchangé, seule une situation aujourd'hui impossible devient une `Err` propre au lieu d'un comportement indéfini).

Recommandation : (a) au minimum immédiatement (zéro risque), (b) si on veut fermer le canal façon CONV. **Sévérité : S2.**

---

### Finding 2 — Retour `bool` runtime déclaré `i1` côté codegen : conformité C-ABI implicite, non documentée

**Le fait.**
```rust
// exceptions/post_call_check.rs:33,45-51
let bool_ty = cg.context.bool_type();           // i1
...
let has_exc = RuntimeCall::new(cg, symbol::HAS_EXCEPTION,
        RuntimeReturn::Basic(bool_ty.into()))   // déclare un retour i1
    .build_basic(...)?.into_int_value();
```
Côté runtime :
```rust
// axle_runtime/src/exception/slot.rs:35
pub unsafe extern "C" fn axle_has_exception() -> bool { ... }
```
Rust `bool` sous `extern "C"` est **ABI-équivalent à un `i8`** (un octet, valeurs 0/1) dans la convention d'appel, pas à un `i1`. Codegen déclare le retour comme `i1`.

**Pourquoi c'est un risque ou un bug.**
Observationnellement correct *aujourd'hui* car le runtime renvoie toujours exactement 0 ou 1 (`is_some()`), donc le bit de poids faible lu via i1 est le bon. Mais c'est une conformité ABI **fortuite, non garantie par contrat** : si une révision runtime renvoyait un `bool` via un chemin qui laisse des bits hauts non nuls dans le registre de retour (improbable pour un `bool` Rust, mais possible si quelqu'un passe un jour à `-> u8`/`-> i32` côté runtime sans synchroniser le codegen), la troncature i1 lirait silencieusement le mauvais bit. C'est le même angle mort que Finding 1 (forme de signature non verrouillée), restreint au retour `bool`.

**Correction / durcissement proposé (iso-sémantique).**
Deux voies, toutes deux iso-sémantiques tant que le runtime renvoie 0/1 :
- documenter explicitement l'invariant au site (« le runtime renvoie un `bool` canonique 0/1, lu comme i1 ; tout passage à un type de retour plus large doit synchroniser cette déclaration ») — coût nul, ferme la dette de connaissance.
- ou déclarer le retour en `i8` (`context.i8_type()`) puis `build_int_truncate` vers i1 pour la branche conditionnelle — strictement conforme à l'ABI Rust `bool`. Plus lourd, change l'IR émis (donc à vérifier contre les samples), mais supprime la dépendance à la canonicité.

Recommandation : voie documentation (S4) sauf si on veut la stricte conformité (alors S3). **Sévérité : S3** (dette de robustesse ABI latente).

---

### Finding 3 — `RuntimeCall::arg_int` infère le type d'argument depuis la valeur, sans le confronter à la signature runtime attendue

**Le fait.**
```rust
// call_builder.rs:89
pub(in crate::hir_codegen) fn arg_int(self, v: inkwell::values::IntValue<'ctx>) -> Self {
    let ty = v.get_type();              // <-- type = celui de la VALEUR fournie
    self.arg(BasicMetadataValueEnum::IntValue(v), BasicMetadataTypeEnum::IntType(ty))
}
```
La largeur entière de l'argument déclaré est dictée par la valeur passée par l'appelant, pas par la signature C que le runtime implémente. `declare_runtime_fn` construit ensuite `fn_ty` à partir de ces `arg_tys` (call_builder.rs:116-117).

**Pourquoi c'est un risque ou un bug.**
Pour les allocateurs runtime, l'argument taille est un `usize` (`axle_arena_allocate(size: usize)`, `axle_shared_alloc(size: usize)` — runtime `arena.rs:404`, `refcount.rs:124`). Sur cible 64 bits `usize == i64`, et les sites passent bien un i64 (`arg_int(mark)`, `sizeof(T)` en i64), donc cohérent aujourd'hui. Mais le mécanisme **ne garde rien** : un appelant qui passerait par mégarde un i32 (par ex. un compteur étroit non étendu) déclarerait le symbole avec un argument i32, et — combiné au Finding 1 — soit déclencherait une collision de type silencieuse si le symbole est déjà déclaré, soit déclarerait une signature i32 que le runtime lit comme un i64 (lecture de 4 octets de pile non initialisés en poids fort sur la convention d'appel). C'est le maillon qui rend Finding 1 exploitable en pratique : la largeur d'argument n'est jamais ancrée à la vérité runtime.

**Correction / durcissement proposé (iso-sémantique).**
L'ancrage propre serait que `RuntimeCall` connaisse la signature canonique de chaque symbole (une table `symbol → (arg_tys, ret)` dérivée d'`axle_common::abi`), et que `build` valide les `arg_tys` fournis contre elle. C'est un refactor non trivial. À court terme, iso-sémantique et suffisant : le `debug_assert` du Finding 1 capte mécaniquement toute largeur d'argument incohérente dès qu'un symbole est touché par ≥2 sites. Pour les allocateurs, ajouter au site (et non dans `arg_int`) un `debug_assert!` que la valeur taille est bien `i64`/`ptr_sized` reste local et clair. **Sévérité : S3** (dette structurelle ; pas de bug actif).

---

### Finding 4 — `cleanup_stack.pop().unwrap_or_default()` masque une rupture d'invariant d'équilibre de pile

**Le fait.**
```rust
// runtime/synchronized.rs:41
let frame = cg.state.scopes.cleanup_stack.pop().unwrap_or_default();
```
On vient de `push(vec![Cleanup::MutexUnlock(lock_ptr)])` quelques lignes plus haut (ligne 30-33). Le `pop` est donc supposé toujours réussir. `unwrap_or_default()` retourne un `Vec` vide si la pile est vide.

**Pourquoi c'est un risque ou un bug.**
Si l'émission du corps (`dispatch_stmt::lower_block`) avait, par un bug, dépilé *notre* frame, le `unwrap_or_default()` renverrait un `Vec` vide → la boucle d'unlock de la branche fall-through (ligne 47-51) ne ferait rien → **mutex jamais déverrouillé sur le chemin nominal**, c'est-à-dire un deadlock latent, sans aucun diagnostic. CONV-021 bannit `unwrap()` ; `unwrap_or_default()` est toléré mais ici il transforme une violation d'invariant structurel (pile déséquilibrée) en silence comportemental. La règle « il est inconcevable de masquer une erreur » s'applique : un déséquilibre de la pile de cleanup est une erreur interne du compilateur, pas un cas nominal à absorber.

**Correction / durcissement proposé (iso-sémantique).**
Remplacer par une garde explicite qui signale l'invariant rompu sans paniquer :
```rust
let Some(frame) = cg.state.scopes.cleanup_stack.pop() else {
    return Err(internal_err(msg::cleanup_stack_unbalanced(/* contexte: synchronized */)));
};
```
Chemin nominal strictement identique (on a toujours poussé une frame, donc `Some` au cas normal) ; seul le cas aujourd'hui « impossible » devient une `Err` typée au lieu d'un deadlock silencieux. Iso-sémantique. Le message vit dans `error::msg`. **Sévérité : S3.**

---

### Finding 5 — Le module `runtime/` (call_builder + synchronized) n'a aucun test unitaire

**Le fait.** `grep` sur `#[test]` / `cfg(test)` dans `runtime/` : zéro. Les seuls tests proches sont ceux d'`abi_resolver.rs` (qui couvrent bien la résolution de symboles). Or `call_builder.rs` porte la machinerie partagée par **~20 sites runtime** (refcount, free, throw, arena, mutex, panic, OOB), et `emit_guard_with` encode un invariant subtil (profil de poids de branche + `@llvm.assume(!bad)` sur le bloc ok).

**Pourquoi c'est un risque ou un bug.**
CONV-032/033 : tout doit être testé (happy path + ≥1 cas d'erreur). Ici, aucune des propriétés porteuses n'est verrouillée par un test : (a) `build_basic` renvoie bien `Err(runtime_basic_call_returned_void)` quand le callee est `Void` ; (b) `emit_oob_guard`/`emit_runtime_guard` émettent bien `panic_bb` + `ok_bb` + `unreachable` + le `assume(!bad)` ; (c) `emit_panic_msg` déduplique via `cstring_cache` (deux appels même texte → même global). Une régression sur (c), par exemple, gonflerait silencieusement le module sans rien casser de visible. Le drift de signature du Finding 1 serait, lui aussi, capté par un test ciblé.

**Correction / durcissement proposé (iso-sémantique).** Ajouter un module `#[cfg(test)]` dans `call_builder.rs` (et un test `synchronized` au niveau intégration via un sample) couvrant au minimum : `build_basic` sur retour `Void` → `is_err()` ; dédup `cstring_cache` sur `emit_panic_msg` répété ; présence des deux basic blocks + `unreachable` après `emit_oob_guard`. Et, si Finding 1 est adopté en variante (b), un test « deux déclarations du même symbole avec `fn_ty` divergent → `Err` ». Aucun changement de comportement de production. **Sévérité : S3.**

---

### Finding 6 — `mutex_call` (synchronized.rs:55) duplique la forme « RuntimeCall void + arg_ptr + build » déjà répétée ailleurs

**Le fait.** `mutex_call` (synchronized.rs:55-64) émet exactement `RuntimeCall::new(cg, sym, Void).arg_ptr(p).build(label)?`. La même forme triviale est ré-ouverte au site dans `cleanup/dispatch.rs:29` (MUTEX_UNLOCK), `transitions.rs:76/141/202`, `free.rs`, etc. : « symbole void à un seul argument pointeur ».

**Pourquoi c'est un risque ou un bug.**
Pas un bug — dette mineure. Le module `call_builder` se présente comme le point unique de la forme « déclare-puis-appelle », et les raccourcis typés (`arg_ptr`, `arg_int`) existent justement pour ça ; mais le cas le plus fréquent (« primitive void à un pointeur ») n'a pas de raccourci terminal, si bien que chaque site ré-écrit `.arg_ptr(p).build(label)`. C'est de la répétition de bas bruit, pas de la divergence de comportement. À pondérer : un helper terminal trop spécifique (`call_void_ptr(cg, sym, p, label)`) pourrait masquer la lisibilité du shape au site.

**Correction / durcissement proposé (iso-sémantique).** Optionnel. Si on veut consolider, exposer dans `call_builder` un helper terminal `pub(in crate::hir_codegen) fn call_void_ptr(cg, sym, ptr, label) -> Result<(), CodegenError>` et router `mutex_call` + les sites strictement équivalents dessus. Strictement iso-sémantique (même IR). À ne faire que si la consolidation ne dégrade pas la lecture du shape ABI au site. **Sévérité : S4.**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité | Risque régression du fix |
|---|---------|---------------|-----|----------|--------------------------|
| 1 | `declare_runtime_fn` ignore `fn_ty` sur cache-hit → drift de signature silencieux possible | `ctx/program_codegen.rs:316` | Sûreté ABI / archi | **S2** | Faible (garde additionnelle) |
| 2 | Retour `bool` runtime (i8 ABI) déclaré `i1` côté codegen : conformité fortuite | `exceptions/post_call_check.rs:33,48` ↔ `runtime/exception/slot.rs:35` | Conformité C-ABI | S3 | Faible |
| 3 | `arg_int` infère la largeur depuis la valeur, non ancrée à la signature runtime | `runtime/call_builder.rs:89` | Sûreté ABI | S3 | Faible |
| 4 | `pop().unwrap_or_default()` masque un déséquilibre de cleanup-stack (deadlock latent) | `runtime/synchronized.rs:41` | Masquage d'erreur (CONV-021 esprit) | S3 | Nul (cas impossible → Err) |
| 5 | Aucun test unitaire pour `call_builder`/`synchronized` | `runtime/*.rs` | Lacune de tests (CONV-032/33) | S3 | Nul (ajout de tests) |
| 6 | Forme « void + arg_ptr + build » dupliquée (pas de raccourci terminal) | `runtime/synchronized.rs:55` + sites | Duplication / dette | S4 | Faible |

**Conclusion.** Le périmètre est globalement sain : SSOT ABI (CONV-005) et labels (CONV-006) parfaitement respectés, signatures runtime confrontées une à une et cohérentes, contrat noreturn correctement modélisé, zéro `unsafe`/deref/cast dans ce code. Le point de durcissement à plus haute valeur est le Finding 1 : ancrer la *forme* du symbole runtime (et pas seulement son nom) pour fermer le dernier canal de drift codegen↔runtime, idéalement par un `debug_assert_eq!` immédiat sur le cache-hit de `declare_runtime_fn`. Les Findings 2-4 sont des durcissements iso-sémantiques (diagnostic au lieu de silence) ; les Findings 5-6 de la dette de tests et de consolidation mineure.
