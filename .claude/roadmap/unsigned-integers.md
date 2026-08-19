# `u8` / `u16` / `u32` / `u64` — spec d'implémentation

> Statut : spec, rien n'est codé. Périmètre arrêté par le mainteneur (§0).
> Cible : un agent d'implémentation suit les étapes §7 dans l'ordre sans reposer
> de question. Chaque identifiant, chaque message et chaque exemple de code sont
> en anglais ; la prose est en français comme le reste du ledger.

---

## 0. Périmètre — les trois décisions déjà prises

Elles ne se rouvrent pas. Tout le document est construit dessus.

1. **Exactement quatre types** : `u8`, `u16`, `u32`, `u64`. Miroir des quatre
   signés. Pas de `usize` — les longueurs et les indices de tableau restent des
   `i64`, et un second type d'indice est hors périmètre. Pas de `u128`.

2. **Mélanger signé et non signé est une erreur de sema**, pas une conversion
   implicite. `a : i32` + `b : u32` → un diagnostic dédié, l'utilisateur écrit
   un cast. C'est la règle de Rust, retenue parce que c'est la seule qui ne
   change jamais silencieusement le sens d'une comparaison. `-1 < 1u` faux en C
   est précisément le piège refusé, et ce dépôt est construit contre les
   réponses fausses silencieuses.

3. **Périmètre : le langage + l'unification SIMD.** Déclaration, littéraux,
   arithmétique, comparaisons, casts, décalages, indexation, affichage — **et**
   `HirType::Vec` porte désormais sa signedness dans son type d'élément au lieu
   du drapeau `signed` séparé. La stdlib générique (`ArrayList<u32>`, clés de
   `HashMap`, parsing, formatage large) est un passage ultérieur ; §9 dit
   exactement ce qui reste.

**Le gain à nommer d'emblée.** `hir_passes::gather_prefetch::clamped_lookahead`
demande aujourd'hui deux bornes (`0 <= s && s < len`) uniquement parce
qu'aucune passe ne peut exprimer une comparaison non signée. Avec la feature,
une seule comparaison suffit (§6). C'est le consommateur qui prouve que le
mécanisme marche de bout en bout.

---

## 1. État des lieux — ce que le dépôt a déjà, et ce qui est faux dedans

Le mécanisme « sema décide, codegen lit » de la signedness **existe déjà et est
câblé**. Il a été construit pour cette feature. Ce qui manque est côté sema.

### 1.1 Ce qui est déjà là et fonctionne

| Élément | Fichier | État |
|---|---|---|
| `ScalarSignedness { Signed, Unsigned }` | `crates/0-base/axle_hir/src/expr/signedness.rs:113` | complet, `Default = Signed` |
| Champ `signedness` sur `HirArithBinary` / `HirCmpBinary` / `HirCastExpr` | `crates/0-base/axle_hir/src/expr/payloads.rs:136,184,543` | complet, `#[serde(default)]` |
| Producteur unique `HirType::scalar_signedness()` | `crates/0-base/axle_hir/src/ty/classify.rs:61` | match exhaustif, renvoie `Signed` partout |
| Passe de stamp `hir_analyses::scalar_signedness` | `crates/2-sema/axle_sema/src/hir_analyses/scalar_signedness.rs` | complète — **mais `optional`, voir §1.2** |
| Prédicats `U*` de comparaison | `crates/3-codegen/axle_codegen/src/hir_codegen/ops/cmp.rs:130-141` | `ULT/ULE/UGT/UGE` déjà émis selon le stamp |
| `udiv` / `urem` | `crates/3-codegen/axle_codegen/src/hir_codegen/ops/arith.rs:109-125` | déjà émis selon `signed` |
| Garde de division non signée | `crates/3-codegen/axle_codegen/src/hir_codegen/ops/div_guard.rs:93-129` | branche déjà sur `signedness`, garde zéro seule |
| `DivGuard::UnsignedZeroGuardOnly` | `crates/0-base/axle_hir/src/facts/div.rs:86` | variante déclarée, **aucun producteur** |
| `zext` à l'élargissement de cast | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/casts.rs:73-93` | déjà branché sur le stamp |
| `lshr` | `crates/3-codegen/axle_codegen/src/hir_codegen/ops/mod.rs:88-91` | existe, mais sélectionné par l'**opérateur** `>>>`, pas par le type |
| `IntWrapFlags::{NUW, NSW_NUW}` | `crates/3-codegen/axle_codegen_kernel/src/builder/flags.rs:60-89` | existent, **aucun consommateur** |
| `const_u64(v: u64)` | `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs:597` | existe |
| Domaine d'intervalles en `i128` | `crates/2-sema/axle_sema_kernel/src/interval/mod.rs:19-34` | `NEG_INF/POS_INF = i128::MIN/MAX` — `u64::MAX` y tient largement |
| Arithmétique enveloppante par défaut | `crates/3-codegen/axle_codegen_kernel/src/builder/arith.rs` | `int_add/sub/mul` nus, sans `nsw`/`nuw` |
| `HirType::Vec { elem, lanes, signed }` | `crates/0-base/axle_hir/src/ty/mod.rs:144-148` | le drapeau à retirer |
| `parse_simd_vec_name` acceptant `u8`…`u64` | `crates/2-sema/axle_sema/src/hir_builder/types/names.rs:25-37` | oui, mais mappe vers `(I8, signed:false)` |

### 1.2 Les trois phrases du dépôt qui deviennent fausses

Elles sont citées ici parce qu'un `grep` sur ces phrases est la façon la plus
rapide de retrouver tous les sites à corriger.

- `crates/0-base/axle_hir/src/ty/mod.rs:140` — « Axle has no unsigned scalar, so
  `u8x16` and `i8x16` both carry `elem = I8` ». Le drapeau `signed` disparaît.
- `crates/0-base/axle_hir/src/ty/classify.rs:52` — « Every current scalar
  integer is signed (`i8`..`i64`) ». `scalar_signedness` devient enfin
  significatif.
- `crates/3-codegen/axle_codegen/src/hir_codegen/ops/cmp.rs:127-129` — « Every
  current scalar is signed, so the `S*` arm is taken today ».

Et une ligne de code, pas de commentaire, qui devient **un miscompile** :

```rust
// crates/2-sema/axle_sema/src/hir_analyses/schedule.rs:255
optional(analysis!("scalar_signedness", scalar_signedness::run)),
```

`optional()` pose `tier: PassTier::Optimise` et `gate: |c, _| c.run_optional`.
`run_optional` est **le niveau d'optimisation** : `-O0` le met à `false`
(`hir_analyses/mod.rs:105`, `hir_builder/pipeline/orchestrate.rs:102-111`). Le
commentaire de la ligne au-dessus justifie le `optional` par « the stamp
defaults to the conservative `Signed`, so an un-run pass cannot miscompile ».
Après cette feature, `Signed` n'est plus conservateur : c'est **faux**. Un
`u64 / 2` compilé à `-O0` émettrait `sdiv`. **C'est l'item de correction n°1 de
toute la feature** (§7 étape E5), et c'est très exactement le précédent
`escape_promote` du ledger §0.0.4 : une passe classée optionnelle dont l'absence
change le comportement observable, ce que CONV-037 interdit.

Cette erreur se voit rouge toute seule : le harnais de samples compile à `-O0`,
donc n'importe quel `compile_pass` non signé avec un `EXPECTED_EXIT` sort le
mauvais code de retour sans le correctif.

---

## 2. Décisions de langage

### D1 — Surface : quatre mots réservés

`u8`, `u16`, `u32`, `u64` deviennent des tokens du lexer, exactement comme
`i8`…`i64`.

- `crates/1-frontend/axle_lexer/src/keywords.rs:88-98` — quatre entrées dans
  `KEYWORDS`, dans le bloc « Primitive types ».
- `crates/1-frontend/axle_lexer/src/token.rs:158-176` — `#[token("u8")] TypeU8`
  … `TypeU64`.
- `crates/1-frontend/axle_lexer/src/token.rs:355-371` — `primitive_ty::{U8, U16,
  U32, U64}` et les quatre entrées de `ALL`. **C'est la SSOT** : la complétion
  LSP (`axle_lsp/src/completion/scope.rs:418`) l'énumère, donc elle suit
  automatiquement.
- `crates/1-frontend/axle_lexer/src/token_display.rs:89-98` — quatre bras du
  `match` de `Display` (exhaustif, casse à la compilation) et quatre entrées
  dans la table `UNIT_TOKENS` (une **liste** : une entrée manquante n'est pas
  rattrapée par l'exhaustivité, il faut l'écrire).
- `crates/1-frontend/axle_lexer/src/keywords.rs:153` — ajouter `"u8"`, `"u32"`
  à `MUST_BE_RESERVED` (le test de direction inverse).

**Changement cassant, à annoncer dans le CHANGELOG.** Un programme qui nomme une
variable, un paramètre, un champ ou une fonction `u8` / `u16` / `u32` / `u64`
cesse de compiler. Le message est celui du parseur sur un token inattendu ; on ne
fabrique pas de diagnostic dédié pour ça (règle 4 : un message = un problème, et
ici le problème est bien « ce mot est réservé »).

**`u8x16` continue de se lexer comme aujourd'hui.** Le regex d'identifiant
(`token.rs:341`, `priority = 1`) est en plus-longue-correspondance : logos lit
`u8x16` en entier avant de consulter la table de mots-clés, exactement comme
`i8x16` aujourd'hui. Un identifiant utilisateur `u32_count` est également
intact. Seul le lexème `u8` **exactement** devient un token.

En revanche `crates/1-frontend/axle_parser/src/types.rs:17-36`
(`parse_simd_sugar`) ne connaît aujourd'hui que les six spellings signés, et
laisse `u8x16` retomber sur `AxleType::Named` où sema le rattrape via
`parse_simd_vec_name`. Cette divergence devient une incohérence : **il faut
ajouter les quatre bras `u*` à `parse_simd_sugar`**, sinon les deux chemins
répondent différemment sur la même source.

> Note, sans action : `parse_simd_sugar` valide `lanes ∈ {2,4,8,16,32,64}` là où
> `parse_simd_vec_name` valide `total_bits ∈ {64,128,256,512}`. Les deux règles
> divergent déjà (`i8x2` passe l'une et pas l'autre). Hors périmètre ; noté pour
> que personne ne croie l'avoir cassé.

### D2 — AST

`crates/0-base/axle_ast/src/types.rs` : quatre variantes `AxleType::{U8, U16,
U32, U64}`, insérées **juste après `I64`** (l'`AxleType` n'est pas sérialisé,
l'ordre n'est qu'une question de lisibilité). Prédicats à étendre :
`is_primitive` (L90), `is_builtin` (L105), `is_numeric` (L123), `is_integer`
(L135), et `impl Display` (L147).

`crates/1-frontend/axle_parser/src/types.rs:109-145` (`parse_base_type`) :
quatre bras `Token::TypeU8 => Ok(AxleType::U8)`, etc.

### D3 — `HirType` : quatre variantes, insérées après `I64`

```rust
pub enum HirType {
    // === Primitives ===
    I8, I16, I32, I64,
    U8, U16, U32, U64,
    F32, F64,
    Bool,
    …
}
```

**Placement : après `I64`, pas en fin d'enum.** L'encodage bincode est
positionnel, donc l'insertion décale l'index de toutes les variantes suivantes à
l'intérieur de chaque `generic_body` sérialisé. Mais le bump de
`CURRENT_SCHEMA_VERSION` est de toute façon obligatoire (§5), et
`decode_checked` rejette alors le blob périmé au lieu de le mal décoder. La
stabilité des octets n'achète donc rien ; le placement se choisit pour la
lisibilité, et la lisibilité dit « les huit entiers ensemble ». C'est exactement
le raisonnement de l'entrée v33 du log de métadonnées.

`crates/2-sema/axle_sema/src/hir_builder/types/resolve_ctx.rs:37-48` : quatre
bras `AxleType::U8 => HirType::U8`, etc.

### D4 — Littéraux : pas de suffixe, le type cible décide

Axle n'a pas de suffixe de littéral et n'en gagne pas. La règle existante
(`hir_builder/expr/leaves/literals.rs:21`, `int_literal_with_target`) suffit :

```
let ty = match target {
    Some(t) if t.is_integer() => t.clone(),      // ← u8 arrive ici
    _ if value hors i32       => HirType::I64,
    _                         => HirType::I32,
};
```

- `let x : u8 = 200;` — le `target` est `U8`, la fenêtre est `[0, 255]`, 200
  passe. Rien de nouveau à écrire : il suffit que la table de plages connaisse
  `U8`.
- `let x : u8 = 300;` — hors fenêtre → `int_literal_out_of_range` (E0001),
  message existant, **à condition de corriger son rendu de type** (voir §4.6).
- `let x : u8 = -1;` — au niveau AST, `-1` est `Unary(Negate, IntLiteral(1))`
  (`axle_parser/src/expressions/prefix.rs:73`). La propagation de type cible ne
  traverse pas l'unaire (elle matche sur le `AstExprKind` directement,
  `stmt/var_decl.rs:28-91`). Le littéral `1` est donc typé `I32` et le `Neg`
  s'applique à un `i32`. **Le refus vient de l'assignabilité** : `i32` → `u8`
  croise la signedness, donc E0037 (§D6). C'est le bon message : « on ne mélange
  pas », avec le cast en solution — et ici aucun cast ne sauve `-1`, ce qui est
  précisément ce qu'on veut dire.
