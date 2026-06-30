# Codegen bugs — Casts & conversions

**Date:** 2026-06-29

**Lens:** Deep bug hunt sur le codegen des casts & conversions numériques.
Cibles : totalité de la matrice de cast (trunc/zext/sext/fptosi/sitofp/
fptoui/uitofp/bitcast/ptr↔int), le `EnumToInt` qui reconcilie le tag à la
largeur du type cible sans vérifier la largeur de backing (value-in-
backing-width drift), saturation/UB float→int, casts pointeur↔int,
char↔int. UB mémoire : bitcast entre tailles incompatibles, fptosi hors
domaine. Fichiers : `expr/casts.rs`, `expr/numeric.rs`, classifier sema
`hir_builder/expr/coerce/type_ops.rs` (côté lecture). Contexte :
`codegen/types/type-mapping.md`. CONSOLIDATION — aucune édition de code.

---

## Résumé

Le chemin de cast est **globalement sain et bien factorisé** : un seul
point de réconciliation de largeur entière (`ProgramCodegen::match_int_width`,
`casts.rs:86`), float→int via l'intrinsèque **saturante** `fptosi.sat`
(total, NaN→0, jamais de poison — `casts.rs:133`), `as` float→int interdit
en code user et confiné à la stdlib (`type_ops.rs:133`), casts `ptr`
gated derrière `unsafe` (`type_ops.rs:146`), downcast refusé faute de
RTTI (`casts.rs:45`). La matrice signée est correcte parce qu'Axle n'a
que des scalaires signés + `i1`.

Aucune corruption mémoire **certaine** trouvée. Les risques réels sont :

1. **`EnumToInt` — value-in-backing-width drift (S3).** Le tag est extrait
   à la largeur de **backing** de l'enum puis reconcilié à la largeur du
   **type cible** via `match_int_width`, sans aucun contrôle de
   losslessness. Un `enum E : i64` casté `as i8` tronque le discriminant
   en silence ; un `: i8` casté `as i64` le sign-extend. Sema accepte
   n'importe quelle cible i8/i16/i32/i64 quelle que soit la largeur de
   backing (`type_ops.rs:66-79`). C'est exactement la dérive nommée par la
   lens. Pas d'unsafety mémoire, mais surprise sémantique sans diagnostic.

2. **Panics inkwell latents sur mis-stamp sema (S2).** Tous les chemins
   font `v.into_int_value()` / `v.into_float_value()` / `target_ty.into_
   int_type()` sans garde de catégorie. Si une passe sema mis-classe un
   `CastKind` (p.ex. `IntWidening` stampé sur une source flottante), ces
   conversions inkwell **paniquent** (assertion interne), pas de
   `CodegenError`. Le commentaire de `width_match` (`casts.rs:59-65`)
   revendique une dégradation défensive, mais elle ne couvre que la *paire
   de largeurs*, pas la *catégorie de valeur* — `v.into_int_value()` est
   appelé avant toute garde.

3. **`debug_assert_eq!` de largeur sur le bitcast int (S3/observation).**
   Le `Reinterpret` int→int (`casts.rs:213`) ne vérifie l'égalité de
   largeur qu'en debug ; en release une régression sema produirait un
   `build_bit_cast` de largeurs inégales → échec verifier / miscompile.
   Actuellement inatteignable (le seul int→int Reinterpret vient de
   `from == to`), donc ceinture-et-bretelles, mais l'asymétrie debug/release
   est notable.

Verdict global : **NEEDS WORK** — 0 bloquant certain, 1 S2 latent (panic
sur mis-stamp), 2-3 S3 (drift enum, debug_assert, gaps de cohérence).

---

## Findings

### [F1] EnumToInt — tag backing-width reconcilié au type cible sans contrôle de perte (S3)

**Fichiers :** `expr/casts.rs:32-36` (codegen) · `aggregates/mod.rs:42`
(`unwrap_enum_tag`) · `hir_builder/expr/coerce/type_ops.rs:66-79` (sema).

```rust
// casts.rs:32
CastKind::EnumToInt => {
    let tag = crate::hir_codegen::aggregates::unwrap_enum_tag(cg, v)?;
    cg.match_int_width(tag.into_int_value(), target_ty.into_int_type())
        .map(Into::into)
}
```

`unwrap_enum_tag` extrait le champ 0 de la struct enum — **à la largeur de
backing** (`enum E : i8` → i8, défaut i32, cf. type-mapping.md §Enum). Puis
`match_int_width` (`casts.rs:86`) reconcilie cette largeur de backing à la
largeur du **type cible** `to` :

