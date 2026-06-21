# Audit — `axle_codegen` / optimization / metadata LLVM

**Périmètre** : `crates/axle_codegen/src/hir_codegen/optimization/metadata/`
(`mod.rs`, `tbaa.rs`, `range_md.rs`, `nonnull_md.rs`, `noundef_md.rs`,
`invariant_md.rs`, `align_md.rs`, `branch_weights.rs`, `distinct_md.rs`),
plus les sites consommateurs lus pour valider la sémantique
(`ctx/llvm_helpers.rs`, `expr/rtti.rs`, `mem/index/read.rs`,
`loops/metadata.rs`).

| | |
|---|---|
| **Thématique** | Métadonnées LLVM par-instruction (tbaa, range, nonnull, noundef, invariant.load, align, prof/branch-weights, distinct), centralisation des labels (CONV-006), correction sémantique des bornes (range faux = miscompile). |
| **Sévérité dominante** | S3 (dette de centralisation SSOT + lacunes de tests). Aucune métadonnée incorrecte trouvée. |
| **Risque de régression** | Faible. Les corrections proposées sont iso-sémantiques (déplacement de constantes, garde défensive, tests additionnels). |

## Verdict synthétique

Ce module est **remarquablement sain sur l'axe correction**. La traque
n°1 du brief (« une métadonnée incorrecte, range faux = miscompile ») ne
remonte **aucun bug de borne** : chaque attacheur garde sa préconmage de
manière défensive (vérif que l'instruction est bien un `Load`, vérif de
largeur de bits, garde de représentabilité de l'endpoint exclusif,
no-op sur `Unknown`). Les pièges classiques sont déjà neutralisés et
testés (l'endpoint `2^bit_width` qui dégénère le `!range` en
« poison », la borne char `[0, 0x110000)` documentée comme superset
contigu le plus serré, le `!noundef` restreint aux scalaires, le
`!align` restreint aux loads-de-pointeur). Les findings ci-dessous sont
de la **dette de centralisation** (CONV-006/005) et des **lacunes de
tests** (CONV-032/033), plus une **garde défensive** sur un FFI brut.

---

## Findings

### 1. Les noms de *kind* et de *node strings* LLVM ne sont pas centralisés (CONV-006/005)

**Le fait.** Chaque fichier du module redéfinit localement le nom de kind
LLVM qu'il passe à `get_kind_id`, et les littéraux de node strings :

- `tbaa.rs:39-40` : `const KIND_TBAA: &str = "tbaa";` + `const TBAA_ROOT_NAME: &str = "axle_root";` + les 8 labels de feuille (`tbaa.rs:65-77` : `"axle_i8"`, `"axle_i32"`, `"axle_ptr"`, …).
- `range_md.rs:22` : `const KIND_RANGE: &str = "range";`
- `nonnull_md.rs:20` : `const KIND_NONNULL: &str = "nonnull";`
- `noundef_md.rs:13` : `const KIND_NOUNDEF: &str = "noundef";`
- `invariant_md.rs:25` : `const KIND_INVARIANT_LOAD: &str = "invariant.load";`
- `align_md.rs:17` : `const KIND_ALIGN: &str = "align";`
- `branch_weights.rs:57` : `const KIND_PROF: &str = "prof";` + `branch_weights.rs:93` : node string `"branch_weights"` inline.

Or le précédent existe et est *à côté* : `axle_common::abi::loop_hints`
(`crates/axle_common/src/abi/loop_hints.rs`) héberge déjà
`KIND_LLVM_LOOP = "llvm.loop"` et les noms de propriétés
(`VECTORIZE_ENABLE`, `UNROLL_COUNT`, …), et `loops/metadata.rs:34,53,83`
les consomme via `axle_common::abi::loop_hints::*`. Le même module métadonnées
applique donc **deux conventions opposées** : centralisée pour les
loop-hints, locale-dispersée pour tbaa/range/nonnull/noundef/invariant/align/prof.