- `let x : u8 = 0 - 1;` — les deux opérandes prennent le type cible `U8` ? Non :
  la propagation ne traverse pas non plus le binaire. Les deux littéraux sont
  `I32`, l'expression est `I32`, et l'assignation croise la signedness → E0037.
- `let x : u8 = (0 as u8) - 1;` — là les deux opérandes sont `u8`, l'expression
  est `u8`, et le const-fold voit `0 - 1 = -1` hors de `[0, 255]` → E0001
  `int_literal_out_of_range` sur la fenêtre non signée. Correct : c'est un
  débordement de littéral, pas une erreur de mélange.
- `let x : u64 = 18446744073709551615;` — **traité par l'étape E1** (§D5).

### D5 — La charge du littéral passe en `i128` (étape E1, préalable)

Aujourd'hui, la chaîne de constantes est en `i64` de bout en bout :
`Token::IntLiteral(i64)` (`token.rs:317`), `ExpressionKind::IntLiteral(i64)`,
`HirExprKind::IntLiteral(i64)`, `int_eval::try_eval -> Option<i64>`,
`limits::fits(value: i64, …)`, `mul_induction::int_type_max -> Option<i64>`. Le
lexer **échoue** délibérément (`literals.rs:13-19`) sur un littéral qui ne tient
pas en `i64` — donc `18446744073709551615` n'est pas lexable, et `u64::MAX` est
inécrivable.

**Décision : élargir la chaîne littérale en `i128`**, dans une étape à part,
sans changement de comportement observable.

Portée : `Token::IntLiteral(i128)`, les quatre parseurs de
`axle_lexer/src/literals.rs`, `ExpressionKind::IntLiteral(i128)`,
`HirExprKind::IntLiteral(i128)`, `int_eval::try_eval -> Option<i128>`,
`limits::fits(value: i128, …)`, `int_type_max -> Option<i128>`, et les ~585
sites de production qui nomment `IntLiteral`. Le compilateur Rust guide la
migration site par site ; la grande majorité sont des motifs (`IntLiteral(n)`
lie simplement un `i128`) ou des littéraux (`IntLiteral(0)`).

Bénéfices annexes : `range::eval` (`eval.rs:61`) cesse de faire
`*n as i128` et le domaine d'intervalles, **déjà en `i128`**, reçoit enfin des
constantes de sa propre largeur ; `const_fold` peut plier en `i128` puis
vérifier contre la fenêtre du type, ce qui est exactement la discipline que
`fit_or_top` applique déjà côté intervalles.

**Pourquoi pas l'alternative moins chère.** Garder `IntLiteral(i64)` et y ranger
le *motif de bits* d'un `u64` (donc un nombre négatif pour tout `u64 > i64::MAX`)
signifie que 585 sites lisent une valeur signée là où la sémantique en veut une
non signée. `cse::key`, `const_fold`, `range`, `div_guard`, `strength_reduce` et
le contrôle de compte de décalage font tous de l'arithmétique dessus. C'est la
classe de bug « réponse fausse silencieuse » contre laquelle tout ce dépôt est
construit. **La seule alternative acceptable** si E1 est jugée trop large pour
un premier passage est de refuser explicitement le littéral hors `i64` avec un
diagnostic qui nomme le trou — jamais de motif de bits dans un champ signé.

### D6 — La règle de refus du mélange : E0037

**Un nouveau code, `E0037`** (premier libre du bloc « type & shape » — le bloc
va aujourd'hui jusqu'à `E0036`, et `E0037…E0280` sont entièrement libres selon
`.claude/docs/errors/catalogue.md:143-162`).

#### Ce qui déclenche E0037

Un helper unique dans `assignability`, appelé par cinq sites :

```rust
/// `true` when both sides are integers and they disagree on signedness — the
/// one shape a numeric join must refuse rather than widen.
pub fn signedness_conflict(a: &HirType, b: &HirType) -> bool
```

Sites :

| Site | Fichier | Comportement |
|---|---|---|
| `a + b`, `-`, `*`, `/`, `%` | `hir_builder/expr/binary/arith.rs:30` | E0037, nœud typé `Error` |
| `a == b`, `<`, `<=`, `>`, `>=`, `!=` | `hir_builder/expr/binary/cmp.rs:34` | E0037, nœud typé `Bool` (pas de cascade) |
| `a & b`, `\|`, `^` | `hir_builder/expr/binary/bit.rs:15` | E0037 |
| `let x : u32 = <i32 expr>;` et affectation | `hir_builder/stmt/var_decl.rs`, chemin d'assignation | E0037 **au lieu** du `var_decl_type_mismatch` (E0001) générique, pour que l'indice parle de signedness |
| argument d'appel / valeur de retour | via `assignability::numeric_assignable` | refus ; le diagnostic du site appelant devient E0037 quand `signedness_conflict` |

**Le compte de décalage est exempté.** `x << n` et `x >> n` ne joignent pas
leurs opérandes — le type du résultat est celui du LHS
(`bit.rs:50-55`). `u32 << i32` reste légal, exactement comme `i32 << i64`
l'est aujourd'hui. À écrire dans le commentaire de `bit::check`.

**Le mélange entier/flottant reste autorisé.** `u32 + f64 → f64`, comme
`i32 + f64` aujourd'hui. La règle ne concerne que deux entiers.

#### Le message

Dans `crates/2-sema/axle_sema/src/error/msg/arith.rs` :

```rust
def_error!(
    signed_unsigned_mix(signed_ty: &str, unsigned_ty: &str) = E0037,
    "cannot mix `{signed_ty}` and `{unsigned_ty}` in one operation: \
     one is signed, the other is not",
    hint = "convert one side explicitly — `… as {unsigned_ty}` or `… as {signed_ty}`. \
            Axle will not convert for you here: the same bits read as `-1` when \
            signed and as the largest possible value when unsigned, so an \
            implicit conversion would silently change what this operation means."
);
```

Les cinq règles : pas de jargon (« one is signed, the other is not »), un indice
qui dit quoi faire, les types concrets rendus par `pretty_type`, un seul
problème, langage humain. L'ordre des arguments est `(signé, non signé)` — les
sites d'appel trient, le message ne présume pas quel côté est lequel.

#### La règle de jonction

`assignability::promote_numeric` porte aujourd'hui deux verdicts dans un
`Option` (`None` = « non numérique » **et** « formes SIMD incompatibles »). Il
lui en faut trois. On introduit :

```rust
pub enum NumericJoin {
    /// The promoted type both operands coerce to.
    Ok(HirType),
    /// Both are integers, but one is signed and the other is not.
    SignednessMismatch,
    /// At least one side is not numeric, or two vector shapes disagree.
    NotNumeric,
}
pub fn join_numeric(a: &HirType, b: &HirType) -> NumericJoin
```

`promote_numeric(a, b) -> Option<HirType>` reste, comme mince enveloppe
(`Ok(t) => Some(t)`, sinon `None`), pour les appelants qui n'ont pas besoin de la
distinction. Les trois sites d'opérateur passent à `join_numeric`.

`numeric_rank` (`assignability/mod.rs:217`) **perd son `_ => return None`** et
devient exhaustif :

```
I8, U8   → 1
I16, U16 → 2
I32, U32 → 3
I64, U64 → 4
F32      → 5
F64      → 6
```

Les rangs égaux entre `i32` et `u32` ne sont jamais départagés, parce que
`join_numeric` a déjà répondu `SignednessMismatch` avant d'y arriver. Le
wildcard doit partir : laissé en place, `numeric_rank(&U32)` répondrait `None`
et l'arithmétique non signée retomberait silencieusement sur `lhs.ty` (§4.2).

#### L'assignabilité implicite ne traverse jamais la signedness

`assignability/rules.rs:270` (`numeric_assignable`) gagne une garde en tête :
si les deux côtés sont entiers et que la signedness diffère, `false`, dans
**tous** les `AssignContext`. Donc pas d'élargissement implicite `u32 → i64`
même s'il serait conservateur en valeur. Une seule règle, énonçable en une
phrase : *l'élargissement numérique implicite ne franchit jamais la signedness.*
On peut l'assouplir plus tard sans casser quoi que ce soit ; le durcir plus tard
casserait des programmes.

### D7 — `-x` sur un non signé : E0038

`crates/2-sema/axle_sema/src/hir_builder/expr/coerce/unary.rs:53-57` autorise
aujourd'hui `Neg` dès que `ty.is_numeric()`. Il faut le refuser sur les quatre
types non signés.

```rust
def_error!(
    negate_unsigned(ty: &str) = E0038,
    "`-` has no meaning on `{ty}`: an unsigned integer has no negative values",
    hint = "declare the value with a signed type (`i32`, `i64`, …) if it can be \
            negative; write `~x` for the bitwise complement; write `0 - x` for a \
            subtraction from zero, which wraps like every other Axle integer \
            operation."
);
```

`~x` (`BitNot`) reste autorisé sur non signé — c'est même le cas le plus utile
(`~(0 as u64)` vaut `u64::MAX`).

### D8 — Décalages : `>>` sur non signé est un `lshr`

`HirBitBinary` (`payloads.rs:196-201`) ne porte aujourd'hui **aucune**
signedness, et `crates/3-codegen/axle_codegen/src/hir_codegen/ops/mod.rs:88-91`
choisit `ashr` pour `Shr` et `lshr` pour `Ushr` — d'après l'opérateur, jamais
d'après le type. `u32 >> 1` émettrait donc `ashr` : faux.

**Décision : un champ `signedness` sur `HirBitBinary`, stampé par
`hir_analyses::scalar_signedness` depuis `b.lhs.ty`.**

```rust
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Signedness of the shifted / masked value, stamped by sema's
    /// `hir_analyses::scalar_signedness` from the **left** operand's type and
    /// read by codegen's `ops::bit` to pick `ashr` vs `lshr` on `>>` and
    /// `sext` vs `zext` when reconciling the widths of `& | ^`. The left
    /// operand is the source and not `unified_ty` because a shift does not
    /// promote: `u32 << i64_count` is a `u32`. For `& | ^` the two operands
    /// already agree on signedness — a disagreement is E0037 — so the left
    /// one answers for both.
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}
```

Sélection côté codegen :

| Op | `Signed` | `Unsigned` |
|---|---|---|
| `Shl` (`<<`) | `shl` | `shl` |
| `Shr` (`>>`) | `ashr` | **`lshr`** |
| `Ushr` (`>>>`) | `lshr` | `lshr` |

Deux tables à corriger, pas une :
`hir_codegen/ops/mod.rs:63-97` et son duplicata composé
`hir_codegen/assignment/assign.rs:144-149` (`x >>= y`).

`reconcile_bitop_widths` (`ops/mod.rs:106-129`) élargit aujourd'hui l'opérande
étroit avec `int_s_extend`. Sur non signé il faut `int_z_extend` : un `u32` dont
le bit de poids fort est mis se sign-étend vers le mauvais `i64`. Le stamp
répond.