- `got == want` → identité.
- `got < want` → `sext` (sauf `i1` → `zext`).
- `got > want` → `trunc`.

Côté sema, l'arm `EnumToInt` accepte **n'importe quelle** cible entière sans
comparer à la largeur de backing :

```rust
// type_ops.rs:66
if is_enum_type(ctx, *id)
    && matches!(to, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
{ ... CastKind::EnumToInt ... }
```

Conséquences (value-in-backing-width drift) :

- `enum Big : i64 { X = 0x1_0000_0000 }` → `Big.X as i32` : `trunc` i64→i32
  → discriminant 0x1_0000_0000 devient `0` **en silence**, aucun E0xxx.
  Deux variants distincts peuvent collapser sur le même int cible.
- `enum E : i8 { X = -1 }` → `e as i64` : `sext` → `-1i64` (cohérent car les
  scalaires Axle sont signés, mais surprenant si l'utilisateur attendait un
  pattern de bits non signé).

**Sévérité : S3.** Pas d'unsafety mémoire (le résultat est un entier bien
typé), mais c'est une **conversion lossy sans diagnostic** — exactement le
comportement que `type_ops.rs:117` refuse pour `float as int`. Incohérence
de politique : la troncation float→int est interdite en user code et nommée
explicitement (`Math::round`…), mais la troncation enum→int large→étroit
passe silencieusement.

**Fix proposé (sema) :** dans l'arm `EnumToInt`, comparer la largeur de
backing de l'enum à la largeur de `to` ; si `to` est plus étroit que le
backing, émettre un diagnostic (nouveau E0xxx « enum discriminant cast
narrows backing width ») au lieu de tronquer. À défaut, documenter
explicitement la troncation comme intentionnelle dans type-mapping.md
§Enum + casts.rs (le `//` actuel n'en parle pas). **(à confirmer)** quelle
politique est voulue.

---

### [F2] Conversions inkwell `into_*_value()` non gardées → panic sur mis-stamp sema (S2 latent)

**Fichiers :** `expr/casts.rs:34,71,119,138-139,160` · `expr/numeric.rs:30,38,57,61`.

Chaque lowerer suppose la catégorie de la valeur LLVM à partir du seul
`CastKind` stampé, et appelle les convertisseurs inkwell *infaillibles-mais-
paniquants* :

- `width_match` (`casts.rs:71`) : `v.into_int_value()`.
- `sitofp` (`casts.rs:119`) : `v.into_int_value()`.
- `fptosi` (`casts.rs:138-139`) : `v.into_float_value()` + `target_ty.into_int_type()`.
- `EnumToInt` (`casts.rs:34`) : `tag.into_int_value()` + `target_ty.into_int_type()`.

`inkwell::values::BasicValueEnum::into_int_value` / `into_float_value`
**paniquent** (`panic!("Found {…} but expected the IntValue variant")`) si
la valeur n'est pas de la catégorie attendue. Donc une mis-classification
sema (p.ex. `IntWidening` stampé sur une source `f64`, ou `IntToFloat` sur
une source pointeur) ne produit **pas** un `CodegenError` propagé mais un
**panic du compilateur** — violation de l'esprit de CONV-023 (le panic ne
porte aucun diagnostic et son unwind peut traverser la frontière FFI runtime).

Le commentaire de `width_match` (`casts.rs:59-65`) revendique :
> « une sema mis-classification … dégrade en identité défensive plutôt qu'un
> crash verifier `build_int_truncate` ».

C'est **partiellement faux** : la garde ne couvre que la paire de largeurs
*une fois la valeur déjà convertie en int*. L'appel `v.into_int_value()` à la
ligne 71 paniquerait **avant** d'atteindre `match_int_width` si `v` est un
float. La dégradation défensive annoncée ne protège donc pas du cas le plus
probable d'un mis-stamp (mauvaise catégorie, pas mauvaise largeur).

**Sévérité : S2** — dépend d'un bug sema en amont (pas déclenchable depuis
du source Axle valide aujourd'hui, car le classifier `classify_cast` est
exhaustif et correct), mais le contrat « codegen ne paniquera pas » n'est pas
tenu si sema régresse. Le mantra de l'agent : « ce n'est pas SI mais QUAND ».

