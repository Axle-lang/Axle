# Audit — `axle_hir::stdlib_metadata` (sérialisation des métadonnées stdlib)

> **RE-VÉRIFICATION 2026-07-04 (HEAD ad2658d1)** — statut par finding après ~140 commits (schéma bumpé à v9 entre-temps) :
>
> | # | Finding | Statut 2026-07-04 | Preuve |
> |---|---------|-------------------|--------|
> | 1 | `schema_version` jamais vérifié au décodage (S2) | **RÉSOLU** | `stdlib_metadata/mod.rs:155-164` : `decode_checked` + enum typé `MetaDecodeError { Bincode, SchemaMismatch { found, expected } }` (`mod.rs:50-58`), exactement la forme proposée. Consommateurs routés : `axle_cli/src/pipeline/mod.rs:84,95` et `axle_lsp/src/stdlib.rs:23` passent par `decode_checked`. La doc du module (`mod.rs:21-28`) décrit l'état réel (dont la tolérance délibérée du `decode` nu pour l'outillage). Tests : `decode_checked_accepts_current_schema`, `decode_checked_rejects_stale_schema` |
> | 2 | `decode()` accepte les trailing bytes | **RÉSOLU** | `mod.rs:134-143` : `decode` compare `consumed != bytes.len()` et renvoie `DecodeError::Other("stdlib metadata blob has trailing bytes after a complete record")` ; doc corrigée (« Rejects any input not fully consumed ») ; test `decode_rejects_trailing_bytes` (`mod.rs:363-371`) |
> | 3 | Pas de test compat-arrière ; pas d'avertissement « réordre d'enum = schéma cassant » | **RÉSOLU** | Test `decode_legacy_blob_reconstructs_serde_defaults` (`mod.rs:379-412`, la forme fallback proposée : blob construit sans les champs `default`, défauts prouvés au décodage). Avertissement d'invariant durable présent sur les trois enums : `HirTypeExportKind` (`types.rs:83-87`), `HirTypeRef` (`types.rs:363-366`), `InternalRole` (`types.rs:460-463`) — « Variant order is part of the bincode wire format … bump CURRENT_SCHEMA_VERSION » |
> | 4 | Commentaires « legacy / was » (CONV-031) + `unwrap()` de test | **RÉSOLU** | `types.rs:32-34` réécrit au présent (« A plain per-`use` linear scan is O(M × C); this index collapses it to one hash probe ») ; `mod.rs:241-243` (« Walk in module order so the *first* class with a given name wins ») ; le `.unwrap()` de test flaggé est devenu `.expect("println survives roundtrip")` (`mod.rs:332`). Résidu toléré CONV-033 : un `.unwrap()` dans `internal_roles_are_hashable_as_map_keys` (`mod.rs:531`), non flaggé à l'origine, en test |
> | 5 | Lookups qualifiés O(M) — candidat perf à mesurer | **OUVERT par design (S4, no-action)** | `lookup_function`/`lookup_type`/`lookup_class`/`lookup_trait` (`mod.rs:168-192`) toujours linéaires ; conforme à la recommandation du rapport (« Ne pas faire à l'aveugle » — un index dérivé n'est justifié qu'après mesure `@perf`). Aucun changement requis |
> | 6 | `InternalRole` sans binding par défaut représentable | **RÉSOLU** (verrou compile-time, la variante « mieux encore ») | `defaults.rs:45-71` : `default_qualified_name(role)` avec `match` exhaustif sans `_` (ajout d'un variant casse la compilation) ; `ALL_INTERNAL_ROLES` (`defaults.rs:13-28`) + `with_defaults` itère dessus ; test runtime `test_with_defaults_covers_every_internal_role` (`defaults.rs:102-115`) avec assert de cardinalité |
>
> Aucun fix requis dans ce périmètre ce jour — tous les findings actionnables sont fermés sur HEAD ; le seul point restant (5) est un candidat perf explicitement gated par une mesure. Le texte d'origine ci-dessous est conservé tel quel.

---

**Périmètre.** `crates/axle_hir/src/stdlib_metadata/{mod.rs,types.rs,defaults.rs}`
— le payload sérialisé `stdlib_meta.bin` / `runtime_meta.bin`, son codec
bincode, et la table de lookup montée par-dessus.

**Thématique.** Robustesse de la (dé)sérialisation : champs `#[serde(default)]`
sur les ajouts, contrat `schema_version`, comportement de `decode()` sur blob
invalide, sûreté des index dérivés (`OnceLock` cache).

**Sévérité dominante : S2** (incohérence contrat/doc + invariant `schema_version`
non honoré, donc panique tardive non-diagnostiquée ou type-info dégradé
silencieux). Aucun bug de sûreté mémoire (S1) : pas d'`unsafe`, pas de
deref/cast/ptr dans ce périmètre — c'est de la donnée pure derive-serde, ce
qui est **sain et à préserver** (voir §Calibrage).

**Risque de régression des corrections proposées : faible.** Les corrections
principales (#1) ajoutent une garde *en amont* du décodage actuel sans changer
le wire-format ; iso-sémantique pour tout blob produit par la version courante.

---

## Finding 1 — `schema_version` est stampé mais JAMAIS vérifié au décodage : la doc du module ment, et un blob de schéma périmé explose en cascade au lieu d'échouer « loudly »

### Le fait

Le `//!` du module promet explicitement un refus à la lecture :

`crates/axle_hir/src/stdlib_metadata/mod.rs:21-25`
```rust
//! - `schema_version` is a monotonic integer. Bumping it invalidates
//!   every previously built `stdlib_meta.bin`. The loader compares
//!   against [`CURRENT_SCHEMA_VERSION`] and refuses mismatches
//!   loudly: a `axle.exe` with stale metadata is broken by
//!   construction.
```

Or `decode()` ne fait **aucune** comparaison de version :

`crates/axle_hir/src/stdlib_metadata/mod.rs:94-96`
```rust
pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
    bincode::serde::decode_from_slice(bytes, bincode::config::standard()).map(|(v, _)| v)
}
```

Et un grep sur tout le code de chargement (hors tests) ne trouve **aucune**
comparaison `meta.schema_version == CURRENT_SCHEMA_VERSION` :

- producteurs : `axle_stdlib/build_modules/metadata.rs:332`,
  `axle_runtime/build.rs:291` — stampent `CURRENT_SCHEMA_VERSION`.
- consommateurs : `axle_cli/src/pipeline/mod.rs:84-98` (CLI),
  `axle_lsp/src/stdlib.rs:22` (LSP), `axle_sema`/`axle_codegen` — décodent et
  **utilisent directement**, sans lire `schema_version`.
- seul `axle_stdlib/tests/ffi_symbols.rs:234` lit le champ — dans un test.

Le champ `schema_version` est donc, en pratique, de la donnée morte côté
lecture : il est écrit, transporté, et jamais consulté.

### Pourquoi c'est un risque ou un bug

C'est l'invariant « anti-drift » central du blob (cité dans le tripwire
`remaining.md` §14 : « a new serialisable HIR field needs `#[serde(default)]`
or `stdlib_meta.bin` breaks »). Le `schema_version` existe précisément pour le
cas où `#[serde(default)]` ne suffit PAS — c'est-à-dire :

- l'ajout d'un **variant** d'`enum` (`HirTypeRef`, `HirTypeExportKind`,
  `InternalRole`) : un nouveau producteur émet le variant N+1, un vieux
  `axle.exe` le décode → `DecodeError` brut, opaque, ou pire un mistag silencieux ;
- un **changement de type** d'un champ existant (ex. `size: Option<u64>` →
  autre chose) : `#[serde(default)]` ne protège pas, le décodage lit des octets
  réinterprétés ;
- une **réordonnancement** des variants d'enum (les tags bincode sont
  positionnels) : un `HeapOwned` d'hier devient un `HeapShared` aujourd'hui — un
  faux décodage *réussi* qui change le tier mémoire d'un type stdlib. C'est la
  pire forme : pas d'erreur, juste une métadonnée corrompue qui pilotera
  ensuite l'allocation/refcount en codegen.