`match_shift_width` (`ops/mod.rs:137-154`) reste inchangé : le compte est
toujours `zext`/`trunc`, ce qui est correct dans les deux signednesses.

**Alternative écartée** : réécrire `Shr → Ushr` en sema quand le LHS est non
signé. Moins de plomberie, mais ça détruit l'orthographe source que le LSP et
`--emit=hir` affichent, et ça met la charge sur *chaque* passe future qui
synthétise un décalage. Un stamp rafraîchi en phase d'analyses est idempotent et
s'auto-répare — c'est déjà l'argument des trois stamps existants.

### D9 — Casts

`classify_cast` (`hir_builder/expr/coerce/type_ops.rs:326`) énumère aujourd'hui
les paires entières à la main : 6 élargissements, 6 troncatures. Avec huit types
entiers, l'énumération monte à 28 + 28 + les reinterprets de même largeur. **Ne
pas l'énumérer** : remplacer la moitié entière par une règle pilotée par la
largeur.

```
si from.is_integer() && to.is_integer():
    wf = from.int_bit_width(),  wt = to.int_bit_width()
    wf <  wt  → CastKind::IntWidening
    wf >  wt  → CastKind::IntTruncation
    wf == wt  → CastKind::Reinterpret     // i32 as u32, u64 as i64
```

Le reste de la table (int↔float, float↔float, pointeurs) garde sa forme
énumérée, étendue aux `U*`.

Sémantique obtenue, et elle est celle de Rust :

| Cast | Instruction | Pourquoi |
|---|---|---|
| `u8 as i64` | `zext` | source non signée, valeur préservée |
| `i8 as u64` | `sext` | source signée : `-1i8 as u64 == u64::MAX`, comme Rust |
| `u64 as i8` | `trunc` | invariant en signedness |
| `i32 as u32` | rien (`Reinterpret`) | même largeur, réinterprétation de bits |

`CastKind::Reinterpret` doit accepter la paire entier↔entier de même largeur
côté codegen — il ne traite aujourd'hui que ptr↔ptr et ptr↔i64. **À vérifier et
étendre** dans `hir_codegen/expr/casts.rs` : sur deux entiers de même largeur
LLVM, c'est un no-op (la valeur traverse telle quelle).

**Le sens du champ `signedness` du cast change, et il faut le documenter.** Il
est aujourd'hui « la signedness de l'opérande source ». Il devient **« la
signedness qui sélectionne l'instruction »**, calculée par
`scalar_signedness::run` selon le `CastKind` :

| `CastKind` | source du stamp | instruction pilotée |
|---|---|---|
| `IntWidening` | `c.expr.ty` | `sext` / `zext` |
| `IntToFloat` | `c.expr.ty` | `sitofp` / **`uitofp`** |
| `FloatToInt` | **`c.to`** | `fptosi.sat` / **`fptoui.sat`** |
| tout le reste | inerte, `Signed` | — |

Sans ce recentrage, codegen devrait dériver la signedness de `c.to` lui-même,
c'est-à-dire prendre une décision de forme depuis le HIR — violation CONV-001.
Un champ, un producteur, une lecture aveugle.

`uitofp` et `fptoui.sat` **n'existent nulle part dans l'arbre** : le kernel
n'expose que `signed_int_to_float`
(`axle_codegen_kernel/src/builder/arith.rs:316`). Deux ajouts au kernel
(CONV : la mécanique LLVM brute vit dans le kernel), consommés par
`hir_codegen/expr/casts.rs`.

Note : `fptoui` n'est atteignable que depuis la stdlib — le cast float→int de
surface est refusé hors stdlib (`type_ops.rs:137`). Le chemin existe, il est
juste peu emprunté.

Deux autres bras à étendre dans `cast()` :

- `enum as <int>` (`type_ops.rs:70-86`) : le `matches!(to, I8|I16|I32|I64)`
  gagne les quatre `U*`.
- `ptr ↔ entier` (`type_ops.rs:384-385`) : accepte aujourd'hui `i64`
  uniquement ; accepter `u64` aussi (même largeur, et une adresse est
  naturellement non signée). Toujours pas `u32`, pour la même raison qu'on
  refuse `i32` : ça tronquerait sur un hôte 64 bits.

**`nuw` n'est pas franchi dans ce passage.** `narrow()`
(`casts.rs:115-138`) émet `trunc nsw` quand `narrowing_fit == SignedValue`. Cette
preuve vient de `range` / `relational::width_stamp` et est une preuve de
*valeur signée*. Sur une source non signée, l'attribut correspondant serait
`nuw`, et il demanderait sa propre preuve. Décision : **quand la source est non
signée, émettre la troncature nue, quel que soit `narrowing_fit`.** Direction
conservatrice nommée : on perd un repli `zext (trunc x) → x` que LLVM aurait pu
faire ; on ne peut pas miscompiler. `IntWrapFlags::NUW` reste sans consommateur
après cette feature, et c'est une réponse, pas un oubli. Le commentaire de
`NarrowingFit` (`signedness.rs:185-190`) réserve déjà explicitement ce cas à une
variante future ; la spec confirme qu'elle n'est pas créée ici.

### D10 — Débordement

Rien à faire, et c'est la bonne nouvelle.

`int_add` / `int_sub` / `int_mul`
(`axle_codegen_kernel/src/builder/arith.rs`) émettent des opérations nues,
documentées « two's-complement wrapping », sans `nsw` ni `nuw`. Les `uN`
enveloppent donc comme les `iN`, sans travail nouveau et avec la même sémantique
énoncée dans `hir_builder/expr/binary/arith.rs:9-21`.

`IntWrapFlags` (`builder/flags.rs`) reste la porte pour un appelant qui a
**prouvé** l'absence de débordement. Deux sites la franchissent aujourd'hui :
l'incrément d'induction de boucle (`loops/range/latch.rs`, `nuw` posé quand
`RangeSignedness::BothNonNeg`) et la troncature `nsw`. **Aucun des deux ne
change pour cette feature**, et aucun nouveau franchissement n'est légitime ici :
un `uN` qui enveloppe est un comportement défini du langage, pas une preuve à
annoter.

Ce qui reste vrai : le débordement de **littéral** à la compilation est refusé,
comme pour les signés (`const_fold` → `int_literal_out_of_range` /
`const_int_overflow`), simplement contre la fenêtre non signée.

### D11 — Affichage

Deux chemins, deux réponses, et un piège commun : un `u64 > i64::MAX` ne doit
jamais s'imprimer en négatif.

**`print` / `println`** (`hir_codegen/builtins/print.rs:123-159`). Aujourd'hui
`I8|I16|I32 → sext_to_i32 + "%d"`, `I64 → "%ld"`. `sext_to_i32` sur un `u8`
imprimerait `255` comme `-1`.

Ajout minimal — **un** spec, **un** symbole runtime :

- `crates/0-base/axle_common/src/abi/printf_spec.rs` :
  `PRINTF_LU_SPEC { fmt: "%lu", symbol: fn_name::PRINTF_LU }`.
- `crates/0-base/axle_common/src/abi/{fn_name,symbol}.rs` : `PRINTF_LU =
  "axle_printf_lu"` (CONV-005 : jamais de littéral inline côté compilateur).
