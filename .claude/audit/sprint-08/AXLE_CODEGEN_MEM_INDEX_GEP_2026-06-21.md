# Audit — `axle_codegen::hir_codegen::mem` + `mem/index/` (GEP / indexation / sûreté pointeur)

**Thématique** : sûreté mémoire de l'indexation (`arr[i]`), résolution du pointeur de base receiver, GEP scalaire vs `[0, i]` typé, lecture du fait stampé `idx_signedness` / `check` (CONV-001), garde de bornes, en-tête `[cap|len]` du tampon dynamique.

**Sévérité dominante** : S2 (un chemin `into_pointer_value()` non gardé qui peut paniquer ; quelques pertes de CSE et une troncature `u64→u32`). Aucun double-free / use-after-free / GEP de mauvaise signedness détecté.

**Risque de régression des corrections proposées** : faible. Toutes iso-sémantiques (remplacement d'un panic implicite par une erreur typée, déduplication de garde, élargissement d'un cast). Aucune ne touche au shape du GEP émis ni à la décision sema.

---

## Ce qui est SAIN (calibrage — ne pas « corriger »)

Avant les findings, l'essentiel du périmètre est correct et soigné ; le toucher serait destructeur :

- **Le contrat CONV-001 est respecté à la lettre.** `gep.rs` lit `idx_signedness` (ligne 74), `check` (ligne 156) et `static_buf_count` (ligne 121) — tous stampés par sema — au lieu de les re-dériver. Le commentaire ligne 71-73 documente explicitement « codegen reads the field rather than matching on the HIR shape ».
- **La signedness du GEP est correcte.** `KnownNonNeg → zext`, sinon `sext` (lignes 74-98). La garde de bornes `icmp uge` (gep.rs:262) couvre l'index négatif comme l'index trop grand en une seule comparaison non signée — un négatif `sext`'d devient un énorme non signé ≥ len. C'est l'idiome correct et il est testé (`checked_static_index_emits_bounds_guard`).
- **Le shape GEP est sûr.** Tableau inline statique `T[N]` → `[0, i]` sur `[N x T]` ; tout autre wrapper pointeur → `[i]` plat sur l'élément (gep.rs:120-140). La distinction static/dynamic (gep.rs:124-139) est précise et le commentaire avertit du danger du `[0 x T]` sur un tableau dynamique.
- **Le receiver pointeur est résolu sans aliasing.** `receiver_base_ptr` lit l'alloca du `Local`/`Param` directement pour que les écritures `arr[i] = …` atterrissent sur le slot d'origine (receiver.rs:18-25), et charge le pointeur de tas une seule fois par bloc via `cached_heap_pointer_payload` (receiver.rs:168-194), avec invalidation correcte du cache aux frontières d'aliasing.
- **`malloc_array` est défensif.** Garde `count > 0` au width source AVANT widening (malloc_array.rs:66-68, le commentaire explique pourquoi avant widening), arithmétique de taille via `@llvm.umul/uadd.with.overflow.i64` avec trap (emit_checked_total_bytes), match exhaustif sans `_` sur `HirAllocStrategy` (lignes 99-108) pour interdire un mismatch d'allocateur/désallocateur. Bien testé (5 tests de régression mémoire).
- **Tous les `unsafe` GEP portent un `// SAFETY:` concret et exact** (gep.rs:198, malloc_array.rs:285/317). Aucun `Span::dummy()` en prod, aucun symbole ABI / label / seuil inline (tout passe par `axle_common::abi`, `labels`, `limits`).

---

## Findings

### Finding 1 — `into_pointer_value()` non gardé sur un slot `Direct` : panic implicite si l'invariant casse

**Le fait.** Dans `receiver_base_ptr`, le receiver d'un index `Local`/`Param` dont le slot est `Direct` est converti en pointeur sans vérification :

```rust
// receiver.rs:39-47
HirExprKind::Local(id) => {
    let s = cg.resolve_local(*id, ctx_hint::INDEX_RECEIVER)?;
    match s {
        slot::LocalSlot::Alloca(alloca) => { … }
        slot::LocalSlot::Direct(v) => Ok(v.into_pointer_value()),   // ← panic si v n'est pas un pointeur
    }
}
HirExprKind::Param(id) => {
    …
    slot::ParamSlot::Direct(v) => return Ok(v.into_pointer_value()), // ← idem (receiver.rs:51)
    …
}
```