Sans la garde de version, le symptôme réel est ce que décrit le fuzz target
lui-même (`fuzz_hir_meta_roundtrip.rs:7-8`) : « silently corrupts the merged
metadata view and explodes deep in sema with an `undefined_function`
cascade » — un crash tardif, loin de la cause, non diagnostiqué, au lieu du
« reinstall » net promis par la doc.

C'est aussi une violation **CONV-035** (doc d'aire désynchronisée du
comportement) : la doc décrit un mécanisme qui n'existe pas.

### Correction / durcissement proposé (iso-sémantique)

Pour tout blob produit par la version courante (`schema_version ==
CURRENT_SCHEMA_VERSION`), le comportement est **strictement inchangé** : la
garde passe. Elle ne mord que sur un blob périmé — exactement le cas que la
doc dit déjà gérer. Ajouter une variante de décodage qui honore le contrat :

```rust
/// Deserialize a blob produced by [`Self::encode`]. Returns the
/// reconstructed value, discarding the trailing byte count.
///
/// Accepts any schema version: callers that require the current
/// schema use [`Self::decode_checked`].
pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
    bincode::serde::decode_from_slice(bytes, bincode::config::standard()).map(|(v, _)| v)
}

/// Decode and reject a stale schema. Returns `Err(DecodeError::Other(..))`
/// (the loud, typed failure the loader turns into "binary corrupt —
/// reinstall") when `schema_version` does not match
/// [`CURRENT_SCHEMA_VERSION`].
pub fn decode_checked(bytes: &[u8]) -> Result<Self, MetaDecodeError> {
    let meta = Self::decode(bytes).map_err(MetaDecodeError::Bincode)?;
    if meta.schema_version != CURRENT_SCHEMA_VERSION {
        return Err(MetaDecodeError::SchemaMismatch {
            found: meta.schema_version,
            expected: CURRENT_SCHEMA_VERSION,
        });
    }
    Ok(meta)
}
```