- `crates/0-base/axle_common/src/abi/runtime_fn.rs` : la ligne de table.
- `crates/4-runtime/axle_runtime/src/ffi/ffi.rs` :
  `pub extern "C" fn axle_printf_lu(format: *const c_char, arg: u64) -> c_int`,
  jumeau exact de `axle_printf_ld`. Le runtime interprète lui-même la chaîne de
  format côté Rust (`decode_format` + `format_and_print` avec un
  `&dyn Display`) — il n'y a donc **aucun** problème de largeur de `unsigned
  long` sous MSVC : `%lu` est un jeton qu'Axle définit, pas un jeton de la libc.
- `print.rs` : `U8 | U16 | U32 | U64 → (&PRINTF_LU_SPEC, zext_to_i64(value))`.
  Un seul bras, un seul symbole, les quatre types couverts.

**Interpolation `"${x}"`** (`hir_builder/expr/coerce/string_concat.rs:54-60`).
Sema insère un appel de stringification avant que codegen ne voie quoi que ce
soit.

- `U8 | U16 | U32` → insérer un `Cast` vers `I64` (`IntWidening`, source non
  signée donc `zext`, exact puisque `u32::MAX < i64::MAX`) puis l'existant
  `text_sym::I64_TO_STRING`. **Zéro ajout stdlib.**
- `U64` → un nouveau `__u64ToString(v : u64) : string` dans `std/text`, plus sa
  constante dans `axle_common::abi::stdlib_text`. C'est le **seul** ajout stdlib
  de la feature, et il est là parce qu'un `u64` supérieur à `i64::MAX` ne peut
  pas emprunter le chemin signé sans mentir.

### D12 — SIMD : `signed` sort du type, la signedness rentre dans `elem`

```rust
Vec { elem: Box<HirType>, lanes: u32 }
```

`u8x16` porte `elem = U8` ; `i8x16` porte `elem = I8`. Les deux restent des types
distincts, ce qu'ils étaient déjà.

Inventaire des sites (91 occurrences textuelles de `HirType::Vec {`, dont 55
motifs `{ .. }` non concernés) :

**5 constructions de production** : `expr/vector_op.rs:69` (`VectorShape::vec`,
le constructeur canonique), `types/names.rs:42`, `types/resolve_ctx.rs:100`,
`stdlib_class/instantiate/subst.rs:97` et `:183`.

**8 lectures du champ** :

| Site | Ce qu'il décide | Devient |
|---|---|---|
| `expr/vector_op.rs:80-86` `VectorShape::from_vec_type` | le pont `HirType::Vec` → `VectorShape` — **le seul** | lit `elem` seul ; `from_hir_type_signed` disparaît |
| `assignability/mod.rs:240-257` | `sa == sb` fait de `u32x4 + i32x4` une erreur | `ea == eb` — la signedness est dans `elem` |
| `subst.rs:93-100`, `:179-187` | recopie | recopie sans le champ |
| `pretty/mod.rs:100-119` | l'orthographe `u8`…`u64` des voies | **supprimé** : `rec(elem)` rend `HirType::U8` → `"u8"` |
| `ops/arith.rs:51-53` | `sdiv`/`udiv` par voie | `elem.scalar_signedness()` |
| `assignment/assign.rs:339-341` | idem pour `v /= w` | idem |
| `ops/vector_div_guard.rs:26` | garde `INT_MIN/-1` par voie ou non | idem |

`VectorElem` (`expr/vector_op.rs`) possède **déjà** ses variantes `U8..U64` avec
`is_signed()`, `bit_tag()`, `name()`, `integer_mask()`. Ce qui change :

- `to_hir_type()` (`:210-219`) cesse d'être lossy : `U8 → HirType::U8`.
- `from_hir_type_signed(ty, signed)` (`:224-239`) **disparaît**.
- `from_hir_type(ty)` (`:243-274`) gagne les quatre bras `U*` ; son match sur
  `HirType` est exhaustif, donc la compilation casse tant que ce n'est pas fait.

**Conséquence à décider explicitement — l'auto-vectorisation non signée
s'allume.** `auto_vectorize` construit ses formes via
`VectorElem::from_hir_type` (`auto_vectorize/mod.rs:345`, `reduce.rs:144`) ;
elle n'a jamais touché `signed`. Dès que `from_hir_type` connaît les `U*`, une
boucle sur `u32[]` devient vectorisable. **Décision : on l'autorise.** Les
opérations vectorielles sont sélectionnées depuis `elem`, donc c'est correct par
construction, et la refuser demanderait une garde explicite qu'on ne saurait pas
justifier. Contrepartie obligatoire : relire `auto_vectorize/legality.rs` (qui
prend `elem: VectorElem` en `:23`) et livrer un `compile_pass` avec
`EXPECTED_EXIT` sur une boucle non signée auto-vectorisée (§8).

**`Vec<u32, 4>` devient épelable.** `resolve_ctx.rs:80-109` valide aujourd'hui
la voie contre `I8|I16|I32|I64|F32|F64` et pose `signed: true` en dur. La liste
gagne les `U*` et le champ disparaît. La forme générique `Vec<elem, lanes>`
accepte donc désormais les voies non signées, ce qu'elle refusait.

**Ce qui ne change pas** : le dispatch CPU (`axle_runtime/src/simd_dispatch/`,
clé sur `elem.name()`, trampolines flottants seulement), les builtins vectoriels
(ils lisent `shape.elem.is_signed()`, pas le type), `axle_fmt`, le lexer.

**Durcissement à assumer.** `vector_builtins/shape.rs:22` `type_matches_scalar`
compare l'argument scalaire à `elem.to_hir_type()`. Aujourd'hui `u8x16` accepte
un `i8` parce que `to_hir_type()` est lossy. Après, il exige un `u8`. C'est
cohérent avec la décision 2 et **ça casse le sample existant** (§8.3).

---

## 3. Tracé pipeline

| Étage | Crate | Ce qui change |
|---|---|---|
| Lexer | `axle_lexer` | tokens `TypeU8..TypeU64`, `KEYWORDS`, `primitive_ty::{U8..U64}` + `ALL`, `Display`, `UNIT_TOKENS`. Charge de `IntLiteral` en `i128`. **Cassant** : `u8`…`u64` réservés |
| Parser | `axle_parser` | `parse_base_type` : 4 bras ; `parse_simd_sugar` : 4 voies `u*` ; charge littérale `i128` |
| AST | `axle_ast` | `AxleType::{U8..U64}` après `I64` ; `is_primitive/is_builtin/is_numeric/is_integer/Display` ; `ExpressionKind::IntLiteral(i128)` |
| HIR — type | `axle_hir` | `HirType::{U8..U64}` après `I64` ; `HirTypeRef::{U8..U64}` après `I64` ; `scalar_signedness` classe `Unsigned` ; `is_integer`, `is_numeric`, `int_bit_width`, `storage_size_bytes`, `mono_dimension`, `alias_class`, `single_slot_alias_class`, `tier`, `peel`, `is_by_value_scalar`, `fits_in_ssa_value` |
| HIR — nœud | `axle_hir` | `HirBitBinary.signedness` (nouveau champ) ; `HirExprKind::IntLiteral(i128)` ; `Vec { elem, lanes }` (champ `signed` retiré) ; `VectorElem::to_hir_type` non lossy, `from_hir_type_signed` supprimé |
| AST→HIR | `axle_sema` | `resolve_ctx` : 4 bras + voies SIMD `u*` ; `int_literal_with_target` sur `i128` |
| Check (lowering) | `axle_sema` | **E0037** (mélange) aux 5 sites ; **E0038** (`-x` non signé) ; `join_numeric` ; `numeric_rank` exhaustif ; `numeric_assignable` ne franchit pas la signedness ; `classify_cast` piloté par la largeur |
| Pre-pass | `hir_passes` | `const_fold` / `int_eval` en `i128`, fenêtres non signées ; `cse::key::width_tag` : 4 tags distincts (§4.1) ; `strength_reduce` : forme non signée ; les 3 `is_scalar` open-codés |
| Analyse | `hir_analyses` | `scalar_signedness` **devient obligatoire** (tier `Lower`), stampe aussi `HirBitBinary` et recentre le stamp de cast ; `tyrange::int_type_range` exhaustif + fenêtres non signées ; `int_transfers` `Div`/`Mod`/`Shr` paramétrés par signedness ; `index_signedness` : un local non signé est `KnownNonNeg` par type ; `div_facts` produit `UnsignedZeroGuardOnly` ; `mul_induction::int_type_max` en `i128` |
| Codegen | `axle_codegen` | `types.rs` : 4 bras ; `ops/mod.rs` + `assignment/assign.rs` : `ashr`/`lshr` selon le stamp, `zext` dans `reconcile_bitop_widths` ; `casts.rs` : `uitofp`, `fptoui.sat`, `Reinterpret` int↔int, `match_int_width` ; `magic_div::try_lower` refuse le non signé ; `print.rs` : bras `U*` ; `builtins/{sortkey,hash,cmp3}.rs`, `concurrency/thunk.rs` : bras `U*` explicites |
| Kernel codegen | `axle_codegen_kernel` | `unsigned_int_to_float` (`uitofp`) et `float_to_unsigned_int_sat` (`fptoui.sat`) |
| Runtime / ABI | `axle_runtime`, `axle_common` | `axle_printf_lu` + `symbol::PRINTF_LU` + `fn_name::PRINTF_LU` + `PRINTF_LU_SPEC` + ligne `runtime_fn` |
| Stdlib | `axle_stdlib` | **un seul** ajout : `__u64ToString(v : u64) : string` dans `std/text` + `abi::stdlib_text::U64_TO_STRING` |
| Métadonnées | `axle_hir` | `CURRENT_SCHEMA_VERSION` 33 → 34 → 35 ; deux entrées `METADATA_VERSIONS.md` ; `PINNED_SCHEMA_VERSION` re-épinglé |
| Samples | `tests/samples` | §8 |

Aucune case « codegen détecte » : chaque décision de forme est un champ stampé
en sema (`signedness` sur arith / cmp / cast / **bit**, `elem` sur `Vec`,
`DivGuard` sur les divisions) et codegen ne fait que le lire.

---

## 4. Les huit pièges silencieux

Ce sont les endroits où l'ajout de quatre variantes **ne casse pas la
compilation** et produit une réponse fausse. Ils sont classés par gravité. Aucun
n'est trouvable par le compilateur : il faut aller les corriger à la main.

### 4.1 `cse::key::width_tag` — collision d'empreinte, miscompile

`crates/2-sema/axle_sema/src/hir_passes/cse/key.rs:69-72` :

```rust
fn width_tag(ty: &HirType) -> u8 { match ty { I8 => …, I64 => …, _ => 0 } }
```

Le commentaire du site dit pourquoi il existe : « so two structurally-identical
all-literal trees of different widths never share a fingerprint ». Avec
`_ => 0`, un arbre littéral `u32` et le même arbre en `i32` reçoivent le même
tag et **CSE les fusionne**. C'est un miscompile silencieux. Les quatre types
prennent quatre tags distincts, et le wildcard part.

### 4.2 `numeric_rank` — `_ => return None`

`crates/2-sema/axle_sema/src/assignability/mod.rs:225`. Sans correctif,
`promote_numeric(u32, u32)` répond `None`, l'arithmétique retombe sur `lhs.ty`,
et le nœud est typé sans qu'aucun diagnostic ne soit émis. Enumération exigée.

### 4.3 `numeric_assignable` — `.unwrap_or(0) <= .unwrap_or(u8::MAX)`

`crates/2-sema/axle_sema/src/assignability/rules.rs:286`. Avec un `numeric_rank`
qui répond `None`, l'expression devient `0 <= 255` = `true` : **toute** paire
d'entiers non signés serait assignable dans `VariableInit`, y compris les
rétrécissements. Corrigé par 4.2, mais la garde de signedness de D6 doit être
posée **avant** les `unwrap_or`, pas après.

### 4.4 `tyrange::int_type_range` — `_ => return None`

`crates/2-sema/axle_sema/src/hir_analyses/range/tyrange.rs:31-34`. `None` vaut
⊤ (`fit_or_top`), donc **toute** borne d'intervalle sur une valeur non signée
est perdue : plus d'élision de borne, plus d'élision de garde de division, plus
de `narrowing_fit`. Sain mais aveugle. À énumérer, avec les fenêtres :

```
U8  → [0, 255]
U16 → [0, 65535]
U32 → [0, 4294967295]
U64 → [0, 18446744073709551615]
```

Toutes tiennent confortablement en `i128` — le domaine (`Interval::Range { lo:
i128, hi: i128 }`, `axle_sema_kernel/src/interval/mod.rs:19-34`) n'a **pas**
besoin d'être élargi, ni doublé d'un domaine non signé.

**La soustraction ne demande aucune règle nouvelle, et il faut le dire.**
`a - b` sur `u32` avec `a < b` enveloppe vers le haut ; l'intervalle résultat
n'est donc pas `[lo_a - hi_b, hi_a - lo_b]`. Mais la discipline existante le
gère déjà : le transfert calcule la borne naïve puis la passe à `fit_or_top`,
qui **écrase à ⊤ tout intervalle qui ne tient pas entièrement dans la fenêtre du
type**. `[0,10] - [0,10] = [-10,10]`, qui ne tient pas dans `[0, 4294967295]`,
donc ⊤. C'est exactement la même règle qui protège déjà `i32` de son propre
enveloppement (`test_fit_or_top_interval_one_past_type_max_is_top`). Le seul
travail est de fournir la bonne fenêtre. **À verrouiller par un test nommé**
(§8.4) parce que c'est un raisonnement qu'un futur lecteur pourrait défaire en
croyant « optimiser ».

### 4.5 `int_transfers` — `Div`, `Mod`, `Shr` sont à sémantique signée

`crates/2-sema/axle_sema/src/hir_shared/int_transfers.rs:54-104` est la SSOT de
trois consommateurs (`range::eval`, `range::eval_pure`,
`hir_builder::bounds::infer`) et son doc-comment enregistre qu'ils divergeaient
autrefois. `Interval::div` (`transfers.rs:225`), `rem_by` (`:184`) et `shr_by`
(`bitwise.rs:81`, arithmétique) sont les versions signées ; `ushr_by`
(`bitwise.rs:97`) est la logique. La table doit recevoir la signedness du nœud
et router `Div`/`Mod` vers la forme non signée et `Shr` vers `ushr_by` quand le
type est non signé. Ne pas le faire n'est pas un miscompile — les transferts
signés sont plus larges que la vérité non signée seulement dans un sens — mais
c'est un raisonnement qu'il faut vérifier explicitement, pas supposer.

### 4.6 `int_literal_out_of_range` imprime `<sized int>`

`crates/2-sema/axle_sema/src/error/msg/types.rs:246` a un `_ => "<sized int>"`.
Un `let x : u8 = 300;` afficherait « out of range for `<sized int>` ». Les quatre
bras, ou mieux : router par `pretty_type` comme partout ailleurs (CONV-009).

Dans la foulée, la signature `int_literal_out_of_range(value: i64, …, range:
(i64, i64), …)` passe en `i128` avec l'étape E1, et `limits::signed_range_of`
est renommé **`int_range_of(ty) -> Option<(i128, i128)>`** — le nom actuel ment
dès qu'il rend une fenêtre non signée.

### 4.7 Quatre prédicats `is_scalar` / `is_integer` open-codés

Quatre copies de la même question, toutes en `matches!` donc silencieusement
`false` pour un `U*` :

| Fichier | Ligne | Effet d'un `false` |
|---|---|---|
| `hir_passes/gather_prefetch/recognise.rs` | 338 | un doublon exact de `HirType::is_integer()` — **le supprimer** et appeler la méthode |
| `hir_passes/drop_insertion/mod.rs` | 561 | `is_returnable_pod` → chemin conservateur de lecture ; sûr, mais c'est un changement de comportement réel |
| `hir_passes/upsert_idiom/recognise.rs` | 175 | l'idiome upsert ne se reconnaît plus sur non signé |
| `hir_analyses/relational/fault_lower/recognise.rs` | 263 | idem pour le fault-lowering |

Plus deux gardes d'optimisation qui perdent simplement leur effet et qu'on
étend : `hir_passes/strength_reduce.rs:124` (le `mul→shl` / `div→shr`, alors que
le `div→lshr` non signé est le cas *le plus facile*) et
`hir_analyses/loop_invariant_divisor.rs:203` (`matches!(expr.ty, I64)`).

Et un wildcard qu'on peut laisser mais qu'il vaut mieux compléter :
`hir_analyses/field_layout.rs:172` `align_rank`, dont le commentaire justifie
déjà le défaut (« can only cost density ») ; ajouter `u8→1, u16→2, u32→4` pour
la qualité de packing.

### 4.8 `alias_class` — un mauvais verdict est un miscompile TBAA

`crates/0-base/axle_hir/src/ty/alias.rs`. Le module dit lui-même : « a TBAA tag
is a claim […] a wrong class is a miscompile with no diagnostic — not a lost
optimisation ». Le match est exhaustif, donc la compilation cassera — mais le
verdict à écrire n'est pas celui que le doc-comment suggère.

**`U8` prend `AliasClass::I8`, `U16` → `I16`, `U32` → `I32`, `U64` → `I64`.** La
signedness n'est **pas** une distinction d'aliasing : `u32*` et `i32*` désignent
la même mémoire, et leur donner des classes disjointes autoriserait LLVM à
réordonner un store `u32` par-dessus un load `i32` de la même adresse. Idem pour
`single_slot_alias_class`.

La phrase du doc « Every numeric width is its own class » doit être amendée en
« every numeric *width* is its own class ; signedness is not an aliasing
distinction, so `u32` shares `I32` ».

### Bonus — deux `Option<i64>` trop étroits

- `hir_analyses/mul_induction.rs:255-263` `int_type_max -> Option<i64>` :
  `u64::MAX` n'y tient pas. Élargir en `i128` (le résultat ne sert qu'à un poids
  de branche, donc sous-compter serait la direction sûre, mais élargir coûte une
  ligne).
- `hir_builder/int_eval/limits.rs` : traité par E1.

---

## 5. Format sérialisé

`stdlib_meta.bin` est du **bincode 2 positionnel** : il n'est pas
auto-descriptif, il ne « saute » pas un champ manquant, il lit les octets
suivants comme ce que la structure courante dit venir ensuite.
`#[serde(default)]` ne protège de rien ici — le préambule de
`crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md` l'énonce
explicitement.

`HirType` entre dans le blob **entier**, via
`HirFunctionExport::generic_body: Option<HirFunction>`
(`stdlib_metadata/types.rs:396`) et `HirTraitMethodExport::default_body`
(`:322`). `HirTypeRef` (`:493-552`) est le miroir superficiel des signatures.

### Ce qui bouge

- **Deux bumps**, un par étape qui change une forme sérialisée :
  - **v34** — `HirExprKind::IntLiteral` passe de `i64` à `i128` (étape E1).
  - **v35** — quatre variantes insérées dans `HirType` après `I64`, quatre dans
    `HirTypeRef` après `I64`, le champ `signed` retiré de `HirType::Vec`, le
    champ `signedness` ajouté à `HirBitBinary` (étapes E2/E3/E8).
- `CURRENT_SCHEMA_VERSION` (`stdlib_metadata/types.rs:53`).
- `PINNED_SCHEMA_VERSION` (`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs:381`).
- Une entrée par bump dans `METADATA_VERSIONS.md`, au format des entrées
  existantes : `## vN`, puis (a) ce qui a changé, (b) **pourquoi les octets
  bougent**, (c) ce que coûterait le mauvais décodage. Pour v35, ajouter le
  paragraphe `**Snapshot:**` de la forme v33 : quatre variantes sans charge utile
  ne déplacent pas `size_of::<HirType>() == 40`, donc le canari de taille de
  `ffi_symbols.rs:404-416` reste vert — **la version est la seule garde**.
  (v34 déplace probablement `size_of::<HirExprKind>` ; mesurer et re-épingler.)

### Pourquoi `HirTypeRef` gagne aussi les quatre variantes

Sans elles, les convertisseurs `HirType → HirTypeRef`
(`axle_stdlib/build_modules/metadata.rs:701`, `:780`,
`axle_runtime/build.rs:714`) devraient mapper `U32` sur `I32` avec perte, et
toute signature stdlib épelée `u32` se relirait `i32` dans la compilation
utilisateur. Même placement, même raison.

### Le piège de reconstruction

`axle_cli` **embarque** le blob à sa propre compilation. Bumper le schéma sans
reconstruire `-p axle_cli` produit un `axle.exe` dont la constante dit v35 et
dont le blob dit v34 → le `expect` de `axle_cli/src/pipeline/mod.rs:103` panique
à chaque invocation avec « the axle binary is corrupted — please reinstall ». Le
garde-fou d'empreinte de `axle_stdlib/build_modules/fingerprint.rs` hache les
**sources stdlib**, pas la définition Rust de `HirType` : il ne verra rien.

**Ordre de reconstruction obligatoire après E1 et après E3 :**
`cargo build -p axle_runtime && cargo build -p axle_stdlib && cargo build -p axle_cli`.

---

## 6. Le consommateur immédiat — `gather_prefetch`

`crates/2-sema/axle_sema/src/hir_passes/gather_prefetch/mod.rs:196-258`.

### Ce qui existe

`clamped_lookahead` produit `(0 <= j+D && j+D < len(index)) ? (j+D) : 0`. Le
commentaire de 14 lignes (`:214-227`) explique pourquoi la borne basse est
demandée alors qu'un `<` non signé suffirait :

> A single `<` would be enough if it were **unsigned** […] `signedness` has a
> single declared producer — `hir_analyses::scalar_signedness` — which […]
> re-derives the field from `unified_ty`. Every Axle scalar integer is signed,
> so whatever a minting pass writes there is overwritten with `Signed` before
> codegen reads it. An `Unsigned` stamp here is not a request; it is a comment
> that compiles.

Le diagnostic de la passe est exact, et il donne la solution : **il faut un
type, pas un champ.** Un stamp posé par une passe est écrasé par le producteur
déclaré ; un `unified_ty` non signé est re-lu par ce même producteur et survit.

### Ce que ça devient

Remplacer le `LogicBinary(And)` de deux `CmpBinary` par **une** comparaison
dont le type unifié est non signé :

```
CmpBinary {
    op: Less,
    lhs: Cast { expr: shifted, to: U64, kind: Reinterpret },   // i64 → u64, même largeur
    rhs: Cast { expr: len,     to: U64, kind: Reinterpret },
    unified_ty: HirType::U64,
    signedness: <écrit par scalar_signedness, qui re-dérive Unsigned depuis U64>
}
```

`scalar_signedness::run` re-dérive `Unsigned` depuis `unified_ty = U64` : le
stamp survit à la phase d'analyses, ce qui est tout l'enjeu.

Bilan des nœuds mintés : on supprime le second littéral `0`, le `CmpBinary`
`GreaterEq`, le `LogicBinary(And)` et **une copie renumérotée complète du
sous-arbre `shifted`** (qui contient l'affine `j`, potentiellement large) ; on
ajoute deux `Cast`. Côté IR, un `icmp ult` remplace `icmp sge` + `icmp slt` +
`and`, **par itération**, puisque le hint vit dans le corps de boucle.

À supprimer en même temps : le bloc de justification `:214-227`, le paragraphe
`//!` « Both bounds are asked for. » (`:43-49`), et le disclaimer « not
load-bearing » du helper `cmp` (`:337-355`), qui devient faux.

Tests à réécrire :

- `tests.rs:213` `test_gather_prefetch_clamps_both_ends_of_the_lookahead` →
  renommé et réécrit : il assertait un `And` de deux comparaisons, il doit
  asserter **une** `CmpBinary(Less)` dont `unified_ty == HirType::U64`.
- `tests.rs:906` `test_gather_prefetch_clamp_survives_the_scalar_signedness_stamp`
  **garde son nom et sa raison d'être**. Il faisait tourner
  `gather_prefetch::run` puis `scalar_signedness::run` et vérifiait que la garde
  survit. Il vérifie maintenant que le stamp `Unsigned` survit — c'est très
  exactement ce que ce test a été écrit pour observer.
- `tests/samples/compile_pass/optimize/gather_prefetch_guarded_gather_stays_in_range.axle`
  (`// EXPECTED_EXIT: 42`) **doit rester vert sans modification**. C'est la preuve
  que la réécriture préserve le comportement.
- `crates/6-tools/axle_cli/tests/gather_prefetch_opt.rs` (cible `-O2`) gagne une
  assertion IR : le bloc de hint contient `icmp ult` et ne contient pas
  `icmp sge`. Elle se voit rouge en revenant à la forme à deux bornes.

---

## 7. Découpage en étapes

Chaque étape compile, passe `cargo test --workspace`, `clippy` et les watchdogs
seule. L'ordre est celui des dépendances.

**État : E1 à E13 sont faits. Le chantier `uN` est clos** ; ce qui reste est
listé en §9 (génériques stdlib sur `uN`) et n'en fait pas partie.

Ce que les dernières étapes ont réellement trouvé, et qui n'était pas dans le
plan :

- **E10 était un miscompile vivant, pas une amélioration.** `HirBitBinary` ne
  portait aucune signedness et codegen lisait l'*opérateur* : `Shr` valait
  `ashr` quoi qu'on décale. `u32(4000000000) >> 1` répondait 4147483648.
  Deux tables (l'opérateur binaire et `x >>= y`), plus
  `reconcile_bitop_widths` qui sign-étendait un opérande non signé étroit et
  laissait passer les bits hauts inventés à travers le masque.
- **E8 a fait tomber le vrai défaut du modèle SIMD.** Le drapeau `signed` à
  côté d'`elem` mettait un fait à deux endroits ; les deux orthographes de
  `u8x16` les remplissaient différemment. Le champ est supprimé.
- **E11 s'est résolu par une suppression.** `DivGuard::UnsignedZeroGuardOnly`
  existait sans producteur : la forme de la garde se lit sur
  `HirArithBinary::signedness` au site d'émission, et
  `const_int_div_strength_reduce` avait déjà sa branche non signée explicite.
  Une seconde façon d'encoder le même fait est le canal de dérive que ce
  chantier passe son temps à fermer, donc la variante part.
- **E9/4.5 ne demandait aucun code.** Les transferts signés (`div`, `rem_by`,
  `shr_by`) sont corrects sur des opérandes non signés parce que `fit_or_top`
  les confine à `[0, max]`, et sur des entrées non négatives signé et non signé
  calculent la même chose. La prémisse est le *confinement*, pas le nom du
  type — donc elle est verrouillée par un test nommé plutôt que supposée.
- **Une règle de plus sur les littéraux.** L'échelle par défaut va désormais
  `i32 → i64 → u64` : sans elle `18000000000000000000 - x` est refusé pour
  débordement d'`i64`, un type que le programme n'a jamais demandé. Aucun
  diagnostic existant ne change, une déclaration fournissant toujours une cible.

---

**Historique des étapes.** Le découpage a moins tenu que prévu, et pour une
raison qui vaut d'être écrite : **E4 rend les types écrivables, donc E4 rend
écrivable tout ce qui les concerne**. Chaque étape suivante s'est révélée être
non pas une amélioration mais une condition pour que E4 soit livrable :

- **E6 (E0037)** — sans lui, `u32 + i32` compile et la réponse dépend du rang,
  c'est-à-dire de l'ordre où l'utilisateur a écrit les opérandes.
- **E7 (casts)** — sans lui, l'indice de E0037 recommande `… as u32`, qui
  n'existe pas. Un diagnostic qui ment est pire que pas de diagnostic.
- **E5 (`scalar_signedness` obligatoire)** — sans lui, `-O0` émet `sdiv` pour
  `u32 / 2`. Ce n'est pas une optimisation perdue, c'est une réponse fausse.
  `opt_floor_equivalence` l'a attrapé sur le sample de E4, exactement là où
  CONV-037 dit qu'il doit mordre.
- **E12 (l'affichage `u64`)** — E2 l'avait laissé en erreur interne, ce qui
  était tolérable tant qu'aucune source ne pouvait atteindre un `u64`.

Reste E8 (retirer `Vec::signed`), E9 (les pièges de §4 non encore rencontrés),
E10 (`>>` non signé), E11 (division / magic multiply), E13 (`gather_prefetch`).

Une règle a dû être ajoutée, absente du plan : **un littéral entier nu prend le
type de l'opérande non signé en face** quand la valeur y entre. Sans elle,
`a != 255` sur un `u8` est un mélange, et E0037 rend les quatre types
inutilisables — chaque comparaison à une constante exigerait un cast. Elle ne
s'applique **pas** au côté signé, et l'asymétrie est délibérée : là, la
promotion existante accepte déjà le littéral, et adopter changerait ce qu'un
programme calcule (`a + 100` sur un `i8` vaut 200 aujourd'hui, et -56 si le
littéral devenait `i8`).

Trois écarts au plan, décidés à l'écriture :

- **Le schéma est passé de 33 à 34, pas à 35.** Le plan comptait deux bumps
  parce qu'il comptait deux étapes ; les deux changements de forme ont atterri
  dans le même commit, donc un seul bump les couvre. Il en reste un dû si E4
  déplace encore une variante sérialisée.
- **`ty/peel.rs` n'a pas eu besoin de l'`ORGANIC_ALLOWLIST`.** Les onze matchs
  exhaustifs qu'il porte ont grandi de quatre lignes chacun, mais le compte de
  production est resté sous le plafond — `check_file_lengths.sh` est vert sans
  entrée. La prévision de ~455 lignes était pessimiste.
- **`scalar_signedness` n'est plus une table.** Le plan la traitait comme un
  site à trancher variante par variante ; elle est maintenant *dérivée* de
  `int_kind`, donc le verdict pour `uN` n'a été écrit nulle part — il tombe de
  la largeur. Même chose pour `is_integer`, `int_bit_width`, `alias_class`,
  `single_slot_alias_class`, `int_bits` et `width_tag`.

---

### E1 — Élargir la charge des littéraux entiers en `i128` ✅

**Sortie** : le compilateur se comporte à l'identique ; un littéral décimal ou
hexadécimal jusqu'à `u64::MAX` traverse lexer → AST → HIR sans erreur de lex.

**Fichiers** : `axle_lexer/src/{token.rs,literals.rs}` ;
`axle_ast` (`ExpressionKind::IntLiteral`) ; `axle_parser` (dont le
`u64::try_from` de `types.rs:345`) ; `axle_hir/src/expr/mod.rs`
(`HirExprKind::IntLiteral(i128)`) ; `axle_sema` (~184 sites, dont
`int_eval/{mod,limits}.rs`, `const_fold.rs`, `range/eval.rs:61`,
`cse/key.rs`, `strength_reduce.rs`, `bounds/`, `global_const_eval.rs`) ;
`axle_codegen/src/hir_codegen/expr/leaves/literals.rs` ;
`axle_fmt`, `axle_lsp`, `axle_mcp`.

`limits::signed_range_of` devient `int_range_of(ty) -> Option<(i128, i128)>`
(le renommage arrive ici, pas en E4, pour ne pas toucher deux fois aux
appelants). `mul_induction::int_type_max -> Option<i128>`.

**Schéma** : bump v34 + entrée `METADATA_VERSIONS.md` + re-pin
`PINNED_SCHEMA_VERSION` + re-mesure du snapshot `size_of`.

**Garde** : un `compile_pass` qui écrit `9223372036854775807` (`i64::MAX`) puis
le renvoie modulo 256, avec `EXPECTED_EXIT`. Sans E1 il compile déjà ; c'est le
`18446744073709551615` de l'étape E4 qui prouvera l'élargissement. Ici la garde
est simplement : **aucun sample existant ne change de résultat**.

---

### E2 — Les quatre variantes `HirType` et leurs verdicts ✅

**Sortie** : `HirType::{U8..U64}` existent, tous les matchs exhaustifs sont
tranchés, aucune surface utilisateur ne les atteint encore.

Ce que l'exhaustivité a réellement fait remonter, au-delà des verdicts prévus —
quatre sites choisissaient une instruction que la signedness gouverne, et
aucun n'avait de quoi la lire :

- `match_int_width` (codegen) décidait `sext` contre `zext` **à partir de la
  largeur LLVM**, qui ne distingue pas un `u32` d'un `i32`. Il prend
  désormais le témoin en paramètre, et les quatre appelants le fournissent :
  le stamp du cast pour `IntWidening` / `IntTruncation`, le type unifié pour
  la coercition d'opérande (les deux ne peuvent pas diverger, le mélange étant
  refusé en sema), `Signed` pour un tag d'enum.
- `cmp3` portait un `enum Signedness` privé — une seconde orthographe de
  `ScalarSignedness`. Supprimé ; le prédicat se lit sur le type.
- `sortkey` avait deux fonctions pour une opération à deux étapes paramétrées
  (étendre selon la signedness, basculer le bit de signe si signé). Une seule
  reste.
- `decompose::peel_widening_int_cast` pelait un cast dès que
  `outer >= inner` — vrai pour `u64 as i64`, qui change la valeur de tout ce
  qui dépasse `i64::MAX`. Il demande maintenant `IntKind::fits_in`.

Et un gain tombé du type plutôt que d'un dataflow : `strength_reduce` exigeait
une preuve de non-négativité pour réduire `x / 2^n`. Un dividende non signé
n'en a pas besoin, donc `u32 / 8` devient un décalage même quand c'est un
champ, un retour d'appel ou un arbre arithmétique — des formes que la preuve
par flot ne couvrait pas.

**Fichiers** : `axle_hir/src/ty/{mod,classify,dimension,peel,alias,tier}.rs`.

Verdicts à écrire, un par un :

| Fonction | Verdict pour `U8..U64` |
|---|---|
| `scalar_signedness` | **`ScalarSignedness::Unsigned`** |
| `is_integer` | `true` |
| `is_float` | `false` |
| `is_numeric` | dérivé (`is_integer \|\| is_float`) |
| `int_bit_width` | `8 / 16 / 32 / 64` |
| `storage_size_bytes` | `1 / 2 / 4 / 8` |
| `alias_class`, `single_slot_alias_class` | **`I8 / I16 / I32 / I64`** (§4.8) — jamais une classe neuve |
| `mono_dimension` | **`None`** (§9 : les génériques stdlib sur `uN` sont hors périmètre ; `None` déclenche `generic_arg_no_flat_abi`, un refus net, plutôt qu'un aliasing silencieux avec `ArrayList<i32>`) |
| `is_by_value_scalar`, `fits_in_ssa_value` | `true` |
| `enum_payload_drop`, `is_pointer_like`, `is_freeable`, `is_dynamic_array`, `is_static_array`, … | même bras que les `I*` |
| `alloc_tier`, `type_tier` | même bras que les `I*` |
| `peel_*` | même bras que les `I*` |

**Fichiers > 450 lignes** : `ty/peel.rs` est à 411 lignes de production et 11
matchs exhaustifs le portent à ~455. Il a exactement la forme allowlistée de
`ty/classify.rs` (un verdict énuméré par variante, aucune coupe naturelle) :
**ajouter une entrée à `ORGANIC_ALLOWLIST` dans
`tools/watchdogs/check_file_lengths.sh`** avec la justification « sibling of
ty/classify.rs ». Vérifier aussi `expr/vector_op.rs` (428 lignes de production,
qui perd `from_hir_type_signed` en E8 et devrait rester sous le plafond).

**Garde** : test unitaire `test_scalar_signedness_unsigned_types_are_unsigned`
et `test_alias_class_unsigned_shares_the_signed_width_class` — le second se voit
rouge en donnant à `U32` une classe distincte.

---

### E3 — `HirTypeRef`, sérialisation, métadonnées ✅ (fait avec E2)

**Sortie** : le blob se reconstruit, `decode_checked` rejette proprement un blob
v34.

**Fichiers** : `axle_hir/src/stdlib_metadata/types.rs` (4 variantes après `I64`
+ `CURRENT_SCHEMA_VERSION = 35`), les convertisseurs
`axle_stdlib/build_modules/metadata.rs:701,780`,
`axle_runtime/build.rs:714`, `axle_sema/src/hir_builder/stdlib_class/type_ref.rs`,
`axle_lsp/src/completion/type_ref.rs`,
`axle_stdlib/build.rs:1034` (`ast_type_to_shallow_ref`, qui a un `_ =>` menant à
`User("<unmodeled>")` : **le compléter à la main**, il ne cassera pas).

`METADATA_VERSIONS.md` + `PINNED_SCHEMA_VERSION`. Puis la triple reconstruction
(§5).

---

### E4 — Surface : tokens, AST, parseur, résolution, littéraux ✅

**Sortie** : `let x : u8 = 200;` compile et vaut 200 ; `let x : u32 = 300;`
compile ; `let x : u64 = 18446744073709551615;` compile.

**Fichiers** : `axle_lexer/src/{keywords,token,token_display}.rs` ;
`axle_ast/src/types.rs` ; `axle_parser/src/types.rs` (`parse_base_type` +
`parse_simd_sugar`) ; `axle_sema/src/hir_builder/types/resolve_ctx.rs` ;
`axle_sema/src/pretty/mod.rs` ; `int_eval/limits.rs` (fenêtres non signées) ;
`error/msg/types.rs:246` (§4.6).

**Cassant** : documenter dans `CHANGELOG.md` sous **Breaking** — `u8`, `u16`,
`u32`, `u64` sont réservés ; un identifiant portant ce nom doit être renommé.

**Gardes** : `compile_pass/types/unsigned_decl_and_print.axle` (déclaration,
affichage, `EXPECTED_EXIT`) ; `compile_fail/types/unsigned_literal_out_of_range.axle`
(`// EXPECT_ERROR: E0001`, `let x : u8 = 300;`).

---

### E5 — `scalar_signedness` devient obligatoire ✅

**Sortie** : la passe tourne à tous les niveaux d'optimisation.

```
- optional(analysis!("scalar_signedness", scalar_signedness::run)),
+ analysis!("scalar_signedness", scalar_signedness::run),
```

`crates/2-sema/axle_sema/src/hir_analyses/schedule.rs:250-255`. Le commentaire
au-dessus est réécrit : le stamp par défaut `Signed` n'est plus conservateur, il
est faux pour un opérande non signé, donc la ligne est de tier `Lower` et sa
porte est `always`.

Vérifier que `check_order`'s deux règles de tier restent satisfaites (aucun
`Optimise` avant un `Verify`, aucun `Verify`/`Lower` qui `requires` un
`Optimise`). `scalar_signedness` n'a pas de `requires`.

**Gardes**, et elles se voient rouges toutes seules :
- N'importe quel `compile_pass` non signé avec `EXPECTED_EXIT` (le harnais
  compile à `-O0`, où `run_optional == false`).
- `crates/6-tools/axle_cli`'s `opt_floor_equivalence` (moitié comportement de
  CONV-037).
- **Nouveau watchdog** `check_signedness_pass_is_mandatory.sh` (§8.5).

---

### E6 — La règle de refus du mélange (E0037) et `-x` (E0038) ✅

**Sortie** : `i32 + u32` est refusé avec un message qui dit quoi faire ;
`-u` est refusé.

**Fichiers** : `axle_sema/src/error/code.rs` (variantes + la table
`error_code_wire!`, dont le `match` exhaustif casse à la compilation si on
oublie) ; `error/msg/arith.rs` (les deux `def_error!`) ;
`assignability/mod.rs` (`NumericJoin`, `join_numeric`, `signedness_conflict`,
`numeric_rank` exhaustif) ; `assignability/rules.rs:270` ;
`hir_builder/expr/binary/{arith,cmp,bit}.rs` ;
`hir_builder/expr/coerce/unary.rs:53` ; `hir_builder/stmt/var_decl.rs`.

**Docs, même commit (CONV-035)** : `.claude/docs/errors/catalogue.md` (deux
lignes dans la table + retirer `E0037`/`E0038` de la liste « numbers that are
not slots »), `.claude/docs/errors/codes/types-and-members.md`,
`docs/src/errors/errors.md` (table des plages + exemple travaillé au format
`### E0037 — …`). **Ne pas** éditer `web/apps/docs/src/content/prose/` : généré.

**Gardes** : quatre `compile_fail` (§8.2), chacun rouge sans le correctif.

---

### E7 — Casts ✅

**Sortie** : `x as u32`, `u32 as i64`, `u64 as f64`, `f64 as u32` (stdlib) sont
classés et lowerés correctement.

**Fichiers** : `hir_builder/expr/coerce/type_ops.rs` (`classify_cast` piloté par
la largeur, `enum as u*`, `ptr ↔ u64`) ;
`hir_analyses/scalar_signedness.rs` (le stamp de cast recentré par `CastKind`,
D9) ; `payloads.rs:537-543` (doc du champ réécrit) ;
`axle_codegen_kernel/src/builder/arith.rs` (`uitofp`, `fptoui.sat`) ;
`axle_codegen/src/hir_codegen/expr/casts.rs` (les quatre bras + `Reinterpret`
int↔int + `match_int_width` qui gagne le `zext` non signé) ;
`labels.rs` pour les nouveaux labels LLVM (CONV-006).

`match_int_width` (`casts.rs:166-185`) se nomme lui-même « the single int-width
reconciliation point […] a new unsigned scalar would have to touch this site ».
Il alimente `numeric::coerce_to_int`, donc **tout** élargissement d'opérande
d'arithmétique et de comparaison. C'est la correction la plus haut-risque de
l'étape : sans elle, un `u8 < u8` promu vers un type unifié plus large est
`sext`-étendu avant le `ULT`.

**Gardes** : `compile_pass/types/unsigned_casts.axle` avec `EXPECTED_EXIT`,
couvrant les quatre lignes du tableau D9 (`255 as u8 as i64 == 255`,
`(0 - 1) as i8 as u64` égal à `u64::MAX`, troncature, réinterprétation).

---

### E8 — SIMD : retirer `signed` de `HirType::Vec` ✅

**Sortie** : `Vec { elem, lanes }` ; `u8x16` et `Vec<u32,4>` se résolvent ; les
opérations vectorielles non signées émettent toujours `umax`/`umin`/`udiv`.

**Fichiers** : `axle_hir/src/ty/mod.rs` (le champ), `expr/vector_op.rs`
(`vec()`, `to_hir_type`, `from_hir_type`, suppression de
`from_hir_type_signed`), `axle_sema` (`types/names.rs`, `types/resolve_ctx.rs`,
`assignability/mod.rs`, `stdlib_class/instantiate/subst.rs` ×2,
`pretty/mod.rs` — la table de réécriture `u8`…`u64` disparaît),
`axle_codegen` (`ops/arith.rs:51`, `assignment/assign.rs:339`,
`ops/vector_div_guard.rs`, `vector_builtins/reduce.rs:128`).

**Migration des samples, obligatoire** (§8.3).

**Docs, même commit** : `.claude/docs/simd/vec-types.md` (le fichier parle
essentiellement du drapeau), `vector-arith.md`,
`builtins/arithmetic-and-reduction.md`, `simd/README.md`,
`.claude/agents/simd.md`.

**Garde la plus risquée** : `ops/vector_div_guard.rs`. Le bit signé/non signé y
décide si la voie `INT_MIN / -1` est piégée. Se tromper dans un sens avorte des
programmes non signés valides ; dans l'autre, admet de l'UB. Le sample existant
ne couvre que le premier sens. **Ajouter un `compile_pass` avec `EXPECTED_EXIT`
sur `i32x4` dont une voie vaut `INT_MIN` et le diviseur `-1`**, pour prouver que
la garde signée est toujours là.

---

### E9 — Les huit pièges silencieux ✅

**Sortie** : plus aucun wildcard entre un `HirType` entier et un verdict
numérique.

**Fichiers** : les huit de §4, plus les deux `Option<i64>` du bonus. À traiter
comme une étape à part **précisément parce que le compilateur ne les signale
pas** : les mélanger à une étape guidée par le compilateur, c'est les oublier.

**Gardes** :
- `cse` : un `compile_pass` avec `EXPECTED_EXIT` où le même arbre littéral
  apparaît en `i32` et en `u32` dans la même fonction, avec des résultats
  différents. Rouge sans le correctif de `width_tag`.
- `range` : le test nommé de §8.4 sur la soustraction non signée.
- `alias` : le test unitaire de E2.

---

### E10 — Décalages ✅

**Sortie** : `u32 >> 1` émet `lshr`.

**Fichiers** : `axle_hir/src/expr/payloads.rs` (champ + doc),
`hir_analyses/scalar_signedness.rs` (le bras `BitBinary`),
`axle_codegen/src/hir_codegen/ops/mod.rs` (`bit` + `reconcile_bitop_widths`),
`axle_codegen/src/hir_codegen/assignment/assign.rs:144`.

**Schéma** : le champ arrive avec le bump v35 s'il est livré avant E3, sinon un
troisième bump. Préférer **réserver le champ dès E3** pour n'avoir que deux
bumps ; l'implémenter ici.

**Gardes** : `compile_pass/operators/unsigned_shift_right.axle` — `(0 - 1) as
u32 >> 1` doit valoir `2147483647`, pas `4294967295`. `EXPECTED_EXIT`
sur un modulo. Rouge sans le correctif (le `ashr` donnerait `-1`).

---

### E11 — Division, garde, magic multiply ✅

**Sortie** : `udiv`/`urem` avec la garde zéro seule ; aucune séquence magique
signée sur une division non signée.

**Fichiers** :
- `hir_analyses/div_facts.rs` — `stamp_proven_positive` (l'écrivain `Authority`,
  qui possède **toute** la réponse de positivité) produit, en lisant
  `a.unified_ty.scalar_signedness()` : non signé et non prouvé →
  `DivGuard::UnsignedZeroGuardOnly` ; non signé et prouvé ≥ 1 →
  `DivGuard::ProvenPositiveDivisor` ; signé → inchangé. Aucun nouvel arc
  d'ordonnancement : la signedness est une fonction pure du type, pas du stamp.
- `axle_codegen/src/hir_codegen/ops/magic_div.rs:73` — `try_lower` doit
  **refuser** quand `b.signedness` est `Unsigned`. C'est le seul point de
  correction *de correction* de l'étape : la séquence de reciproque magique
  signée appliquée à un `udiv` est un miscompile. Le reste
  (`const_int_div_strength_reduce`) prend déjà `signed`.

**Ce qui n'a pas besoin de changer, et il faut le dire** :
`emit_div_guard` (`ops/div_guard.rs:93-107`) branche déjà sur `signedness` avant
le plan, donc même à `-O0` avec `DivGuard::Checked`, un opérande non signé prend
`emit_unsigned_div_guard` (garde zéro seule). Le stamp
`UnsignedZeroGuardOnly` sert à ce que le plan **dise la vérité** dans un
`--emit=hir` et à ce que `needs_overflow_guard()` soit cohérent — pas à la
correction de l'émission. Ne pas gonfler cette dépendance : la nommer telle
qu'elle est.

**Gardes** : `compile_pass/operators/unsigned_div.axle` — `(0 - 2) as u32 / 2`
vaut `2147483647` et non `-1` ; `EXPECTED_EXIT`. Test IR `-O2` : le bloc de
division non signée ne contient pas de comparaison à `-1`.

---

### E12 — Affichage et interpolation ✅

**Sortie** : `println(u)` et `"${u}"` impriment la valeur non signée.

**Fichiers** : `axle_common/src/abi/{fn_name,symbol,printf_spec,runtime_fn}.rs` ;
`axle_runtime/src/ffi/ffi.rs` (`axle_printf_lu`) ;
`axle_codegen/src/hir_codegen/builtins/print.rs` (le bras `U*` + un
`zext_to_i64`) ; `axle_sema/src/hir_builder/expr/coerce/string_concat.rs` (le
cast vers `I64` pour `U8|U16|U32`, `__u64ToString` pour `U64`) ;
`axle_stdlib/axle/std/text.axle` + `axle_common::abi::stdlib_text::U64_TO_STRING`.

Reconstruire `-p axle_runtime`, `-p axle_stdlib`, `-p axle_cli`.

**Garde** : `compile_pass` qui affiche `18446744073709551615` et un `u8` valant
`255`, avec la sortie vérifiée par un `tests/samples/problems`-style ou, plus
simple, un `EXPECTED_EXIT` dérivé de la longueur de la chaîne produite par
`"${u}"`. Le test rouge sans le correctif imprime `-1`.

---

### E13 — `gather_prefetch` collecte le gain ✅

Voir §6. **Dernière étape** : c'est la preuve que le mécanisme fonctionne de
bout en bout, et elle n'a de sens qu'une fois E5 (obligation de la passe) et E7
(casts) livrées.

---

## 8. Tests, samples, gardes

Le corpus `tests/samples/` est le contrat exécutable du langage (CONV-034). Un
`compile_pass` qui porte `// EXPECTED_EXIT: N` est **compilé, lié, exécuté et
son code de retour vérifié** ; sans l'en-tête il n'est qu'analysé. Un
`compile_fail` déclare son code par `// EXPECT_ERROR: E0NNN`.

**Le harnais compile à `-O0`.** C'est ce qui fait de chaque sample non signé un
garde-fou automatique de l'étape E5.

### 8.1 `compile_pass` à ajouter (tous avec `EXPECTED_EXIT`)

| Fichier | Prouve |
|---|---|
| `types/unsigned_decl_and_print.axle` | déclaration, affectation, `println` des quatre types |
| `types/unsigned_literal_max.axle` | `let x : u64 = 18446744073709551615;` puis `x >>> 32` — prouve E1 |
| `types/unsigned_casts.axle` | les quatre lignes du tableau D9 |
| `operators/unsigned_shift_right.axle` | `>>` sur `u32` est logique (E10) |
| `operators/unsigned_div.axle` | `udiv` et non `sdiv` (E11) |
| `operators/unsigned_compare.axle` | `(0 as u32 - 1) > 1` est **vrai** — le piège `-1 < 1u` de C, à l'endroit |
| `optimize/unsigned_index_is_nonneg.axle` | un index `u32` élide sa borne basse |
| `optimize/unsigned_auto_vectorize.axle` | une boucle `u32[]` auto-vectorisée donne le bon résultat (E8) |
| `optimize/cse_signedness_distinguishes_trees.axle` | `i32` et `u32` du même arbre littéral ne fusionnent pas (§4.1) |
| `simd/signed_div_min_by_minus_one.axle` | la garde `INT_MIN / -1` signée est toujours émise (E8) |

### 8.2 `compile_fail` à ajouter

| Fichier | En-tête | Source |
|---|---|---|
| `operators/mixed_signedness_arith.axle` | `// EXPECT_ERROR: E0037` | `let a : i32 = 1; let b : u32 = 1; let c : i32 = a + b;` |
| `operators/mixed_signedness_compare.axle` | `// EXPECT_ERROR: E0037` | `if (a < b)` sur les mêmes |
| `types/unsigned_init_from_signed.axle` | `// EXPECT_ERROR: E0037` | `let x : u32 = someI32;` |
| `operators/negate_unsigned.axle` | `// EXPECT_ERROR: E0038` | `let a : u32 = 1; let b : u32 = -a;` |
| `types/unsigned_literal_out_of_range.axle` | `// EXPECT_ERROR: E0001` | `let x : u8 = 300;` |
| `types/unsigned_negative_literal.axle` | `// EXPECT_ERROR: E0037` | `let x : u8 = -1;` (D4) |
| `generics/arraylist_unsigned_element.axle` | code de `generic_arg_no_flat_abi` | `ArrayList<u32>` — le refus net de §9 |

Chacun porte, sous l'en-tête, deux à quatre lignes de commentaire **intemporel**
(CONV-031) qui disent *pourquoi* le programme est refusé, jamais quand ni par
quel sprint.

### 8.3 Samples existants à migrer

`tests/samples/compile_pass/simd/unsigned_lanes.axle` **casse** en E8. Il écrit
aujourd'hui :

```axle
let u : u32x4 = u32x4(0 - 1, 1, 1, 1);
if (u.max() != (0 - 1)) { return 1; }
…
let v : u8x16 = u8x16.splat(0 as i8);
```

Les arguments de voie sont des expressions `i32` ; après E8, `type_matches_scalar`
exige des `u32` / `u8`. Migration :

- `u32x4(0 - 1, 1, 1, 1)` → `u32x4(4294967295, 1, 1, 1)` (le littéral prend le
  type de voie via la propagation de cible ; sinon `((0 - 1) as i32) as u32`).
- `u.max() != (0 - 1)` → `u.max() != 4294967295`.
- `u32x4(0 - 2, 8, 8, 8)` → `u32x4(4294967294, 8, 8, 8)`.
- `u8x16.splat(0 as i8)` → `u8x16.splat(0 as u8)`.
- Le commentaire d'en-tête « The lane scalar surfaces as the signed bit type
  (`i32`), since Axle has no unsigned scalar » devient faux : le réécrire.

`tests/samples/compile_fail/simd/vector_signedness_mismatch.axle` : son
`// EXPECT_ERROR: E0001` devient **`E0037`**. C'est une amélioration — le
message passe de « arithmetic on non-numeric operands » à « one is signed, the
other is not » — mais c'est un changement d'un fichier de contrat, donc il se
justifie explicitement dans le message de commit.

### 8.4 Tests unitaires nommés

- `axle_hir` : `test_scalar_signedness_unsigned_types_are_unsigned`,
  `test_alias_class_unsigned_shares_the_signed_width_class`,
  `test_int_bit_width_covers_all_eight_integer_types`.
- `assignability` : `test_join_numeric_mixed_signedness_is_signedness_mismatch`,
  `test_join_numeric_same_signedness_widens`,
  `test_numeric_assignable_never_crosses_signedness`.
- `tyrange` : `test_int_type_range_u32_is_the_unsigned_word_window` et surtout
  **`test_fit_or_top_unsigned_subtraction_that_could_wrap_is_top`** — le test qui
  empêche un futur lecteur de « resserrer » la soustraction non signée. Il pose
  `[0,10] - [0,10]` sur une fenêtre `u32` et exige ⊤.
- `cse::key` : `test_width_tag_distinguishes_signed_from_unsigned_of_same_width`.
- `scalar_signedness` : `test_stamp_bit_binary_reads_the_left_operand`,
  `test_stamp_cast_float_to_int_reads_the_target`.
- `gather_prefetch` : les deux réécritures de §6.

### 8.5 Invariants et watchdogs

**Un invariant** à ajouter dans `crates/2-sema/axle_sema/tests/invariants.rs`
(12 aujourd'hui) :

> `scalar_signedness_runs_before_codegen_reads_it` — compile une fonction
> contenant `u64 / 2` **avec les passes optionnelles désactivées**, et vérifie
> que le nœud `ArithBinary` porte `ScalarSignedness::Unsigned`. Sans le
> reclassement de l'étape E5, il est rouge.

**Un nouveau watchdog**, `tools/watchdogs/check_signedness_pass_is_mandatory.sh` :

- rejette un `optional(analysis!("scalar_signedness"` (et la même chose écrite
  sur plusieurs lignes par rustfmt — écrire le motif contre la forme
  **formatée**, c'est la leçon `check_no_burst_builder.sh`) dans
  `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`.
- fixture `bad/` : la table avec la ligne `optional(...)`.
- fixture `good/` : la table avec `analysis!(...)`.
- câblé dans `tools/watchdogs/test_watchdogs.sh` avec un `expect_gate fail` et
  un `expect_gate pass`, les fixtures miroitant le chemin réel
  (`fixtures/signedness_pass_is_mandatory/{bad,good}/crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`).

**Pas d'autre nouveau watchdog.** Les huit pièges de §4 se protègent mieux en
supprimant leurs wildcards : le compilateur Rust devient alors le gardien
permanent, ce qu'aucun grep n'égale. Une porte shell qui tiendrait une liste de
fichiers à la main serait exactement l'échec d'un cran au-dessus que
`check_every_subject_has_a_producer.sh` évite en lisant l'enum.

**Watchdogs existants à surveiller** : `check_file_lengths.sh` (§E2 —
`ty/peel.rs` à allowlister), `check_no_inline_abi_symbol.sh` (E12 — passer par
`abi::fn_name::PRINTF_LU`), `check_no_inline_ll_label.sh` (E7 — les labels
`uitofp`/`fptoui` par `labels.rs`), `check_no_debug_format_in_diag.sh` (§4.6 —
`pretty_type`, jamais `{:?}`).

---

## 9. Ce qui reste après

Explicitement **hors** de ce passage, listé pour que personne ne croie la
feature incomplète par oubli.

1. **Génériques stdlib sur `uN`.** `ArrayList<u32>`, `HashMap<u32, _>`,
   `Set<u64>` sont refusés parce que `mono_dimension` répond `None` (E2). Le
   refus est net (`generic_arg_no_flat_abi`, un diagnostic existant) et
   **délibéré** : faire répondre `MONO_DIM_I32` à `u32` ferait partager les
   instanciations de `ArrayList<i32>`, ce qui est faux pour toute méthode
   sensible à la signedness (comparaison, tri, `toString`). Le vrai travail est
   soit deux nouvelles dimensions ABI (`"u32"`, `"u64"`, un changement d'ABI
   stdlib), soit une monomorphisation qui porte la signedness ailleurs que dans
   le mangling.
2. **Parsing** : `parseU32` / `parseU64` et compagnie n'existent pas.
3. **Formatage large** : radix, padding, `toString` avec base — seul
   `__u64ToString` décimal est livré.
4. **Constantes nommées** : pas de `u32::MAX`. Elles s'écrivent `4294967295` ou
   `~(0 as u32)`.
5. **`usize`** : hors périmètre par la décision 1. Les longueurs et indices
   restent `i64`.
6. **`nuw`** : `IntWrapFlags::NUW` reste sans consommateur (D9). Une variante
   `NarrowingFit::UnsignedValue` et sa preuve sont un travail à part.
7. **Élargissement implicite `u32 → i64`** : refusé (D6). Assouplissable plus
   tard sans casser de programme.
8. **`relational::width_stamp`** : projette aujourd'hui vers
   `NarrowingFit::SignedValue`. Il continue de le faire ; sur une source non
   signée, D9 fait ignorer le stamp côté codegen. Le rendre signedness-conscient
   est un gain de perf ultérieur, pas une correction.
9. **Divergence `parse_simd_sugar` / `parse_simd_vec_name`** sur la validation
   des voies (D1, note).

---

## 10. Risques, alternatives écartées, hypothèses

### Risques classés

| Risque | Gravité | Ce qui le tient |
|---|---|---|
| `scalar_signedness` reste `optional` | **miscompile à `-O0`, tous programmes non signés** | E5 + le nouveau watchdog + l'invariant + n'importe quel sample non signé |
| `cse::key::width_tag` garde son `_ => 0` | **miscompile** (fusion `i32`/`u32`) | E9 + le `compile_pass` dédié |
| `alias_class` donne une classe neuve aux `U*` | **miscompile TBAA silencieux** | E2 + le test unitaire nommé |
| `magic_div::try_lower` applique la séquence signée à un `udiv` | **miscompile** | E11 + le test IR |
| `match_int_width` sign-étend un opérande non signé étroit | **miscompile** (`u8 < u8` promu) | E7 + `unsigned_compare.axle` |
| `vector_div_guard` se trompe de sens | **UB admise ou abort injustifié** | E8 + les deux samples (signé et non signé) |
| Blob de métadonnées périmé | panique au démarrage du CLI, message clair | `decode_checked` + la triple reconstruction §5 |
| `tyrange` reste ⊤ sur non signé | perte de précision, jamais de faute | E9 + les tests d'intervalle |

### Alternatives écartées

- **Un drapeau `signed` sur les scalaires plutôt que quatre variantes.** C'est
  ce que fait `HirType::Vec` aujourd'hui, et le commentaire de
  `gather_prefetch` dit exactement pourquoi ça ne marche pas : un fait porté par
  un *champ* est réécrit par son producteur déclaré en phase d'analyses, tandis
  qu'un fait porté par le *type* survit. `u32x4 + i32x4` est déjà une erreur
  parce que la signedness est dans le type, et c'est le modèle à généraliser —
  pas l'inverse.
- **Garder `IntLiteral(i64)` et y ranger un motif de bits.** Écarté en D5 : 585
  sites lisent ce champ comme un entier signé.
- **Réécrire `Shr → Ushr` en sema.** Écarté en D8 : détruit l'orthographe source
  et déplace la charge sur toute passe future.
- **Placer les quatre variantes en fin d'enum pour la stabilité des octets.**
  Écarté en D3 : le bump de schéma est obligatoire de toute façon, donc la
  stabilité n'achète rien et coûte la lisibilité.
- **Autoriser `u32 → i64` implicitement.** Écarté en D6 : une règle unique et
  énonçable vaut mieux qu'une règle avec une exception « sûre », et
  l'assouplissement futur est rétro-compatible.

### Hypothèses

> **Hypothèse** : `bincode 2` encode `i128` (E1). À vérifier au premier `cargo
> test` de l'étape ; en cas contraire, `HirExprKind::IntLiteral` porte
> `(i64, bool)` — non, pas de repli bricolé : le repli est alors une
> sérialisation manuelle en deux `u64` derrière un `#[serde(with = …)]`.

> **Hypothèse** : `CastKind::Reinterpret` sur deux entiers de même largeur est
> déjà un no-op côté codegen, ou le devient en une ligne (D9). À confirmer en E7
> en lisant le bras `Reinterpret` de `hir_codegen/expr/casts.rs`.

> **Hypothèse** : la propagation de type cible d'un littéral atteint les
> arguments d'un constructeur de voie SIMD (`u32x4(4294967295, …)`, §8.3). Elle
> ne le fait pas aujourd'hui pour les arguments d'appel
> (`stmt/var_decl.rs:28-91` matche sur le `AstExprKind` du seul initialiseur).
> Si elle ne le fait toujours pas, le sample migré écrit le cast explicite
> `(4294967295 as u32)` — ce n'est pas moins clair.

> **Hypothèse** : `axle_lsp` n'a rien à changer au-delà de `primitive_ty::ALL`
> et de `pretty_type`, dont il hérite. Sa table `completion/type_ref.rs` est
> traitée en E3.

---

## 11. Checklist de complétude

- [x] Chaque variante `HirType` référencée par codegen est définie (§D3, E2).
- [x] Chaque « codegen lit X » a un « sema stampe X » en face :
      `signedness` sur arith / cmp / **bit** / cast, `elem` sur `Vec` (le
      drapeau `signed` n'existe plus). Le stamp du cast nomme *l'instruction*
      et pas un opérande, puisque sur un `FloatToInt` la source est un
      flottant et la réponse vient de la cible. `DivGuard` n'a pas de variante
      non signée : la forme de la garde se lit sur `signedness`.
- [ ] Aucune case du tracé pipeline ne contient « codegen détecte ».
- [x] E0037 et E0038 ont chacun leur `compile_fail`
      (`types/signed_unsigned_mix.axle`, `types/negate_unsigned.axle`).
- [x] `axle_printf_lu` passe par `axle_common::abi` (CONV-005, E12) — nom,
      symbole, `RuntimeFnDef` et `PrintfSpec`, plus le point d'entrée runtime.
- [ ] Les nouveaux labels LLVM passent par `labels.rs` (CONV-006, E7).
- [x] Aucun fichier proposé ne dépasse 450 lignes de production, ou son ajout à
      `ORGANIC_ALLOWLIST` est annoncé (`ty/peel.rs`, §E2) — aucune entrée n'a
      été nécessaire.
- [x] `scalar_signedness` est de tier `Lower` et sa porte est `always` (E5),
      et les deux règles de tier de `check_order` restent satisfaites.
- [x] Un bump de schéma (v34), son entrée `METADATA_VERSIONS.md` et le re-pin
      de `PINNED_SCHEMA_VERSION` — le snapshot `size_of` n'a pas bougé, quatre
      variantes unitaires ne changeant aucune largeur (§5).
- [ ] `CHANGELOG.md` porte **Breaking** (mots réservés, `EXPECT_ERROR` du sample
      SIMD), **Added** (les quatre types), **Fixed** si un miscompile de §4 est
      corrigé au passage.
- [ ] Les docs d'aire sont à jour dans le même commit que le comportement
      (CONV-035) : `.claude/docs/simd/*`, `.claude/docs/errors/*`,
      `.claude/docs/language/types.md`, `.claude/docs/sema/typing/assignability.md`,
      `docs/src/language/tour.md`, `docs/src/errors/errors.md`.
- [x] Chaque garde a été **vue rouge** sans son correctif — les deux gardes
      d'alias en donnant à `U32` une classe distincte, `scalar_signedness` en
      forçant `Signed`, le décalage non signé en relisant l'opérateur, et le
      sample de E4 par `opt_floor_equivalence` quand la passe était `optional`.