`BasicValueEnum::into_pointer_value()` (inkwell) est une conversion **non vérifiée** : elle panique si la valeur n'est pas un `PointerValue`. Le bras de repli générique du même `match`, lui, renvoie une erreur typée pour le cas non-indexable :

```rust
// receiver.rs:75-77
_ => Err(internal_err(msg::index_receiver_not_indexable(&receiver.ty))),
```

**Pourquoi c'est un risque.** L'invariant supposé est « un `Local`/`Param` indexé en slot `Direct` est toujours de type pointeur ». Il tient aujourd'hui (sema garantit qu'un receiver d'index est pointer-like/array, et un tableau inline `Direct` arrive comme `ArrayValue` via le bras `_`). Mais si une passe future place un agrégat by-value en registre dans un slot `Direct` indexable, le compilateur **panique** (crash sans diagnostic, l'unwind peut traverser la frontière FFI) au lieu de renvoyer une `CodegenError`. C'est exactement le panic implicite que CONV-021/023 proscrit, et l'asymétrie avec le bras `_` (qui, lui, renvoie une erreur typée) montre que le contrat d'erreur était voulu mais incomplet sur ce chemin.

**Correction proposée (iso-sémantique).** Remplacer la conversion brute par une conversion gardée qui retombe sur la même erreur typée que le bras `_`. Un helper sur `BasicValueEnum` (ou un `match` local) :

```rust
slot::LocalSlot::Direct(v) => match v {
    BasicValueEnum::PointerValue(p) => Ok(p),
    _ => Err(internal_err(msg::index_receiver_not_indexable(&receiver.ty))),
},
```

