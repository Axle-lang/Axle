# Code mort & généralité spéculative — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : helpers jamais appelés gardés « au cas où », `#[allow(...)]` qui masquent du mort, généralité non utilisée.
> **Sévérité** : dette technique — faible mais à traiter **avant ouverture publique** (un contributeur externe ne sait pas distinguer le mort de l'utile).
> **Risque de régression** : nul (on retire du code non atteint) — à confirmer par compilation.

---

## Principe

Le mandat est explicite : *« pas de feature, on consolide l'existant »* et *« YAGNI »* implicite. Le code gardé « pour un futur appelant » est de la **feature spéculative** : il alourdit la surface, échappe aux tests (jamais appelé), et ment au lecteur sur ce qui est réellement utilisé. Pour un projet bientôt public, chaque `#[allow(dead_code)]` est une question qu'un reviewer externe se posera.

---

## 1. `#[allow(dead_code)]` — helpers spéculatifs (4 sites)

| Fichier | Symbole | Justification dans le code | Verdict |
|---------|---------|----------------------------|---------|
| `codegen/.../optimization/intrinsics/fast_math.rs:80` | `apply_to_basic(value, mode)` | « callers that pass a generic value … can use this » | **mort** — aucun appelant ; `apply_to_float`/`apply_to_instruction` couvrent les besoins réels |
| `codegen/.../slot.rs:49` | `LocalSlot::read(...)` | « Kept as a method for symmetry … so future callers don't have to re-derive » | **mort** — explicitement gardé pour un hypothétique « generic read helper » |
| `codegen/.../ctx/cache_keys.rs:21` | champ réservé | « reserved for `zext` site cache wiring » | **mort** — câblage jamais branché |
| `codegen/.../optimization/metadata/invariant_md.rs:32` | (à confirmer) | — | à vérifier ligne par ligne |

### Recommandation

**Supprimer** `apply_to_basic` et `LocalSlot::read` : ce sont des duplications spéculatives d'API (« par symétrie ») que personne n'appelle. La symétrie d'API n'est utile que si elle est consommée ; sinon c'est du poids mort qui doit être maintenu en cohérence avec ses cousins vivants à chaque refonte.

Pour le champ « reserved for zext » de `cache_keys.rs` : soit le câblage `zext` est imminent et documenté dans la roadmap → le garder avec un lien vers le ticket ; soit non → le retirer (on le réintroduira quand le besoin existera, c'est un champ trivial).

> **Garde-fou** : après suppression, `cargo build` doit passer (le `#[allow(dead_code)]` retiré ne doit plus rien masquer). Si un symbole supposé mort s'avère utilisé via un chemin non vu (macro, trait object), le compilateur le dira immédiatement.

---

## 2. `#[allow(unused_imports)]` — glue de ré-export (19 sites)

| Localisation | Nature |
|--------------|--------|
| `codegen/hir_codegen/expr/mod.rs` (×4) | `pub(crate) use super::{…}` de ré-export, atteints par les enfants via `super::Foo` |
| `codegen/hir_codegen/stmt/mod.rs` (×5), `runtime/mod.rs` (×2), `alloc/mod.rs` (×3), `mod.rs` (×4), `expr/leaves/mod.rs` (×1) | idem |

### Analyse

Ce **n'est pas** du vrai code mort : ce sont des ré-exports `pub(crate) use super::{…}` qui permettent aux modules enfants d'écrire `use super::ProgramCodegen` sans nommer le parent. Le lint `unused_imports` ne « crédite » pas l'usage indirect via `super::`, d'où l'`#[allow]`. Le `expr/mod.rs` documente d'ailleurs le motif. C'est un **idiome Rust acceptable**, mais qui produit 19 `#[allow]` qui ressemblent à du mort au premier regard.

### Recommandation (cosmétique, optionnelle)

Deux options, par préférence :

1. **Laisser tel quel mais documenter une fois** : ajouter un commentaire `// ré-export glue — voir expr/mod.rs` à chaque site (ou centraliser le motif dans un seul module `reexports.rs` par sous-arbre). Réduit la surprise du lecteur externe.
2. **Vérifier que chaque symbole ré-exporté est réellement consommé** par au moins un enfant : si certains ne le sont plus (drift de refactor), les retirer purement. Un `grep` par symbole sur le sous-arbre suffit. Probablement quelques-uns sont devenus inutiles au fil des splits de fichiers.

> Priorité basse. L'idiome est sain ; l'enjeu est uniquement la lisibilité pour un nouveau contributeur.

---

## 3. `#[allow(unused_unsafe)]` (1 site) — signal de refactor

**Fichier** : `codegen/src/binary/lib_lookup.rs:135`.

Un `unused_unsafe` signifie qu'un bloc `unsafe { … }` ne contient (plus) d'opération unsafe — typiquement le résidu d'un refactor où l'opération unsafe a migré ailleurs. Deux issues :

1. Si le bloc n'a plus rien d'unsafe → **retirer le `unsafe`** (et l'`#[allow]`). Un `unsafe` superflu dilue le signal « ici il y a un invariant à respecter ».
2. Si le `unsafe` est conservé volontairement (compat conditionnelle par plateforme, le bloc *est* unsafe sur une autre cible) → documenter pourquoi, sinon c'est trompeur.

> À trancher en lisant le contexte exact des lignes 130–140. Action rapide, signal de propreté important pour un projet « sérieux ».

---

## 4. Généralité spéculative dans les signatures (`too_many_arguments`)

Traité au **rapport 02 §7** sous l'angle duplication. Sous l'angle « généralité spéculative » : ces signatures à 8 paramètres exposent plus de surface que nécessaire et invitent à des appels positionnels fragiles. Le struct de forme proposé (rapport 02) réduit la surface ET supprime l'`#[allow]`.

---

## 5. Commentaires décrivant un état révolu (≈ code mort documentaire)

Recensé au **rapport 01 §2.4** : le commentaire « pending / fail loudly » au-dessus de `TryCatch`/`Synchronized`/`Defer` dans `stmt/dispatcher.rs` décrit ces constructs comme non implémentés alors qu'ils le sont. C'est du « code mort documentaire » : un commentaire qui ne correspond plus à rien. À réécrire (cf. rapport 01).

---

## 6. Synthèse

| # | Item | Sites | Action | Risque |
|---|------|-------|--------|--------|
| 1 | helpers `dead_code` spéculatifs | 4 | supprimer (`apply_to_basic`, `LocalSlot::read`), trancher les 2 autres | nul |
| 2 | glue `unused_imports` | 19 | documenter / élaguer les non-consommés | nul |
| 3 | `unused_unsafe` | 1 | retirer le `unsafe` superflu ou documenter | nul |
| 4 | signatures 8 args | 3 | struct de forme (rapport 02) | nul |
| 5 | commentaire « pending » périmé | 1 | réécrire (rapport 01) | nul |

---

## 7. Pourquoi traiter ce rapport avant l'ouverture publique

Un projet open-source sérieux est jugé, par les premiers contributeurs, sur sa **lisibilité du « ce qui sert vs ce qui ne sert pas »**. Chaque `#[allow(dead_code)]` « kept for symmetry / future callers » envoie le signal inverse de la rigueur affichée partout ailleurs (0 unwrap, watchdogs CI, fichiers ≤450 lignes). Nettoyer ces ~25 points aligne la perception externe sur la qualité réelle du cœur. C'est du polish à coût quasi nul et à fort retour de crédibilité.