Puis router les **consommateurs** (CLI `pipeline/mod.rs:84-98`, LSP
`stdlib.rs:22`) vers `decode_checked` — le CLI `expect`/panique « loudly »
comme déjà fait, le LSP dégrade en `empty()` comme déjà fait, mais désormais
la version est l'événement déclencheur explicite, pas un décodage qui réussit
par accident. Note : le mismatch de version doit être vérifié **avant**
d'utiliser le graphe, donc côté loader. C'est de la donnée comparée, pas un
fait re-dérivé — pas de conflit avec CONV-001.

Alternative minimale si l'on ne veut pas toucher les loaders dans ce sprint :
au minimum, **corriger la doc du module** pour qu'elle décrive l'état réel
(« `schema_version` est transporté mais non vérifié au décodage ; voir BUG-… »),
sinon la doc est un mensonge actif (CONV-031/035). La correction du code est
préférable car la doc *décrit déjà le bon comportement* — c'est le code qui
manque, pas la spec.

**Sévérité : S2.** (Borderline S1 sur le scénario réordonnancement-d'enum →
métadonnée mémoire corrompue silencieuse, mais le déclencheur exige un rebuild
asymétrique producteur/consommateur, donc opérationnellement S2.)

---

## Finding 2 — `decode()` est documenté comme « jette le trailing byte count », mais accepte un blob avec des octets en trop sans les signaler

### Le fait

`crates/axle_hir/src/stdlib_metadata/mod.rs:92-96`
```rust
/// Deserialize a blob produced by [`Self::encode`]. Returns the
/// reconstructed value, discarding the trailing byte count.
pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
    bincode::serde::decode_from_slice(bytes, bincode::config::standard()).map(|(v, _)| v)
}
```

`decode_from_slice` renvoie `(valeur, nb_octets_consommés)` et le code jette le
second membre via `.map(|(v, _)| v)`. La conséquence : un buffer qui contient
un `StdlibMetadata` valide **suivi de N octets parasites** décode en `Ok` — le
surplus est ignoré, jamais comparé à `bytes.len()`.

### Pourquoi c'est un risque ou un bug

Deux conséquences concrètes :

1. **Le fuzz oracle `fuzz_hir_meta_roundtrip` a un trou.** Son invariant
   d'identité (`re_encoded == re_re_encoded`, ligne 44-51) tient toujours,
   mais il ne teste pas que `decode(encode(x))` consomme *toute* l'entrée.
   `encode` produit toujours un buffer exactement consommé, donc le tour
   complet d'aller-retour ne couvre pas le cas « bytes en trop » que `decode`
   accepte pourtant. Un blob tronqué-puis-rallongé passe la porte.

2. **Détection de corruption affaiblie.** Le but de tout ce module est que
   « a `axle.exe` with stale metadata is broken by construction ». Un blob
   embarqué corrompu par concaténation accidentelle (deux `include_bytes!`,
   un padding de build) décode silencieusement la première moitié et ignore
   le reste — exactement le genre de corruption muette que le reste du module
   s'efforce d'interdire.