**Fix proposé :** remplacer les `into_*_value()` nus par un match sur
`BasicValueEnum` retournant `Err(internal_err(msg::…))` sur la catégorie
inattendue (le pattern existe déjà dans `reinterpret`, `casts.rs:207-242`,
et dans `coerce_to_int`, `numeric.rs:85` — qui utilise un `let-else` →
`Ok(v)` au lieu de paniquer). Aligner les autres lowerers sur ce style.

---

### [F3] Bitcast int Reinterpret — égalité de largeur seulement en debug (S3)

**Fichier :** `expr/casts.rs:202-222`.

```rust
debug_assert_eq!(
    iv.get_type().get_bit_width(),
    it.get_bit_width(),
    "Reinterpret int cast requires equal bit widths"
);
Ok(cg.mcg.builder.build_bit_cast(v, target_ty, labels::LL_BITCAST)?)
```

`build_bit_cast` exige des largeurs égales (sinon échec verifier LLVM /
miscompile). La garde est un `debug_assert_eq!` → **compilée out en release**.
Une régression sema qui stamperait `Reinterpret` sur une paire int de
largeurs inégales produirait, en build release, un bitcast invalide.

Atteignabilité actuelle : **nulle** — le seul chemin produisant un int→int
`Reinterpret` est `from == to` (`type_ops.rs:288`), qui garantit l'égalité ;
`ptr↔i64` passe par les arms pointeur (`casts.rs:230,237`), pas par l'arm
int→int. C'est donc ceinture-et-bretelles aujourd'hui.

**Sévérité : S3** (latent, asymétrie debug/release). **Fix proposé :**
promouvoir en garde release — `if got != want { return Err(internal_err(
msg::…)); }` — cohérent avec la politique « jamais paniquer/miscompiler en
release » et avec le traitement déjà appliqué à `float_bits` (`numeric.rs:99`).

---

### [F4] char↔int : coercion arithmétique OK, cast explicite refusé (incohérence, à confirmer)

**Fichiers :** `expr/numeric.rs:37` (coercion) vs `type_ops.rs:284-341`
(classifier).

`coerce_numeric` traite `Char` exactement comme un `i32` sur le chemin des
opérandes arithmétiques (`numeric.rs:37-39`), avec un commentaire détaillé
expliquant pourquoi (sinon un op mixte `char`/`int` nourrirait `build_int_*`
de deux largeurs → reject du bitcode-reader). En revanche `classify_cast`
**n'a aucun arm pour `Char`** : `c as i32` ou `65 as char` retombe sur
`_ => None` → diagnostic `invalid cast` (`type_ops.rs:109-116`).

Donc : `'A' + 0` coerce char→i32 implicitement, mais `'A' as i32` est
**rejeté**. Incohérence de surface. type-mapping.md déclare pourtant
`Char → IntType(i32)`, ce qui rendrait un cast char↔i32 trivialement un
`Reinterpret` (même largeur, même catégorie).

**Sévérité : S3 / gap de feature, pas un bug de sécurité.** **(à confirmer)**
si l'absence de cast explicite char↔int est intentionnelle (forcer une API
nommée `char.code()` / `Char.fromCode()`) ou un oubli du classifier. Si
intentionnel, rien à faire ; sinon ajouter `(Char, I32) | (I32, Char) =>
Reinterpret` (mêmes 32 bits, sûr).

---

### [F5] ptr↔int au codegen plus permissif que le contrat sema (défense en profondeur manquante, S3)

**Fichiers :** `expr/casts.rs:230-241` (codegen) vs `type_ops.rs:336-337` (sema).

Sema ne classe `Reinterpret` ptr↔int que pour **`i64`** exactement
(`type_ops.rs:336-337`, avec un commentaire explicite « only `i64` … sinon
`i32 as ptr` tronquerait une adresse sur un hôte 64-bit »). Mais le codegen
accepte **n'importe quelle** largeur entière :

```rust
// casts.rs:230 — ptr → int : tout IntType
(PointerValue(p), IntType(it)) => ... build_ptr_to_int(p, it, ...),
// casts.rs:237 — int → ptr : tout IntValue
(IntValue(iv), PointerType(pt)) => ... build_int_to_ptr(iv, pt, ...),
```

Si une future passe sema émettait un `Reinterpret` ptr↔i32, `build_ptr_to_int`
vers i32 **tronquerait l'adresse** (perte des 32 bits hauts → pointeur
corrompu au retour `inttoptr`), sans aucune garde côté codegen. Le contrat
n'est tenu que parce que sema gate à i64 en amont.