**Pourquoi c'est un risque.** Ces strings sont un **contrat ABI avec
LLVM** : une faute de frappe d'un côté désactive *silencieusement* la
métadonnée (LLVM ne reconnaît pas le kind et l'ignore — pas d'erreur,
juste une perte d'optimisation ou, pire, une métadonnée orpheline). Le
doc de `loop_hints.rs` le dit explicitement : « a typo on either side
would silently disable the hint ». Ces noms ont exactement le même
statut que les loop-hints déjà centralisés ; les disperser en `const`
locaux est précisément le canal de drift que CONV-005/006 ferment. Ce
n'est pas un bug aujourd'hui (les strings sont correctes), c'est une
incohérence de SSOT qui rend la surface ABi-LLVM non auditable d'un seul
endroit.

**Correction proposée (iso-sémantique).** Créer
`axle_common::abi::llvm_md` (frère de `loop_hints`) portant les kind-names
(`KIND_TBAA`, `KIND_RANGE`, `KIND_NONNULL`, `KIND_NOUNDEF`,
`KIND_INVARIANT_LOAD`, `KIND_ALIGN`, `KIND_PROF`), la node string
`BRANCH_WEIGHTS = "branch_weights"`, le `TBAA_ROOT = "axle_root"` et les
8 labels de feuille TBAA. Les attacheurs lisent
`axle_common::abi::llvm_md::KIND_*`. Aucun octet d'IR ne change : ce sont
les mêmes strings, déplacées. Cela aligne le module sur la convention que
`loop_hints` a déjà posée et met **toute** la surface ABI-vers-LLVM dans
`axle_common::abi`.

**Sévérité : S3.**

---

### 2. `distinct_md::patch_self_reference` mute un opérande FFI sans garde sur la présence du slot 0

**Le fait.** `distinct_md.rs:50-64` :

```rust
pub(in crate::hir_codegen) fn patch_self_reference(node: MetadataValue<'_>) {
    // SAFETY: `node` is a freshly-built MDNode-as-value we own. …
    unsafe {
        use inkwell::llvm_sys::core::{LLVMReplaceMDNodeOperandWith, LLVMValueAsMetadata};
        use inkwell::values::AsValueRef;
        let node_ref = node.as_value_ref();
        let self_md = LLVMValueAsMetadata(node_ref);
        LLVMReplaceMDNodeOperandWith(node_ref, 0, self_md);
    }
}
```

La fonction écrit l'opérande `0` d'un MDNode via l'API C brute. La
précondition « le node a au moins un opérande (un placeholder en slot 0) »
est documentée dans le `# Safety` mais **non vérifiée**. L'unique
appelant (`loops/metadata.rs:68-81`) pousse bien un placeholder en slot 0
avant de construire le node, donc le code est sûr *aujourd'hui*.

**Pourquoi c'est un risque.** `LLVMReplaceMDNodeOperandWith(node, 0, …)`
sur un MDNode à 0 opérande est un accès hors-borne dans LLVM (assert en
build debug d'LLVM, comportement indéfini en release). C'est une fonction
`pub(in crate::hir_codegen)` : un futur appelant qui passerait un
`metadata_node(&[])` (ex. une node de propriété tag-only mal câblée)
déclencherait un UB côté LLVM, hors de toute frontière Rust. Le contrat
de sûreté repose entièrement sur la discipline de l'appelant, sans filet.

**Correction proposée (iso-sémantique).** Garder le no-op si le node n'a
pas d'opérande, avant l'appel FFI :

```rust
if node.get_num_operands() == 0 {
    return;
}
```

(inkwell 0.9 expose `MetadataValue::get_num_operands`.) Le seul appelant
actuel a toujours ≥1 opérande, donc le comportement observable est
identique ; la garde ne fait que rendre la précondition mécaniquement
sûre au lieu de purement documentaire. Alternative : changer la signature
pour prendre `node` + le placeholder et construire le node *dans*
`distinct_md`, rendant le slot 0 non-représentable-absent. La garde
simple suffit et est moins intrusive.

**Sévérité : S2** (sûreté mémoire latente sur FFI brut, non
déclenchable par l'appelant actuel).

---

### 3. `distinct_md.rs` n'a aucun test (CONV-033)

**Le fait.** `distinct_md.rs` (64 lignes) ne contient aucun
`#[cfg(test)]`. C'est le seul fichier du module à manipuler du FFI
`llvm-sys` brut (`LLVMReplaceMDNodeOperandWith`), et c'est précisément
celui qui n'est pas testé. La propriété qu'il garantit — le node devient
auto-référent en slot 0, forme `distinct !{!N, …}` que LLVM reconnaît —
n'est vérifiée nulle part directement. `loops/metadata.rs` n'a pas non
plus de test d'IR confirmant que le `!llvm.loop` émis est bien
self-référent (le doc dit que sans le self-ref « the hint silently
no-ops »).

**Pourquoi c'est un risque.** Une régression sur `patch_self_reference`
(ex. inkwell qui change la sémantique de `as_value_ref`, ou un mauvais
index) ne casserait aucun test : la métadonnée resterait *présente* mais
*inerte* (LLVM la skip). C'est exactement le mode de défaillance
silencieux que la centralisation des loop-hints cherche à éviter, et il
n'a pas de garde de test. La forme `distinct` est la seule chose qui rend
les hints `!llvm.loop` / `!tbaa` opérationnels.

**Correction proposée (iso-sémantique).** Ajouter un test unitaire qui
construit `metadata_node(&[ctx.metadata_string("axle.identity").into(), p1])`,
appelle `patch_self_reference`, imprime le module et asserte que l'opérande
0 du node pointe sur le node lui-même (forme `distinct !{!N, …}` dans
l'IR texte, ou via `get_operand(0)` == le node). N'altère aucun chemin de
production.

**Sévérité : S3.**

---

### 4. `range_md::attach_for_hir_load` (Bool/Char) et `attach_int_range` ne sont pas testés ; `nonnull_md::attach_from_stamp` non plus (CONV-032/033)

**Le fait.** Le module de tests de `range_md.rs:184-242` ne couvre QUE
`attach_tag_range` (deux cas : endpoint représentable / non
représentable). Les deux autres points d'entrée publics ne sont pas
testés :

- `attach_for_hir_load` (`range_md.rs:78`) — le dispatch Bool→`i8 [0,2)` /
  Char→`i32 [0,0x110000)`, qui est le chemin utilisé par
  `mem/index/read.rs:51` pour les lectures `arr[i]`. Aucun test ne vérifie
  que le `!range` Bool/Char est bien stampé, ni que la garde de largeur
  (`attach_fixed_range`, `range_md.rs:121`) no-op quand la largeur ne
  correspond pas.
- `attach_int_range` (`range_md.rs:40`) — la garde `NonZeroU32::new`
  (largeur 0 → no-op) n'est pas exercée.

De même, `nonnull_md.rs:47-63` ne teste que le *prédicat*
(`is_nonnull_pointer`), jamais le comportement de l'attacheur
`attach_from_stamp` : pas de test « stamp nonnull → IR contient `!nonnull`
et module verify », ni des cas no-op (valeur non-pointeur, non-Load,
stamp nullable).

**Pourquoi c'est un risque.** Le brief place le `!range` faux en tête des
miscompiles. Le chemin Bool/Char est le plus exposé (il borne des valeurs
chargées depuis la mémoire indexée) et c'est justement celui sans test de
bout-en-bout. Une régression dans `attach_fixed_range` (ex. mauvaise
constante de largeur) passerait inaperçue. Le pattern de test existe déjà
dans le module (`tbaa.rs`, `align_md.rs`, `noundef_md.rs`, `invariant_md.rs`
testent tous « stamp + module.verify »), donc l'absence ici est une
lacune, pas un choix.

**Correction proposée (iso-sémantique).** Ajouter, sur le modèle exact de
`align_md::align_stamped_on_load_keeps_module_valid` :
1. `test_attach_for_hir_load_bool_stamps_i8_range` (load i8 → IR contient
   `!range !{i8 0, i8 2}`, module verify) ;
2. `test_attach_for_hir_load_char_stamps_i32_range` (load i32 →
   `[0, 0x110000)`) ;
3. `test_attach_for_hir_load_wrong_width_is_noop` (load i32 avec
   `HirType::Bool` → pas de `!range`, la garde de largeur mord) ;
4. `test_attach_from_stamp_nonnull_load` + un cas no-op nullable pour
   `nonnull_md`.

Tests seuls, zéro changement de production.

**Sévérité : S3.**

---

### 5. `invariant_md::attach` est `#[allow(dead_code)]` (CONV — dette)

**Le fait.** `invariant_md.rs:32-37` :

```rust
#[allow(dead_code)]
pub(in crate::hir_codegen) fn attach<'ctx>(context: &'ctx Context, inst: InstructionValue<'ctx>) {
```

Le point d'entrée par `InstructionValue` est marqué mort ; seul
`attach_to_load_value` (par `BasicValueEnum`) est appelé (`expr/rtti.rs:56`,
`mem/index/gep.rs`). Le doc de module liste pourtant `attach` comme l'API
de bas niveau et `attach_to_load_value` comme la « convenience ».

**Pourquoi c'est un risque.** Un `#[allow(dead_code)]` sur une fonction
publique est une API non utilisée maintenue « au cas où » — exactement la
dette que CONV décourage. Si la fonction `attach` est réellement le
primitif voulu, un appelant devrait l'utiliser (et `attach_to_load_value`
déléguer à `attach`, ce qui supprimerait la duplication des 3 lignes
`get_kind_id` + `metadata_node(&[])` + `set_metadata`, dupliquées entre
les deux fonctions, `invariant_md.rs:34-36` et `60-62`). Sinon, c'est du
code mort à retirer.

**Correction proposée (iso-sémantique).** Faire déléguer
`attach_to_load_value` à `attach` après la garde `Load` (élimine la
duplication des 3 lignes d'attachement et justifie le `pub`) :

```rust
pub(in crate::hir_codegen) fn attach_to_load_value(context, value) {
    let inst = /* match value … */;
    let Some(inst) = inst else { return };
    if inst.get_opcode() != InstructionOpcode::Load { return; }
    attach(context, inst);   // dédoublonne, et `attach` n'est plus dead_code
}
```

Le `#[allow(dead_code)]` disparaît, le comportement est identique. Si au
contraire on décide que seul `attach_to_load_value` est l'API, supprimer
`attach`. La première branche est préférable (le primitif `attach` reste
disponible pour des sites futurs qui ont déjà un `InstructionValue`, comme
le commentaire du module le suggère).

**Sévérité : S4** (dette mineure / cosmétique de visibilité).

---

### 6. Duplication du squelette « value → underlying Load instruction » entre `tbaa`, `invariant_md` (et la logique de `range_md`)

**Le fait.** Le même `match value { IntValue(v) => v.as_instruction(),
FloatValue … ScalableVectorValue … }` suivi du filtre
`get_opcode() == Load` est répété :

- `tbaa.rs:158-170` (`attach_load`),
- `invariant_md.rs:47-59` (`attach_to_load_value`),

et une variante par downcast simple dans `range_md.rs:118-129`
(`attach_fixed_range`) et `range_md.rs:159-167` (`attach_tag_range`). Les
quatre encodent la même intention : « extraire l'instruction Load
sous-jacente d'une valeur, sinon abandonner ».

**Pourquoi c'est un risque.** Faible mais réel : c'est le garde-fou
central de tout le module (ne jamais stamper une métadonnée load sur une
non-load). Le dupliquer en 4 exemplaires laisse 4 endroits où la garde
peut diverger lors d'une évolution (ex. ajout d'un variant
`BasicValueEnum`). La forme exhaustive du `match` dans `tbaa` et
`invariant_md` est bonne (un nouveau variant casse la compilation,
CONV-003), mais elle gagnerait à n'exister qu'une fois.

**Correction proposée (iso-sémantique).** Extraire un helper privé au
module `metadata`, p.ex. dans `mod.rs` ou un petit `load_inst.rs` :

```rust
/// `Some(inst)` quand `value` est le résultat direct d'un `load`.
pub(super) fn underlying_load(value: BasicValueEnum<'_>) -> Option<InstructionValue<'_>> {
    let inst = match value { /* le match exhaustif unique */ };
    let inst = inst?;
    (inst.get_opcode() == InstructionOpcode::Load).then_some(inst)
}
```

`tbaa::attach_load`, `invariant_md::attach_to_load_value` et les deux
chemins de `range_md` l'appellent. Le `match` exhaustif (donc la garde
CONV-003) reste, mais en un seul exemplaire. Aucun changement d'IR.

**Sévérité : S4.**

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour calibrer et éviter une refonte destructrice, voici ce qui est
correct et doit rester tel quel :

- **Bornes `!range`** : toutes justes. Bool `[0,2)` sur i8, Char
  `[0,0x110000)` sur i32 (superset contigu correct du fait du trou de
  surrogates, documenté `range_md.rs:30-34`). La garde de
  représentabilité de l'endpoint exclusif (`range_md.rs:169-180`) évite le
  miscompile `!{i8 0, i8 0}` → poison → `unreachable`, et elle est testée
  (`tag_range_skipped_when_endpoint_not_representable_i8_256`). **C'est
  exactement la classe de bug que le brief cible, et elle est déjà
  neutralisée.**
- **RTTI tag range** (`rtti.rs:55`) : `[0, cg.hir.types.len())` est une
  borne conservatrice *correcte* — chaque `__type_id` stampé est un
  `TypeId.0`, donc un index `< types.len()`. Pas de tag hors-borne
  possible.
- **`!noundef`** : restreint aux scalaires (int/float/ptr) via
  `is_scalar_load` (`llvm_helpers.rs:132,162`), avec une justification UB
  correcte sur le padding des agrégats (`llvm_helpers.rs:122-131`,
  `noundef_md.rs:1-8`). Sain (Axle impose init-at-decl).
- **`!align`** : restreint aux loads dont la *valeur chargée* est un
  pointeur (`loaded_pointer_alignment`, `llvm_helpers.rs:181-187`), garde
  power-of-two + non-zéro (`align_md.rs:30`). `Nullable` → `Some(8)` est
  sûr (l'adresse 0 est alignée à toute puissance de deux). Conforme à la
  contrainte du verifier LLVM.
- **`!nonnull`** : lit le stamp sema `LoadAbiAttrs.nonnull`
  (`nonnull_md.rs:25-30`), ne re-dérive aucun fait du shape HIR
  (CONV-001 respecté), exclut `Nullable`. Sain.
- **TBAA** : schéma plat par-primitive avec collapse pointeur, mémoïsation
  par identité de node (essentiel à la sémantique TBAA d'LLVM,
  `tbaa.rs:102-110`), no-op sur `Unknown`. Le collapse `Ptr` et la non-
  hiérarchie de champs sont des *choix conservateurs corrects* (au pire on
  perd de l'optim, jamais de la correction) tant qu'Axle n'a ni union ni
  transmute exposant les mêmes octets à deux types — ce qui est le cas.
- **`branch_weights`** : poids directionnels via une enum
  `BranchProfile` (pas de bool nu, CONV-015), `attach` / `attach_flipped`
  bien séparés, testés (y compris un test d'IR de bout-en-bout pour le
  flipped). `Span::dummy()` n'apparaît que dans le `#[cfg(test)]`
  (`branch_weights.rs:142`), conforme à CONV-024.
- **Gestion d'erreur** : aucun `unwrap`/`panic`/`expect` vide en
  production ; les `set_metadata(...).ok()` sont volontaires et documentés
  (attachement non-fatal). `loops/metadata.rs:84-86` remonte une vraie
  `CodegenError` via `internal_err(msg::set_metadata_loop_failed(e))`.
  Conforme CONV-020..023.
- **Docs `//!`** : chaque fichier a une doc de module situant son rôle
  pipeline et ses invariants d'entrée/sortie. `# Safety` présent sur le
  bloc unsafe (`distinct_md.rs`). Conforme CONV-030 (le seul point faible
  est la précondition non gardée du finding 2).
- **Tailles** : tous les fichiers ≤ 262 lignes, loin du cap de 450
  (CONV-017). Pas de split nécessaire.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression | Effort |
|---|---------|---------------|----------|-------------------|--------|
| 2 | Garde slot-0 absente avant FFI brut `LLVMReplaceMDNodeOperandWith` | `distinct_md.rs:50-64` | **S2** | très faible | trivial |
| 1 | Kind-names + node strings LLVM non centralisés vs `abi::loop_hints` | `tbaa.rs:39-40,65-77`, `range_md.rs:22`, `nonnull_md.rs:20`, `noundef_md.rs:13`, `invariant_md.rs:25`, `align_md.rs:17`, `branch_weights.rs:57,93` | S3 | nul (mêmes strings) | moyen |
| 3 | `distinct_md.rs` sans aucun test (le seul fichier FFI brut) | `distinct_md.rs` (tout) | S3 | nul (test additif) | faible |
| 4 | `attach_for_hir_load` Bool/Char + `attach_int_range` + `nonnull::attach_from_stamp` non testés | `range_md.rs:40,78`, `nonnull_md.rs:25` | S3 | nul (test additif) | faible |
| 5 | `invariant_md::attach` `#[allow(dead_code)]` (déléguer ou retirer) | `invariant_md.rs:32-63` | S4 | faible | trivial |
| 6 | Squelette « value → Load inst » dupliqué 4× | `tbaa.rs:158-170`, `invariant_md.rs:47-59`, `range_md.rs:118-129,159-167` | S4 | faible | faible |

**Priorité d'exécution recommandée** : 2 (sûreté FFI) → 1 (SSOT, aligne
sur la convention déjà posée par loop_hints) → 3+4 (combler les tests sur
les chemins les plus exposés au miscompile) → 6 → 5.