Ce n'est pas un bug de sûreté mémoire (bincode borne ses lectures), mais une
porte d'acceptation trop laxiste pour un format dont le contrat affiché est la
détection stricte de corruption.

### Correction / durcissement proposé (iso-sémantique)

Iso-sémantique pour tout blob produit par `encode()` (qui ne laisse jamais de
résidu) : refuser le résidu transforme un « Ok silencieux sur entrée
sur-longue » en `Err`, sans changer aucun cas légitime.

```rust
pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
    let (value, consumed) =
        bincode::serde::decode_from_slice(bytes, bincode::config::standard())?;
    if consumed != bytes.len() {
        return Err(bincode::error::DecodeError::Other(
            "stdlib metadata blob has trailing bytes after a complete record",
        ));
    }
    Ok(value)
}
```

Et corriger le commentaire : ce n'est pas « discarding the trailing byte
count » mais « rejecting any input not fully consumed ». Compléter le fuzz
target par un cas `decode(encode(x) ++ junk)` qui doit renvoyer `Err`.

**Sévérité : S3.** (Dette / robustesse ; aucun chemin de production ne produit
de blob sur-long aujourd'hui, mais le contrat affiché n'est pas tenu.)

---

## Finding 3 — Couverture `#[serde(default)]` : SAINE sur les structs, mais aucun test ne verrouille la compat-arrière ; et un nouveau variant d'enum n'est PAS protégeable par `serde(default)`

### Le fait

L'inventaire des champs ajoutés porte bien `#[serde(default)]` partout où il
faut (vérifié champ par champ) :

- `HirModuleExport.interfaces` — `types.rs:62`
- `HirTypeExport.doc` — `types.rs:76`
- `HirClassExport.{method_docs,doc,ctor_params,generic_params}` —
  `types.rs:113,116,132,147`
- `HirFunctionExport.{is_static,link_name,doc}` — `types.rs:206,216,221`
- `PreludeSpec.builtin_classes` — `types.rs:305`
- `Visibility` dérive `Default` (`#[default] Public`, `types.rs:228`).

C'est **conforme** au tripwire `remaining.md` §14 et c'est sain.

Deux angles morts subsistent néanmoins :

