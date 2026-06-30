# Codegen bugs — Dispatcher & feuilles d'expression

**Date:** 2026-06-29
**Lens:** Deep bug hunt + responsabilités mal placées dans le dispatcher d'expression codegen et ses feuilles. On cherche : de la logique dans un bras du dispatcher (un dispatcher doit être un routeur pur), tout fait re-dérivé de la forme HIR (CONV-001), des edge cases de feuille non gérés (overflow littéral, chaîne vide, char, NUL interne), des `into_*_value()` non vérifiés qui crashent inkwell en cas de drift, l'absence d'`internal_err` sur les variantes impossibles. Mémoire : feuilles pointeur.

**Périmètre :** `crates/axle_codegen/src/hir_codegen/expr/{dispatcher.rs, mod.rs, leaves/locals.rs, leaves/literals.rs, leaves/string_literal.rs}` — contexte `.claude/docs/codegen/pipeline/dispatch.md`.

**Méthode :** lecture exhaustive des 5 fichiers + vérification croisée (sous-agent Explore) de : variantes entières de `HirType`, sémantique de `range_elem()`, présence d'un garde overflow littéral en sema, présence d'un garde NUL-interne en sema. Les faits vérifiés sont annotés ; ce qui reste hypothétique porte la mention **(à confirmer)**.

---

## Résumé

