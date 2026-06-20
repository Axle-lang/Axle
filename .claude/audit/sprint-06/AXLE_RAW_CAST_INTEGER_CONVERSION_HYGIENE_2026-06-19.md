# Hygiène des casts Rust & conversions entières — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : casts `as` truncants dans le **code compilateur** (Rust), conversions `id ↔ index`, robustesse 32-bit.
> **Sévérité** : robustesse (troncation silencieuse sur entrées extrêmes / hôtes 32-bit) — basse à moyenne.
> **Risque de régression** : faible (remplacement mécanique `as` → `try_from`/newtype, ciblé).

---

## 1. Volumétrie

**Mesures** (production sema+codegen, hors tests) :
- **236** casts numériques `as {u,i}{8,16,32,64,size}`.
- dont **84** `as usize`, dont **64** de la forme `.0 as usize` (conversion `Id.0 → index`).

→ La **majorité** (64/84 `as usize`) sont des conversions `Id → index` **bénignes** (un `FunctionId.0`/`TypeId.0` rentre toujours dans `usize`). Ce rapport ne propose **pas** de les toucher. Il cible les ~20 % restants : les `as` qui peuvent **tronquer** une valeur issue de l'entrée utilisateur.

---

## 2. Le risque : `as` est une troncation **silencieuse**

En Rust, `x as u32` sur un `u64` > `u32::MAX` **tronque sans erreur**. Dans un compilateur, les valeurs à risque sont :
- **tailles de tableau / longueurs** (`array.len() as u32`, `count as i32`),
- **valeurs de littéraux** issues du source utilisateur (`i64` → un type plus petit),
- **décalages / index** calculés.

Sur un **hôte 32-bit**, `usize` fait 32 bits : un `u64 as usize` peut tronquer. Le projet vise la prod multi-plateforme → ce cas mérite attention.

---

## 3. Catégorisation recommandée

Classer les 236 casts en trois familles (un `grep` + revue manuelle suffit) :

### Famille 1 — `Id.0 as usize` (bénin) — **ne pas toucher**
~64 occurrences. `FunctionId`/`TypeId`/`LocalId`/`HirNodeId` → index. Toujours sûr (les id sont mintés séquentiellement, bornés bien avant `usize::MAX`).

> **Amélioration optionnelle de lisibilité** (pas de correction de bug) : encapsuler dans un helper `fn idx(id: impl Into<u32>) -> usize` ou implémenter `Index<FunctionId>` sur les vecs concernés, pour que les sites lisent `program.functions[fid]` au lieu de `program.functions[fid.0 as usize]`. Supprime ~64 casts visuels et rend l'indexation **typée** (impossible d'indexer avec le mauvais id). C'est un gain de la consigne « certaines notions méritent une classe / des helpers ».

### Famille 2 — `len()/count as iN/uN` (à border) — **`try_from` ou borne documentée**
Conversions de tailles vers un type plus étroit. Risque réel si une taille dépasse le type cible.

> **Action** : pour chaque site, soit utiliser `uN::try_from(len).expect(MSG)`/`?` (échec explicite), soit documenter pourquoi la troncation est impossible (« len bornée par MAX_ARRAY_SIZE < u32::MAX », constante de `axle_common::limits`). Le projet a déjà `*_THRESHOLD`/`*_MAX_BYTES` centralisés — y rattacher la justification.

### Famille 3 — littéral source → type étroit (à vérifier) — **gating sema**
Un `IntLiteral(i64)` casté vers un type < 64 bits. Doit être **précédé** d'un check `limits::fits` (sema) qui rejette le dépassement. Si le cast `as` est fait **sans** ce check en amont, troncation silencieuse d'une valeur source.

> **Action** : confirmer que tout `as iN` d'une valeur de littéral est gardé par `int_eval::limits::fits` en amont (sinon E-overflow). C'est le lien avec le rapport mémoire (§1) : `fits` est complet pour les types signés existants.

---

## 4. Robustesse 32-bit

**Action ciblée** : `grep` des `as usize` **non** issus d'un `.0` (les ~20 restants) et des `usize as u32`/`u64 as usize`. Sur ces sites, se demander : « cette valeur peut-elle dépasser 2³² sur un hôte 32-bit ? ». Si oui (taille de fichier source, offset cumulé, taille d'allocation), utiliser `try_from`. Si non (borné par une limite compilateur), documenter.

> Note : si le projet ne supporte **officiellement** que des hôtes 64-bit, le déclarer une fois (dans `crate-layout.md` / `README`) clôt le sujet 32-bit — mais alors un `#[cfg]` ou une assertion `const { size_of::<usize>() >= 8 }` au build le verrouille.

---

## 5. Ce qu'on ne fait PAS

- **Pas** de remplacement massif aveugle `as` → `try_from` : la plupart sont bénins (famille 1), et `try_from` partout ajouterait du bruit `?`/`expect` sans gain. La valeur est dans le **tri** (familles 2 et 3).
- **Pas** de feature. Tout est durcissement de conversions existantes.

---

## 6. Synthèse

| Famille | Volume estimé | Risque | Action |
|---------|---------------|--------|--------|
| 1 — `Id.0 as usize` | ~64 | nul | (optionnel) `Index<Id>` typé pour lisibilité |
| 2 — `len/count as iN` | ~15-20 | troncation taille | `try_from` ou borne documentée (`axle_common::limits`) |
| 3 — littéral → type étroit | qqs | troncation valeur source | confirmer gating `limits::fits` amont |
| 32-bit | ~20 `as usize` non-id | troncation hôte 32-bit | `try_from` ou déclarer 64-bit only |

**Cœur** : ce n'est **pas** un rapport « 236 bugs ». C'est un tri : ~80 % bénins (Id→index), ~20 % à border (tailles/littéraux). L'action à plus haut ROI est le helper d'**indexation typée** (famille 1, lisibilité + sûreté de type) + le `try_from` sur les tailles (famille 2).