1. **Aucun test de compat-arrière réel.** Les tests de `mod.rs` (lignes
   239-374) vérifient le round-trip *de la version courante vers elle-même*.
   Aucun ne décode un blob figé « ancien schéma » (sans `interfaces`, sans
   `doc`, …) pour prouver que les `serde(default)` font bien leur travail. Le
   contrat de compat-arrière est donc *affirmé par les commentaires* mais
   *jamais exercé*. Un futur dev qui retire un `serde(default)` par
   inadvertance ne casse aucun test unitaire — seul le tripwire de build runtime
   sur un vieux `.bin` (qui n'existe pas en CI) le verrait.

2. **`serde(default)` ne protège QUE l'ajout de champ, pas l'ajout/réordre de
   variant d'enum.** `HirTypeRef` (`types.rs:240-289`), `HirTypeExportKind`
   (`types.rs:82-98`) et `InternalRole` (`types.rs:331-349`) sont des enums à
   tags positionnels bincode. Aucun commentaire n'avertit le prochain
   contributeur que toucher l'ordre de ces variants est un changement de
   schéma cassant qui DOIT s'accompagner d'un bump de `CURRENT_SCHEMA_VERSION`
   (et, avec le Finding 1 corrigé, d'un refus net). C'est le couplage qui rend
   le Finding 1 grave.

### Pourquoi c'est un risque ou un bug

La discipline `serde(default)` n'est appliquée que par convention humaine + un
build.rs qui panique sur divergence FFI (pas sur divergence de schéma de
décodage). Sans test de compat-arrière, la garantie est déclarative, pas
vérifiée. Et l'absence d'avertissement sur les enums laisse croire que
`serde(default)` couvre tout, alors qu'il ne couvre rien sur le réordre de
variant — le piège le plus silencieux (Finding 1, scénario 3).

### Correction / durcissement proposé (iso-sémantique)

Pur ajout de tests + commentaires, zéro changement de comportement :

1. Ajouter un test de compat-arrière avec un **blob figé** (bytes constants
   d'un schéma antérieur connu, ou un blob produit en omettant les champs
   `default`) prouvant que `decode` reconstruit les défauts. Forme :
   `test_decode_legacy_blob_without_interfaces_yields_empty_vec`.

2. Ajouter sur chaque enum sérialisé un commentaire d'invariant durable (pas
   temporel) du type : *« Variant order is part of the bincode wire format.
   Appending a variant or reordering is a breaking schema change — bump
   `CURRENT_SCHEMA_VERSION`. »* sur `HirTypeRef`, `HirTypeExportKind`,
   `InternalRole`.

**Sévérité : S3.** (Lacune de test + dette de doc d'invariant ; couvre le
flanc du Finding 1.)

---

## Finding 4 — `class_index : OnceLock` met en cache des `(usize, usize)` re-déréférencés derrière `get()?` : SAIN, mais un commentaire daté et un `unwrap()` de test à pointer

### Le fait

`find_class_any_module` (`mod.rs:169-187`) construit paresseusement un index
`name -> (module_idx, class_idx)` puis ré-indexe :

```rust
let (mi, ci) = *idx.get(name)?;
let m = self.modules.get(mi)?;
let c = m.hir.classes.get(ci)?;
Some((m.path.as_str(), c))
```

Le double `get(...)?` (au lieu d'un `[mi]`/`[ci]` indexé) est **correct et
défensif** : même si l'index venait à pointer hors-borne (il ne peut pas, il
est construit depuis `self.modules`), on renvoie `None` au lieu de paniquer.
C'est exactement le bon réflexe CONV-021. `class_index` est `#[serde(skip)]`
(`types.rs:39`), donc état dérivé non sérialisé — sain, et le commentaire
l'explique bien.

Deux scories mineures :

1. Le commentaire `mod.rs:174-175` contient une narration historique :
   *« same shadowing behaviour the **legacy linear scan** had »* et
   `types.rs:31` *« The **naive linear scan was** O(M × C) »*. C'est une
   narration « used to / was » que **CONV-031** proscrit (« no longer / used
   to / previously »). Le commentaire doit décrire l'état présent
   (« first-match shadowing : the first class with a given name wins »).

2. `mod.rs:255` (test) : `restored.prelude.free_functions.get("println").unwrap()`
   — toléré en test (CONV-033), mais un `.expect("println survives roundtrip")`
   serait conforme au style du reste du fichier (qui `expect` partout ailleurs).
   Cosmétique.

### Pourquoi c'est un risque ou un bug

Aucun risque fonctionnel ni mémoire. Le seul grief est CONV-031 (marqueur de
narration historique) sur deux commentaires, que le watchdog
`check_no_temporal_marker.sh` ne capture pas forcément (« legacy » / « was »
ne sont pas dans sa liste de marqueurs process) mais que `reviewer` doit lever.

### Correction / durcissement proposé (iso-sémantique)

Réécrire les deux commentaires au présent intemporel :

- `types.rs:31` → *« Lazy O(1) class lookup index, built on first call. A plain
  per-`use` scan over every module's classes is O(M × C); this collapses it to
  one hash probe. »*
- `mod.rs:174-175` → *« Walk in module order so the first class with a given
  name wins (shadowing: earlier modules take precedence). »*

**Sévérité : S4.** (Convention de commentaire.)

---

## Finding 5 — `lookup_function` / `lookup_type` / `lookup_class` / `lookup_interface` : scan linéaire O(M) par appel — recomputation à comparer au cache déjà présent pour les classes

### Le fait

Quatre lookups suivent le même schéma O(M) (scan des modules) + O(F/T/C/I)
(scan dans le module) :

`mod.rs:100-124`
```rust
pub fn lookup_function(&self, module: &str, name: &str) -> Option<&HirFunctionExport> {
    let m = self.modules.iter().find(|m| m.path == module)?;
    m.hir.functions.iter().find(|f| f.name == name)
}
```

`find_class_any_module` a déjà été optimisé en index `OnceLock` (Finding 4),
mais `lookup_function`/`lookup_type`/`lookup_class`/`lookup_interface` (lookup
*qualifié* par module) et `find_interface_any_module`/`find_enum_any_module`
(scan *cross-module*) restent linéaires.

### Pourquoi c'est un risque ou un bug

Pas un bug — un point d'attention structurel. Les lookups qualifiés sont
appelés par sema « per `use` declaration » et par chaque résolution de symbole
stdlib. Avec une stdlib de M modules et F fonctions/module, chaque résolution
est O(M + F). Pour une stdlib modeste c'est négligeable ; le commentaire de
`find_interface_any_module` (`mod.rs:127-130`) le justifie honnêtement pour les
interfaces (« far rarer than classes so the per-module index isn't worth
replicating »). Ce raisonnement ne tient PAS aussi clairement pour
`lookup_function`, qui est sur le chemin chaud de toute résolution d'appel
stdlib.

C'est un *candidat* d'optimisation, pas une obligation : à mesurer avant
d'agir (le contrat de l'audit interdit la feature/le changement de
comportement ; ici il s'agirait d'un cache dérivé `#[serde(skip)]` strictement
iso-sémantique, comme `class_index`).