**Sévérité : S3** (latent, dépend d'une régression sema). C'est précisément
le genre de garantie qui devrait être redondante des deux côtés vu l'enjeu
(corruption d'adresse = segfault du binaire généré). **Fix proposé :**
ajouter au codegen un check `it.get_bit_width() == 64` (et idem int→ptr)
retournant `internal_err` sinon — la largeur de pointeur cible est déjà une
constante connue.

---

### [F6] Saturation float→int — correcte (note positive)

`fptosi` (`casts.rs:126-162`) utilise `@llvm.fptosi.sat.iN.fM` : out-of-range
clampe aux bornes du int cible, NaN→0, **jamais de poison/UB**. C'est le
**seul** site float→int sanctionné, et `as` float→int est refusé en user
code (`type_ops.rs:133`) — toute conversion vient de la stdlib (`Math::round`
etc.). La largeur flottante inconnue (ni f32 ni f64) retourne un
`internal_err` au lieu de paniquer (`casts.rs:147`). **Aucun problème** —
modèle correct, à préserver. L'absence de `fptoui`/`uitofp` est cohérente
(Axle n'a que des scalaires signés).

---

### [F7] match_int_width — totalité dérivée de la largeur runtime, pas d'un témoin stampé (CONV-001 partiel, à confirmer)

**Fichiers :** `casts.rs:75-107` + commentaire `numeric.rs:112-121`.

La décision `zext`(i1) / `sext`(sinon élargissement) / `trunc` est
**re-dérivée de la largeur LLVM runtime**, pas lue d'un champ de signedness
stampé par sema. Le commentaire de `numeric.rs` l'assume explicitement :
> « total only because Axle has solely signed scalars plus `i1` … a new
> unsigned scalar would have to be carried as a stamped per-operand witness ».

C'est une **dérivation de fait en codegen** au sens de CONV-001 (le canal de
drift existe), atténuée par l'invariant « tout est signé sauf i1 ». Le modèle
index/range, lui, stampe déjà sa signedness (`idx_signedness`, cité comme ✅
de CONV-001). Donc le cast/operand-coerce path est une **exception assumée**
au contrat « sema décide ». Tant qu'aucun scalaire non signé n'existe, c'est
sain. **(à confirmer)** que cette exception est délibérément acceptée (elle
l'est selon les commentaires) — sinon il faudrait stamper la signedness.

**Sévérité : observation / dette,** pas un bug actif. Listé car c'est le
point précis où une feature future (uint) introduirait un miscompile silencieux.

---

## Responsabilités mal placées

1. **Politique de losslessness éclatée entre deux conversions.** Le refus de
   troncation **float→int** vit en sema (`type_ops.rs:117-140`, nommé,
   diagnostiqué), mais la troncation **enum→int** (large backing → cible
   étroite) n'a **aucune** politique — ni sema ni codegen (F1). La décision
   « une conversion lossy doit être nommée/diagnostiquée » devrait être
   uniforme et vivre côté sema pour les deux. Aujourd'hui codegen
   « transcrit » une troncation que sema n'a jamais validée comme voulue.

2. **Garde de largeur ptr↔int unilatérale.** La contrainte « seul i64 »
   (F5) vit uniquement en sema ; le codegen l'ignore et accepte tout int.
   Pour une garantie de sécurité mémoire (adresse non tronquée), la borne
   devrait être ré-affirmée côté codegen — c'est le genre d'invariant qui
   mérite la redondance, contrairement aux *faits* (CONV-001) qui ne doivent
   vivre qu'à un endroit. Ici il ne s'agit pas d'un fait dérivé mais d'une
   borne de sûreté.

3. **Dégradation défensive annoncée mais non implémentée.** Le commentaire de
   `width_match` (`casts.rs:59-65`) place la responsabilité « ne pas crasher
   sur mis-stamp » sur ce helper, mais la conversion de catégorie
   (`into_int_value`) qui paniquerait est en amont, hors de sa portée (F2).
   La responsabilité est mal localisée : la garde de catégorie devrait être
   au point d'entrée `lower` (`casts.rs:14`), pas dans chaque helper.

---

## Doublons

1. **`CastKind::Upcast` / `CastKind::Downcast` vs `Reinterpret` — variants
   morts depuis la surface.** Le classifier sema `classify_user_cast`
   (`type_ops.rs:219-234`) mappe l'upcast child→Parent sur
   **`CastKind::Reinterpret`** (lignes 223, 227), **pas** sur `Upcast` ; le
   downcast est *rejeté* en sema, jamais émis comme `Downcast`. Le test
   `downcast_is_rejected_as_unsupported` (`casts.rs:256-263`) le confirme :
   « Sema's classifier today maps User→User to Reinterpret ». Donc les arms
   codegen `CastKind::Upcast => Ok(v)` (`casts.rs:39`) et `CastKind::Downcast
   => Err(...)` (`casts.rs:45`) sont **inatteignables depuis du source Axle**.
   Deux représentations pour le même no-op (upcast = `Reinterpret` ptr→ptr =
   `Ok(v)`, `casts.rs:227`). Garder les variants comme contrat défensif est
   défendable (le test l'argumente), mais c'est un doublon de chemin à
   documenter comme tel — sinon un lecteur croit l'upcast routé par `Upcast`.

2. **`sitofp` dupliqué.** `build_signed_int_to_float` apparaît dans
   `casts.rs:118` (chemin cast `IntToFloat`) **et** `numeric.rs:57` (chemin
   coercion d'opérande). Même label `LL_SITOFP`. Les deux sont légitimes
   (cast explicite vs coercion implicite d'opérande arithmétique) mais la
   primitive n'est pas partagée — divergence possible si l'un ajoute un jour
   une garde que l'autre n'a pas. Idem `fpext`/`fptrunc` (`casts.rs:165-196`
   vs `numeric.rs:61-64`). Mineur : factoriser en un helper unique
   `int_to_float`/`float_resize` partagé serait plus DRY.

3. **Logique de largeur flottante en double.** `fptosi` détermine
   `float_bits` à la main (`casts.rs:140-148`) alors que `numeric.rs:99`
   expose déjà `float_bits()` (pub(in hir_codegen), retournant `Result`).
   `casts.rs` ré-implémente la comparaison f32/f64 inline au lieu d'appeler
   le helper existant — duplication de la table f32=32/f64=64 et du chemin
   d'erreur. Devrait réutiliser `numeric::float_bits`.

---

## Synthèse priorisée

| # | Sév. | Site | Problème | Fix |
|---|------|------|----------|-----|
| F2 | **S2** (latent) | `casts.rs:34,71,119,138` · `numeric.rs:30,57` | `into_*_value()` nus → panic compilateur sur mis-stamp sema (la dégradation défensive annoncée ne couvre pas la catégorie) | match sur `BasicValueEnum` → `internal_err` sur catégorie inattendue (style `reinterpret`/`coerce_to_int`) |
| F1 | **S3** | `casts.rs:32` · `type_ops.rs:66` | EnumToInt : backing large→cible étroite tronque le discriminant en silence, aucun diagnostic (value-in-backing-width drift) | sema : comparer largeur backing vs cible, diagnostiquer la troncation (nouveau E0xxx) ou la documenter |
| F5 | **S3** (latent) | `casts.rs:230,237` | codegen ptr↔int accepte toute largeur ; sema gate à i64 → adresse tronquée si sema régresse | ré-affirmer `bit_width == 64` côté codegen |
| F3 | **S3** | `casts.rs:213` | égalité de largeur du bitcast int seulement en `debug_assert` → miscompile possible en release si sema régresse | promouvoir en garde release (`internal_err`) |
| F4 | **S3** (à confirmer) | `type_ops.rs:284` vs `numeric.rs:37` | char→i32 coercé implicitement mais cast explicite `char as i32` refusé (incohérence) | ajouter arm `(Char,I32)/(I32,Char) => Reinterpret` si intentionnel-non |
| F7 | obs. | `casts.rs:86` · `numeric.rs:112` | signedness re-dérivée de la largeur runtime (CONV-001 partiel) ; sain tant que tout est signé+i1 | stamper un témoin de signedness si un scalaire non signé est ajouté |
| F6 | OK | `casts.rs:133` | saturation float→int correcte (fptosi.sat, NaN→0, pas d'UB) | préserver |

**Bloquant certain : aucun.** Le S2 (F2) est latent (requiert une régression
sema, non déclenchable depuis du source valide aujourd'hui) mais c'est le
plus prioritaire car il transforme tout futur mis-stamp en panic du
compilateur au lieu d'un `CodegenError`. F1 est le cœur de la lens (drift
enum) et le seul écart sémantique observable depuis du code Axle valide.

Doublons à traiter pour réduire la surface de drift : `float_bits` ré-
implémenté (F-doublon 3), sitofp/fpext/fptrunc non partagés cast↔coerce
(F-doublon 2), variants `Upcast`/`Downcast` morts vs `Reinterpret`
(F-doublon 1).