| Sév. | Compte | Sujet |
|---|---|---|
| **S1** | 0 | — (aucun crash compilateur / corruption / segfault binaire détecté sur ce périmètre) |
| **S2** | 1 | Littéral chaîne avec NUL interne : programme légal → `internal_err` (mauvaise classe d'erreur, et limitation injustifiée vu que les chaînes sont length-prefixed) |
| **S3** | 2 | Logique d'extraction dans le bras `RangeBinary` du dispatcher (routeur impur) ; newtypes d'ID déballés au seuil dispatcher puis reconstruits dans les feuilles |
| **S4** | 3 | Garde défensif absent sur `lower_int` (drift sema) ; assomption non documentée sur le tag de longueur ; alias local de SSOT |

**Verdict de la passe :** pas de bloquant S1. Un S2 réel (classification d'erreur + limitation produit) à corriger. Le reste est de l'hygiène de routeur et de la défense en profondeur.

Bonne nouvelle vérifiée : `lower_int` / `lower_float` sont **exhaustifs** (`HirType` n'a que des entiers signés `I8..I64` et `F32/F64` — pas de variante non signée oubliée, `ty/mod.rs:66-173`), et aucun `into_int_value()` / `into_pointer_value()` non vérifié n'apparaît sur ce périmètre : les feuilles produisent des constantes (`const_int` / `const_float` / `const_null`) qui ne peuvent pas faire paniquer inkwell par mauvais cast.

---

## Findings

### [S2] — **expr/leaves/string_literal.rs:49-50** — NUL interne d'un littéral chaîne → `internal_err` (mauvaise classe + limitation injustifiée)

**Problème.** Le chemin de bas-niveau force tout littéral chaîne à travers `std::ffi::CString::new(s.as_bytes())` :

```rust
let cstr = std::ffi::CString::new(s.as_bytes())
    .map_err(|e| internal_err(msg::interior_nul_in_string(e)))?;
```

`CString::new` rejette tout NUL interne. Pour la source légale `let s = "a\0b"` (ou `"a\u{0}b"`), le résultat est une **erreur interne du compilateur** (`CodegenError::Internal`) — la classe réservée au drift sema↔codegen / bug compilateur, qui se présente à l'utilisateur comme un ICE. La vérification croisée confirme qu'**aucun garde sema ne rejette le NUL interne** : le seul point de contrôle est ici, en codegen.

**Pourquoi c'est faux à deux titres.**
1. **Mauvaise classe d'erreur.** `dispatch.md` (§"Exhaustiveness — invariant") tranche : une variante que sema rejette en amont → `internal_err` (inatteignable en compilation saine) ; une *forme réellement non supportée* qui passe → `CodegenError::Unsupported { feature }` (plafonnée par `check_unsupported_in_codegen.sh`, chacune étant une feature que sema devrait rejeter avec un E0xxx). Le NUL interne est une forme non supportée atteignable depuis une source légale, **pas** un invariant interne violé : la classer en `internal_err` ment sur la nature du problème et contourne le plafond `Unsupported`.
2. **Limitation probablement injustifiée.** Les chaînes Axle sont *length-prefixed* — le global émis juste en dessous est `{ i64 byte_len, [N+1 x i8] }` et le runtime lit la longueur dans le header (`length` / `byteAt` en O(1), cf. l'en-tête de module lignes 8-16). Une chaîne à NUL interne est donc parfaitement représentable pour les opérations Axle ; seul l'inter-op C via le terminateur NUL est concernée. Rejeter *tout* le littéral est trop conservateur.

**Atteignabilité : (à confirmer)** — selon que le lexer accepte `\0` / `\u{0}` dans un littéral chaîne. S'il les rejette au lexing avec un diagnostic propre, le chemin codegen est inatteignable et la sévérité retombe à S4 (toujours une mauvaise classe d'erreur, mais morte). S'il les accepte (cas usuel), c'est un programme légal qui produit un ICE → S2.

**Correction proposée.** Au choix, par ordre de préférence :
- (a) Supporter le NUL interne : ne pas passer par `CString::new` pour fabriquer le payload (la longueur fait foi), n'ajouter que le terminateur NUL pour la vue C, et accepter les octets tels quels. C'est cohérent avec le contrat length-prefixed.
- (b) Si l'inter-op impose le rejet : déplacer le contrôle en sema avec un E0xxx dédié et un `Span` réel pointant le littéral (CONV-024), et laisser le codegen sur un `internal_err` *réellement* inatteignable.
- (c) A minima et immédiat : remplacer `internal_err` par `CodegenError::Unsupported { feature }` au site, pour que le plafond `check_unsupported_in_codegen.sh` la voie comme la dette qu'elle est.

**Réf.** CONV-020/023 (classes d'erreur typées, pas d'ICE pour de l'entrée légale) ; `dispatch.md` §Exhaustiveness ; `error/msg/invariants.rs:73-77` (`interior_nul_in_string`).

---

### [S3] — **expr/dispatcher.rs:115-124** — logique d'extraction dans le bras `RangeBinary` (le dispatcher n'est plus un routeur pur)

**Problème.** Tous les autres bras du `match` sont des appels de routage d'une ligne. Le bras `RangeBinary` fait, lui, du travail :

```rust
HirExprKind::RangeBinary(r) => {
    let elem_ty = expr
        .ty
        .range_elem()
        .ok_or_else(|| internal_err(msg::RANGE_BINARY_NON_RANGE_TYPE))?;
    range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, elem_ty)
}
```

Le dispatcher extrait `elem_ty`, gère le cas d'échec et fabrique un `internal_err` — autant de décisions qui appartiennent au lowerer. La doc du module (`dispatcher.rs:1-6`) et `dispatch.md` (lignes 3-7) posent que « le dispatcher lui-même n'émet aucune IR » et reste un routeur pur ; cette extraction conditionnelle est la seule entorse du fichier.

**Pourquoi.** Un bras qui contient de la logique est le premier pas vers une décision d'émission qui dérive dans le routeur (exactement ce que CONV-002 verrouille pour `match &x.kind`). Tant que ça reste de l'extraction d'un champ stampé, ce n'est pas un bug de correction — `range_elem()` lit le payload `Range(elem)` stocké (`ty/peel.rs:247-259`, accesseur pur, **donc CONV-001 est respecté**, pas de re-dérivation). Mais c'est une responsabilité mal placée qui érode l'invariant « routeur pur ».

**Correction proposée.** Faire prendre `&expr.ty` (ou directement `&HirRangeExpr` + le type) à `range_value::range_binary`, et y déplacer l'appel `range_elem().ok_or_else(...)`. Le bras redevient `HirExprKind::RangeBinary(r) => range_value::range_binary(cg, r, &expr.ty)`, symétrique de tous les autres.

**Réf.** CONV-002 (esprit : pas de décision dans le routeur) ; `dispatch.md` §"`expr::dispatcher`" ; CONV-001 vérifié OK (accesseur, pas de re-dérivation).

---

### [S3] — **expr/leaves/locals.rs:23,41,56** — newtype d'ID déballé au seuil dispatcher puis **reconstruit** dans la feuille (perte de sûreté de type)

**Problème.** Le dispatcher déballe l'ID (`load_local(cg, id.0, …)`, `load_param(cg, id.0, …)`, `dispatcher.rs:32-33`) et passe un `u32` nu. Les feuilles reçoivent `id: u32` puis **reconstruisent** le newtype pour l'utiliser :

```rust
let slot = cg.resolve_local(LocalId(id), ctx_hint::LOAD)?;   // :23
...
let nonnull = cg.current_local(LocalId(id)).is_some_and(...); // :41
```

`LocalId(id)` est rebâti deux fois dans `load_local` ; idem `ParamId(id)` dans `load_param` (:56). Le newtype était nécessaire (les API `resolve_local` / `current_local` le réclament) — on l'a donc détruit prématurément au site d'appel pour le reconstruire aussitôt, ce qui annule la protection de CONV-016 sur tout le franchissement dispatcher→feuille : une inversion `LocalId`/`ParamId` ne serait plus attrapée par le compilateur entre ces deux points.

**Nuance importante.** Ce n'est *pas* le même cas que `string_literal::lower(cg, id.0)` : là, le `u32` est consommé directement comme index (`id as usize`, `string_literal.rs:36`), ce qui est exactement le « unwrap `.0` au dernier moment » **explicitement sanctionné par l'exemple ✅ de CONV-016**. La feuille string est donc conforme ; seules `load_local` / `load_param` déballent trop tôt puis reconstruisent.

**Pourquoi.** CONV-016 : les ID restent des newtypes dans les signatures, le `.0` ne se déballe qu'au point où le scalaire est réellement consommé. Ici le scalaire n'est jamais consommé en tant que tel — il est immédiatement re-typé.

**Correction proposée.** Faire prendre `LocalId` / `ParamId` à `load_local` / `load_param`, et supprimer les `LocalId(id)` / `ParamId(id)` internes. Le dispatcher appelle alors `load_local(cg, *id, &expr.ty)` avec le newtype intact.

**Réf.** CONV-016. Sévérité S3 (sûreté de type, soft/reviewer), pas de crash.

---

### [S4] — **expr/leaves/literals.rs:25** — `lower_int` s'appuie entièrement sur le garde overflow de sema, sans filet en codegen

**Problème.** `Ok(int_ty.const_int(value as u64, true).into())` tronque silencieusement si un littéral mal typé atteignait codegen (ex. valeur 300 stampée `I8`). La vérification croisée confirme que sema **gère** l'overflow littéral en amont (E0001, `hir_builder/expr/leaves/literals.rs:35-40`), donc le cas est mort en compilation saine.

**Pourquoi.** Pas un bug aujourd'hui — mais c'est précisément le type de fait dont CONV-001 redoute la divergence : si le garde sema régressait, codegen produirait une constante fausse sans diagnostic (mini-miscompilation silencieuse). Le `match ty { … other => internal_err }` protège le *type*, pas la *plage de valeur*.

**Correction proposée.** Aucune action de code requise ; documenter l'invariant en `//!` ou commentaire d'intention (« la plage du littéral est garantie par le garde sema E0001 ; on tronque ici sans re-vérifier ») pour ancrer la dépendance, conformément à CONV-029/030.

**Réf.** CONV-001 (dépendance à un fait stampé), CONV-030.

---

### [S4] — **expr/leaves/string_literal.rs:66** — assomption non documentée : `byte_len` ne porte jamais le bit de tag

**Problème.** `let tagged_len = byte_len | STRING_STATIC_LEN_TAG;` pose `byte_len` (longueur du littéral) OR le bit de tag statique (bit de poids fort, `STRING_STATIC_LEN_TAG`). Si `byte_len` portait déjà ce bit, le OR serait un no-op corrompant la longueur. Inatteignable en pratique (il faudrait un littéral de ~2^63 octets), donc S4.

**Pourquoi.** L'invariant « la longueur d'un littéral est très inférieure à 2^63 donc le bit de tag est libre » est réel mais implicite ; un `STRING_STATIC_LEN_TAG` qui changerait de position (passage en bas de mot lors d'un refactor du format de header) le casserait sans bruit.

**Correction proposée.** Soit un `debug_assert!(byte_len & STRING_STATIC_LEN_TAG == 0, …)` (autorisé comme harnais d'invariant debug par CONV-023), soit une ligne de commentaire d'intention figeant l'assomption.

**Réf.** CONV-029/030.

---

### [S4] — **expr/leaves/string_literal.rs:30** — alias local d'une constante SSOT

**Problème.** `const STRING_HEADER: u64 = axle_common::limits::STRING_HEADER_SIZE;` introduit un alias local de la SSOT. Ce n'est **pas** une violation de CONV-007 (la valeur reste liée à la source unique, aucun littéral magique n'est réintroduit), mais l'alias crée un second nom pour la même chose au sein du fichier.

**Pourquoi.** Bénin ; mentionné pour complétude « doublons ». Un lecteur peut hésiter entre `STRING_HEADER` (local) et `STRING_HEADER_SIZE` (SSOT).

**Correction proposée.** Optionnel — utiliser `axle_common::limits::STRING_HEADER_SIZE` directement aux 2-3 sites (`:78`, `:96`), ou conserver l'alias (acceptable). Aucune urgence.

**Réf.** CONV-007 (respecté), note d'hygiène.

---

## Responsabilités mal placées

1. **Bras `RangeBinary` du dispatcher (S3, dispatcher.rs:115-124).** L'extraction de `elem_ty` + le `ok_or_else(internal_err)` sont du travail de lowerer logé dans le routeur. À déplacer dans `range_value::range_binary`. C'est la seule entorse à « le dispatcher n'émet aucune IR et ne décide rien » sur tout le fichier — tous les autres bras sont des appels d'une ligne.

2. **Déballage prématuré des newtypes d'ID au seuil dispatcher→feuille (S3, locals.rs).** `load_local` / `load_param` reçoivent un `u32` puis reconstruisent `LocalId(id)` / `ParamId(id)`. La frontière de type devrait être franchie *avec* le newtype ; le `.0` ne se justifie qu'au point de consommation scalaire réelle (cas conforme : `string_literal::lower` qui indexe directement). La responsabilité « garder l'ID typé le plus longtemps possible » est ici abandonnée trop tôt.

3. **Classification d'erreur du NUL interne (S2, string_literal.rs:50).** La *décision* « cette forme n'est pas supportée » est prise en codegen via un `internal_err`, alors qu'elle relève soit de sema (E0xxx + `Span` réel), soit d'un `CodegenError::Unsupported` plafonné. Le codegen s'arroge une décision de rejet de programme qui n'a pas sa place dans cette classe d'erreur.

Aucune autre responsabilité mal placée : `mod.rs` est du pur wiring/re-export (CONV-019 OK), `literals.rs` et `locals.rs` lisent les faits stampés (`load_nonnull` via `current_local`, CONV-001 OK), `string_literal.rs` sépare correctement le chemin `string` (length-prefixed) du chemin C-string brut (`intern_cstring`) — séparation explicitement load-bearing et bien documentée (:8-16).

## Doublons

- **`mark_string_global`** est l'unique helper partagé par `lower` et `intern_cstring` (`string_literal.rs:113-117`) — c'est de la déduplication saine, **pas** un doublon.
- **Alias `STRING_HEADER`** (S4 ci-dessus) — seul « doublon » au sens strict, et il reste lié à la SSOT.
- **Forme `match ty { … other => internal_err }`** répétée entre `lower_int` (:18-24) et `lower_float` (:33-37) — duplication structurelle mineure, non factorisable proprement (types LLVM distincts) ; à laisser tel quel.
- Aucune re-dérivation de fait dupliquant un champ HIR (CONV-001/004) sur ce périmètre.

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Action | Effort |
|---|---|---|---|---|
| 1 | **S2** | string_literal.rs:49-50 | NUL interne : (a) supporter via le header de longueur, ou (b) rejeter en sema avec E0xxx + `Span` réel, ou a minima (c) `Unsupported` au lieu d'`internal_err`. Confirmer d'abord l'atteignabilité côté lexer. | moyen |
| 2 | **S3** | dispatcher.rs:115-124 | Déplacer l'extraction `range_elem` dans `range_value::range_binary` ; bras réduit à un appel d'une ligne. | faible |
| 3 | **S3** | locals.rs:18-58 + dispatcher.rs:32-33 | `load_local`/`load_param` prennent `LocalId`/`ParamId` ; supprimer les reconstructions internes. | faible |
| 4 | **S4** | literals.rs:25 | Documenter la dépendance au garde overflow sema (E0001). | trivial |
| 5 | **S4** | string_literal.rs:66 | `debug_assert!`/commentaire sur l'assomption du bit de tag. | trivial |
| 6 | **S4** | string_literal.rs:30 | Inliner l'alias SSOT ou le laisser (optionnel). | trivial |

**Ordre conseillé :** #1 d'abord (seul impact utilisateur potentiel + mauvaise classe d'erreur), puis #2/#3 (hygiène de routeur, gains de lisibilité immédiats), puis les S4 défensifs. Aucun ne touche au contrat de test (`tests/samples`, `invariants.rs`) : tout est interne au codegen.