### Correction / durcissement proposé (iso-sémantique)

Si une mesure (`@perf`) montre que la résolution stdlib domine le temps sema :
ajouter un `module_index: OnceLock<HashMap<String, usize>>` `#[serde(skip)]`
(même pattern éprouvé que `class_index`) pour remplacer le
`self.modules.iter().find(|m| m.path == module)` partagé par les quatre
lookups qualifiés — un helper privé `fn module_idx(&self, path: &str) ->
Option<usize>`. État dérivé, non sérialisé, première-écriture-puis-lecture
comme `class_index`. **Ne pas faire à l'aveugle** : sans mesure, c'est de la
complexité gratuite.

**Sévérité : S4.** (Info / piste perf à mesurer ; le code actuel est correct.)

---

## Finding 6 — `with_defaults()` et un blob décodé peuvent diverger sur `internal_functions` ; le choix de l'un vs l'autre n'est pas verrouillé par un test

### Le fait

Il existe deux façons de peupler `internal_functions` :

- `with_defaults()` (`defaults.rs:17-81`) — depuis les constantes
  `axle_common::abi`, utilisé par `compile_hir_to_module` quand aucun blob
  n'est fourni.
- le décodage d'un blob réel — dont `internal_functions` vient de
  `build_modules/metadata.rs:328`, peuplé via `internal_role_for(name)`.

Les deux chemins doivent produire des `QualifiedName` cohérents pour chaque
`InternalRole`. `with_defaults` mappe par ex. `StringConcat` →
`(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL)` ; le build mappe selon le
`[internal]` du `.axle`. Rien dans le périmètre ne garantit que ces deux
sources couvrent **le même ensemble** de `InternalRole`.

### Pourquoi c'est un risque ou un bug

`InternalRole` a 14 variants (`types.rs:332-348`). `with_defaults` en peuple 14
(6 stdlib + 8 runtime). Si un nouveau variant est ajouté à l'enum sans être
ajouté à l'un des deux tableaux de `defaults.rs`, le `HashMap` n'aura pas
d'entrée pour ce rôle → `internal_functions[role]` renverra `None` chez
`AbiResolver`, et selon le chemin (blob vs defaults) le compilateur résoudra ou
échouera de façon asymétrique. Ce n'est pas un bug aujourd'hui (les 14 sont
couverts), mais c'est un **état illégal représentable** : un `InternalRole`
sans binding par défaut compile sans broncher.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un test exhaustif côté `defaults.rs` qui matche sur chaque variant
d'`InternalRole` (match exhaustif sans `_`, CONV-003) et asserte sa présence
dans `with_defaults().internal_functions` :

```rust
#[test]
fn test_with_defaults_covers_every_internal_role() {
    let m = StdlibMetadata::with_defaults();
    // Exhaustive: adding an InternalRole variant without a default
    // binding breaks this match at compile time.
    fn assert_present(m: &StdlibMetadata, role: InternalRole) {
        assert!(m.internal_functions.contains_key(&role), "{role:?} unbound");
    }
    for role in [
        InternalRole::StringConcat, InternalRole::StringifyAndConcat,
        InternalRole::ArrayIndexGet, InternalRole::ArrayIndexSet,
        InternalRole::RangeExclusive, InternalRole::RangeInclusive,
        InternalRole::Throw, InternalRole::Free, InternalRole::ArenaAllocate,
        InternalRole::ArenaReset, InternalRole::SharedAllocate,
        InternalRole::SharedFree, InternalRole::RefcountInc,
        InternalRole::RefcountDec,
    ] { assert_present(&m, role); }
}
```