et symétriquement pour `ParamSlot::Direct`. Sémantique inchangée sur tout programme valide (l'invariant tient), mais un futur cas illégal devient une erreur de compilation propre au lieu d'un crash. À noter : le même `.into_int_value()` (gep.rs:49) et `.into_pointer_value()` (receiver.rs:144, Deref) reposent sur le même type d'invariant ; ils sont garantis par sema en amont et cohérents avec le reste du crate — je ne recommande PAS de les durcir tous (bruit), seulement le chemin `Direct` ci-dessus, parce qu'il a un repli typé voisin qui rend l'asymétrie incohérente.

**Sévérité : S2** (panic potentiel masquant une erreur ; pas déclenchable par un programme valide aujourd'hui).

---

### Finding 2 — La garde de bornes est émise AVANT le lookup du cache GEP : trap dupliquée sur accès répété

**Le fait.** Dans `compute_index_gep`, la garde `Checked` (gep.rs:156-166) est émise inconditionnellement, puis le cache GEP est consulté plus bas (gep.rs:195-197) :

```rust
if matches!(check, axle_hir::BoundsCheckPolicy::Checked) {
    …
    emit_bounds_trap(cg, idx_val, …)?;     // émis à CHAQUE appel
}
…
let key = GepCacheKey { base, index, elem_ty, two_index, struct_field: false };
if let Some(cached) = cg.cached_gep(key) {
    return Ok(cached);                      // ← le GEP est réutilisé, mais la trap a déjà été ré-émise
}
```

Pour `arr[i] = arr[i] + 1` (même bloc, même `i`), la passe émet **deux** blocs `icmp uge`/`axle_panic_oob`/continuation alors que le GEP est CSE'd en un seul.

**Pourquoi ce n'est PAS un bug de sûreté (mais une dette).** L'ordre actuel est en réalité *correct pour la sûreté* : si l'on déplaçait le lookup avant la trap, un accès `Elided` qui peuple le cache, suivi d'un accès `Checked` au même GEP, retournerait tôt et **sauterait la garde** — un OOB non trappé. L'ordre trap-puis-lookup l'évite. Le coût est donc une trap redondante (que LLVM CSE en partie ensuite), pas une faille — mais c'est de l'IR superflu (deux blocs de base + un appel runtime par accès répété) et une perte de CSE que le reste du module cherche justement à éliminer.

**Correction proposée (iso-sémantique).** Mémoriser, par bloc, les couples `(base SSA, index SSA, len)` déjà trappés (un petit `HashSet` à côté du `gep_cache`, vidé par `rotate_caches_for_current_block` comme les autres) et sauter `emit_bounds_trap` sur un hit. Cela préserve exactement la sémantique (la garde reste émise au premier accès, qui domine les suivants dans le même bloc) tout en supprimant la trap dupliquée. À défaut, documenter explicitement que la trap-avant-cache est volontaire pour ne pas régresser en F2 — le commentaire actuel n'explique pas l'ordre.

**Sévérité : S3** (dette / IR superflu ; pas de problème de correction).

---

### Finding 3 — Troncature `static_buf_count: u64 → u32` à la synthèse du type `[N x elem]`

**Le fait.** Le type LLVM `[N x elem]` synthétisé pour un tampon de tas à compte constant est construit avec un cast tronquant :

```rust
// gep.rs:170-180
} else if let Some(n) = static_buf_count {        // n : u64
    …
    elem_storage.array_type(n as u32).as_basic_type_enum()   // ← n as u32 tronque silencieusement
}
```

`static_buf_count` est un `u64` (`axle_hir/src/program/binding.rs:133`). `ArrayType::array_type` prend un `u32`. Pour `n > u32::MAX`, le `as u32` enroule. La garde de bornes, elle, utilise le `n` complet (`const_int(n, false)`, gep.rs:161), donc le trap reste correct ; seul le *type-source du GEP* serait sous-dimensionné.

**Pourquoi c'est un risque (latent, ténu).** Le GEP `[0, i]` ne dépend du `N` du type que pour le raisonnement `inbounds` de LLVM. Un `N` tronqué (p.ex. `n = 2^32` → `0`) donnerait `[0 x elem]`, et un `inbounds` sur un tableau de taille 0 marque tout index > 0 comme UB pour LLVM → optimisations potentiellement dangereuses sur ce cas. Un tableau inline statique de > 4 milliards d'éléments est invraisemblable (sema/limits le rejetterait bien avant), donc c'est un risque de robustesse, pas un bug atteignable.

**Correction proposée (iso-sémantique).** Saturer ou refuser proprement plutôt que tronquer silencieusement :

```rust
let n_u32 = u32::try_from(n)
    .map_err(|_| internal_err(msg::array_count_exceeds_llvm_limit(n)))?;
elem_storage.array_type(n_u32).as_basic_type_enum()
```

(message à ajouter dans `error::msg`). Sémantique inchangée pour tout `n ≤ u32::MAX` (tous les cas réels) ; un `n` impossible devient une erreur typée au lieu d'un type sous-dimensionné.

**Sévérité : S4** (latent, non atteignable en pratique ; durcissement de robustesse).

---

### Finding 4 — `Checked` + receiver pointeur sans `static_buf_count` ni type tableau dynamique → aucune garde (limitation connue, à recalibrer dans le commentaire)

**Le fait.** Quand `check == Checked` mais le receiver n'est ni un tableau statique, ni porteur de `static_buf_count`, ni `is_dynamic_array()`, **aucune trap n'est émise** :

```rust
// gep.rs:156-166
if matches!(check, BoundsCheckPolicy::Checked) {
    let const_len = direct_array.and_then(static_array_len).or(static_buf_count);
    if let Some(n) = const_len { emit_bounds_trap(…) }
    else if receiver.ty.is_dynamic_array() { … emit_bounds_trap(…) }
    // sinon : RIEN → GEP non gardé
}
```

**Pourquoi ce n'est PAS un finding à corriger ici.** C'est cohérent et **documenté côté sema** : `check_index_access` (`axle_sema/src/hir_builder/bounds/mod.rs:44-45, 87-90`) stampe `Checked` comme « conservative default — codegen guards a static-length receiver and leaves a dynamic receiver unchecked until Phase 2b ». La garde dynamique pleine (lecture de `length` au header) n'est branchée que pour `is_dynamic_array()` ; un `HeapOwned<T>` indexé comme pointeur brut reste non gardé par conception. Je le consigne pour **honnêteté de calibrage** : ce n'est pas une régression, mais le lecteur de `gep.rs` n'a aucun indice que ce silence est volontaire — le commentaire des lignes 141-155 énumère les 3 cas gardés sans dire que le 4ᵉ (pointeur scalaire) est délibérément non gardé.

**Correction proposée (iso-sémantique, documentaire uniquement).** Ajouter une phrase au commentaire du bloc (gep.rs:141-155) : « un receiver pointeur sans compte connu (`HeapOwned<T>` scalaire) n'est pas gardé — la longueur est inconnue de codegen ; F2b le couvrira ». Aucun changement de code.

**Sévérité : S4** (info / calibrage ; pas un bug).

---

### Finding 5 — `struct_init` n'emprunte pas le builder GEP CSE partagé (`cached_struct_field_gep`)

**Le fait.** `field` / `safe_field` (field.rs:35, 127) et le chemin lvalue passent par `cached_struct_field_gep` (avec le raccourci identité champ-0, field_gep.rs:45-48). `struct_init` émet ses GEP de champ à la main :

```rust
// struct_init.rs:28-31
let gep = cg.mcg.builder.build_struct_gep(st, alloca, idx, &labels::ll_struct_init_gep(idx))?;
```

**Pourquoi c'est mineur.** L'alloca de `struct_init` est fraîche et locale ; il n'y a pas vraiment de réutilisation inter-accès à CSE dans le même appel (chaque champ est écrit une fois), et le champ-0 produit ici un GEP `0,0` que LLVM réduit trivialement. Ce n'est donc pas une faute de correction, juste une duplication mineure du pattern « GEP de champ struct » qui vit ailleurs dans un helper nommé. La cohérence (un seul point pour la forme du GEP de champ) plaiderait pour router via le helper, mais le helper actuel insère dans le cache CSE — l'y faire passer changerait le contenu du cache pour des GEP éphémères. Iso-sémantique discutable.

**Correction proposée.** Laisser tel quel, OU extraire la *construction* du GEP de champ (sans la mise en cache) dans une fonction libre partagée par les deux sites. Je penche pour **laisser tel quel** : le gain de dédup est faible et le risque de polluer le cache CSE non nul. Mentionné pour exhaustivité.

**Sévérité : S4** (info ; duplication mineure assumée).

---

## Lacunes de tests (CONV-032/033)

Le fichier `tests.rs` couvre bien le happy path et plusieurs régressions mémoire. Manques précis :

1. **Index sur tableau DYNAMIQUE (`T[]`) `Checked`** : aucun test ne vérifie que la garde lit la `length` du header (`load_dynamic_array_len` → `arr.idx.len.gep` / `icmp uge` contre la longueur runtime). C'est le chemin de sûreté le plus délicat (GEP plat `[i]` sur le pointeur chargé) et il n'est pas testé.
2. **`static_buf_count` sur un `Local` heap-pointeur** : le chemin gep.rs:170-180 (synthèse `[N x elem]` + `two_index` sur un pointeur chargé) n'a aucun test. C'est précisément le croisement « pointeur de tas chargé + GEP `[0, i]` typé » qui mérite une preuve IR.
3. **`idx_signedness::KnownNonNeg`** : tous les tests utilisent `IndexSignedness::default()` (= `Signed`/`sext`). Aucun ne vérifie que `KnownNonNeg` émet bien un `zext`. Le fait stampé n'est donc pas couvert côté codegen.
4. **Cas d'erreur** : aucun test ne déclenche `index_receiver_not_indexable` (le bras `_` / Finding 1). CONV-033 exige au moins un cas d'erreur par unité.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | `into_pointer_value()` non gardé sur slot `Direct` (panic implicite, asymétrie avec le bras `_`) | receiver.rs:45, 51 | **S2** | Convertir en `match` gardé renvoyant `index_receiver_not_indexable` |
| 2 | Garde de bornes émise avant le lookup cache → trap dupliquée sur accès répété (sûr mais IR superflu) | gep.rs:156-166 vs 195 | **S3** | Mémoriser les traps déjà émises par bloc, ou documenter l'ordre voulu |
| 3 | Troncature `static_buf_count: u64 → u32` à `array_type` | gep.rs:180 | **S4** | `u32::try_from` + erreur typée au lieu de `as u32` |
| 4 | `Checked` + pointeur scalaire sans compte → non gardé (limitation connue F2b) | gep.rs:156-166 | **S4** | Documenter le 4ᵉ cas non gardé dans le commentaire |
| 5 | `struct_init` n'utilise pas le helper GEP de champ partagé | struct_init.rs:28 | **S4** | Laisser tel quel (assumé) |
| T | Lacunes de tests : tableau dynamique Checked, `static_buf_count`, `KnownNonNeg/zext`, cas d'erreur | tests.rs | **S3** | Ajouter 4 tests ciblés |

**Conclusion.** Le périmètre est globalement robuste sur l'axe sûreté n°1 : pas de double-free, pas de GEP de mauvaise signedness, pas d'OOB non gardé sur les chemins que sema marque comme gardables, `unsafe` correctement justifiés. Le seul point réellement à corriger est le **Finding 1** (panic implicite masquant une erreur, contraire à CONV-021/023, et incohérent avec le repli typé voisin). Les autres sont de la dette/robustesse iso-sémantique et des lacunes de tests.