Mieux encore (verrou compile-time réel) : une fonction interne
`fn default_qualified_name(role: InternalRole) -> QualifiedName` avec un `match`
exhaustif, depuis laquelle `with_defaults` itère — ainsi l'ajout d'un variant
casse la compilation, pas seulement un test. C'est iso-sémantique (même
sortie) et supprime l'état illégal.

**Sévérité : S3.** (Robustesse / état illégal représentable ; pas de bug actif.)

---

## Calibrage — ce qui est SAIN (à ne pas « corriger »)

Pour éviter toute correction destructrice, voici ce qui a été vérifié et jugé
correct dans le périmètre :

- **Sûreté mémoire (axe n°1) : RAS.** Zéro `unsafe`, zéro deref de pointeur
  brut, zéro cast `as ptr`, zéro GEP, zéro alloc/free/refcount dans ces trois
  fichiers. C'est de la donnée pure derive-`Serialize`/`Deserialize`. Le seul
  partage de mutabilité, `OnceLock<HashMap>`, est l'outil correct pour un cache
  dérivé thread-safe à écriture-unique. **Ne rien transformer ici.**
- **Pas de panique dans le périmètre.** `encode`/`decode` renvoient des
  `Result` typés (CONV-020). Les `unwrap()`/`expect()` sont tous dans
  `#[cfg(test)] mod tests` (CONV-021/033 respecté). La panique sur blob invalide
  vit chez les *appelants* (`expect` côté CLI, dégradation côté LSP) — choix
  délibéré et hors périmètre.
- **`#[serde(default)]` présent sur tous les champs ajoutés** (cf. Finding 3) —
  conforme au tripwire de build. Le seul ajout est l'absence de TEST, pas un
  champ manquant.
- **`class_index` en `#[serde(skip)]`** : état dérivé non sérialisé, correct ;
  le double `get()?` est défensif, pas à remplacer par un indexage paniquant.
- **`MODULE_PATH_ALIASES` / `canonical_module_path`** : table statique + lookup
  O(alias) avec `unwrap_or(path)` ; correct, intentionnel, ABI-neutre (cf.
  mémoire projet `axle_module_path_full_relative`). RAS.
- **Tailles de fichiers** : `mod.rs` ~375 lignes (dont ~185 de tests),
  `types.rs` ~350 (data table cohésive), `defaults.rs` ~82. Tous sous le cap de
  450 lignes prod (CONV-017). Pas de split nécessaire.
- **Doc `//!` de module et doc des `pub`** : présentes et de qualité (le seul
  défaut est que le `//!` *décrit un comportement non implémenté* — Finding 1 —
  et deux commentaires « legacy/was » — Finding 4).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression corr. |
|---|---------|---------------|----------|------------------|
| 1 | `schema_version` jamais vérifié au décodage ; doc du module ment ; blob de schéma périmé → cascade non-diagnostiquée (réordre d'enum = métadonnée mémoire corrompue silencieuse) | `mod.rs:21-25` (doc) + `mod.rs:94-96` (`decode`) | **S2** | faible |
| 2 | `decode()` ignore le résidu (`trailing bytes`) → accepte un blob sur-long ; affaiblit la détection de corruption et laisse un trou dans le fuzz oracle | `mod.rs:92-96` | **S3** | nulle |
| 6 | `InternalRole` sans binding par défaut représentable ; `with_defaults` non verrouillé exhaustivement | `defaults.rs:29-79` + `types.rs:331-349` | **S3** | nulle |
| 3 | Aucun test de compat-arrière (blob ancien) ; pas d'avertissement « réordre d'enum = schéma cassant » | `types.rs:62,76,113,…` + enums | **S3** | nulle |
| 5 | Lookups qualifiés O(M) sur chemin chaud sema — candidat d'index dérivé (à mesurer) | `mod.rs:100-124` | **S4** | nulle |
| 4 | Commentaires à narration historique « legacy/was » (CONV-031) ; `unwrap()` de test stylable | `types.rs:31` + `mod.rs:174-175,255` | **S4** | nulle |

**Action prioritaire unique recommandée : Finding 1** — il referme l'invariant
central du blob, aligne le code sur sa propre doc, et neutralise le seul
scénario à coloration S1 (réordre de variant d'enum → métadonnée mémoire
corrompue silencieuse). Les Findings 2/3/6 sont des durcissements de test +
contrat ; 4/5 sont cosmétiques/perf-à-mesurer.
