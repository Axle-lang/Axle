# Audit ciblé — reliquat *use-after-free* & fuites mémoire (build *dev*)

> Jury de soutenance. **Preuve ou rien**, **VÉRIFIÉ** ≠ **SOUPÇONNÉ**. Aucune localisation inventée.
> **Contrainte d'environnement :** pas de toolchain LLVM dans le bac à sable, **aucun binaire exécuté**. Constats par lecture source/IR/spec + tests déclarés dans le dépôt.
> **Périmètre strict :** uniquement ce qui **reste à faire** sur le *use-after-free* (sûreté temporelle) et les **fuites**. Ce qui est déjà fermé est listé une fois en §0 pour cadrage, sans détail.
> **Objectif de chaque item :** constat vérifié → pourquoi c'est ouvert → **correctif propre, optimal *et* sûr** (avec le piège de soundness à ne pas rater).

---

## 0. Déjà fermé (cadrage, non détaillé)

Vérifié dans `axle-dev`, donc **hors reliquat** : refcount `inc/dec` avec retour exploité (`refcount_dec` renvoie `1` au dernier drop → dtor + `axle_shared_free`, câblé dans `alloc/refcount.rs` + `array_free.rs`) ; gate `unsafe` réel + `E0707` ; garde OOB statique **et** dynamique (`gep.rs:161-163`) ; transitions `own↔Shared` pour payload classe (`transitions.rs`, test `shared_wrap_try_unwrap.axle`) ; double-free sur réassignation (détection d'alias `owned_origins`/`is_alias` du `drop_insertion`) ; dtor de champ synthétisé pour les **classes utilisateur** (`synth_dtor`, tests `strmap_*.axle`) ; fuite `AxleString` (G-01) ; routing alloc stampé par sema (`alloc_routing`, CONV-001 respecté).

---

## 1. Synthèse du reliquat

| # | Sév. | Classe | Statut | Une phrase |
|---|---|---|---|---|
| **T-1** | S1 | UAF | VÉRIFIÉ (spec) | Un emprunt qui s'échappe de son propriétaire (stocké/retourné) n'est pas suivi — pas d'inférence de régions. |
| **T-2** | S1 | UAF/miscompile | VÉRIFIÉ (code) | `noalias` stampé sur `own` sans preuve d'unicité → LLVM peut miscompiler un cas aliasé. |
| **L-1** | S2 | Fuite | VÉRIFIÉ (roadmap+code) | Un `own T` heap non stack-promu (ex. résultat de `Shared.try_unwrap`) n'est pas libéré au scope-exit. |
| **L-2** | S2 | Fuite (soundness-critique) | VÉRIFIÉ (roadmap+code) | La stdlib `HashMap` (handle-class) a un `__dtor` émis mais **jamais invoqué** → fuite des buffers. |
| **L-3** | S2 | Fuite | VÉRIFIÉ (roadmap) | Champ objet `HeapOwned<T>` simple (`class Outer { inner : Inner }`) → `owned_field_cleanup` renvoie `None`, `inner` fuit. |
| **L-4** | S2 | Fuite (+ UB latent) | VÉRIFIÉ (code) | Allocations huge (`T[N]` ≥ 2 MiB via mmap) jamais libérées ; `__axle_runtime_huge_free` existe mais codegen ne l'appelle pas. |
| **L-5** | S2 | Fuite | VÉRIFIÉ (code) | Cycle de `Shared<T>` ne descend jamais à zéro — pas de `Weak<T>` (header `[strong|size]`). |

**Insight directeur :** L-1, L-2, L-3 et L-4 sont **le même trou** — il manque dans `drop_insertion` un *teardown d'`own` heap, tier-aware et escape-aware*. Le correctif unifié est en §3. T-1/T-2 et L-5 sont distincts et traités séparément.

---

## 2. USE-AFTER-FREE (sûreté temporelle)

### T-1 — Emprunt qui s'échappe de son propriétaire (S1, VÉRIFIÉ)

**Constat.** `philosophy.md:40-42` : *« a borrow that escapes its owner's scope is not tracked (no region inference). »* `flow-lattice.md:71` : *« reference lifetimes are not tracked beyond the borrow's owning scope. »* L'escape analysis ne sert qu'au choix de tier (`alloca` vs heap), elle est function-local et conservatrice (`escape-analysis.md:64`) — elle **ne rejette aucun dangling**. Vecteur safe concret (ancien soundness-001) : un callee qui **persiste** un paramètre `borrowed`/`mut` (le range dans un champ, le retourne) — aucun check ne l'interdit.

**Pourquoi c'est ouvert.** Attraper ça « complètement » = inférence de lifetimes = borrow checker, explicitement refusé (`philosophy.md:1-6`).

**Correctif propre (sans lifetimes) — *références de seconde classe*.** Au lieu de suivre les durées de vie, **interdire à un emprunt de persister**. Règle : une valeur `borrowed`/`mut` ne peut être ni stockée dans un champ, ni retournée, ni envoyée à travers `spawn` ; seuls `own` et `Shared<T>` le peuvent. Si un emprunt ne vit que **pendant** le cadre d'appel (comme un `const&`/`&mut` non stockable), alors « l'emprunt survit au propriétaire » devient **inexprimable** en code safe.
- **Sûr** : ferme le dangling par construction, pas par analyse de flot fragile.
- **Optimal** : zéro coût runtime, c'est un check sema (un walk sur les positions d'échappement d'un binding emprunté). Pas de régions, pas d'annotations utilisateur.
- **Mise en œuvre** : check `hir_checks/ownership/borrow_escape.rs`, code `E0509`, + samples `compile_fail` (retour d'emprunt, champ = emprunt, `spawn(borrow)`). Le `LowerCtx` connaît déjà le mode de chaque param.
- **Piège** : bien distinguer « stocker l'emprunt » (interdit) de « lire l'emprunt et copier la valeur » (autorisé). Le check porte sur le *binding emprunté*, pas sur les valeurs dérivées par copie.

### T-2 — `noalias` sans preuve d'unicité (S1, VÉRIFIÉ — soundness-002)

**Constat.** `noalias` est propagé depuis `p.noalias` (`lower_param.rs:63`, `preregister_signatures.rs:78`) sur la seule base du type `own`, sans interdire l'aliasing au site d'appel. `let b = a; f(a, b)` vers deux params `own`/`noalias` → deux pointeurs aliasés tous deux `noalias` → LLVM réordonne/fusionne en supposant l'absence d'alias → **miscompilation**. L'aliasing mutable n'étant pas interdit (`philosophy.md:38`), le cas est atteignable.

**Correctif propre — *prouver ou ne pas stamper*.** Ne poser `noalias` que lorsque l'unicité est **prouvée** au site (le binding n'a pas d'alias vivant). L'information existe déjà : le `drop_insertion` calcule `owned_origins`/`is_alias` ; la même origine partagée signale l'aliasing. À défaut de preuve → **omettre** `noalias` (correct mais moins optimisé) plutôt que le poser à tort.
- **Sûr par défaut** : l'absence de `noalias` ne casse jamais ; sa présence à tort, oui.
- **Optimal** : on garde `noalias` sur le cas commun (réellement unique), on ne le perd que sur le cas aliasé rare.
- **Mise en œuvre** : passer un fait « aliasing-libre prouvé » de sema vers le stamp `param_abi_attrs`. Alternative plus stricte : un check `E0510` qui *interdit* de passer deux args aliasés à des params `own` (rend l'unicité vraie, donc `noalias` toujours valide).

> **Note UAF/teardown :** L-2 et L-3 ci-dessous sont **soundness-critiques** car un teardown mal posé = **double-free** (donc UAF). Ils sont classés en fuites (leur état *actuel* est la fuite), mais leur correctif doit franchir la barre anti-double-free du §3.

---

## 3. FUITES — et le correctif unifié

### Le trou commun (L-1 / L-2 / L-3 / L-4)

`drop_insertion` sait libérer trois formes (`emit_dec.rs`) : `StackDtor` (classe stack avec `~Class()`), `FreeArray` (tableau dynamique `T[]`, avec discriminateur par élément), `RefcountDec` (`Shared<T>`). **Ce qui manque** : le teardown d'un **`own T` heap simple** (objet, champ objet, allocation huge) qui n'est ni un tableau, ni stack-promu, ni `Shared`. D'où quatre fuites qui sont **une seule capacité absente**.

#### L-1 — `own T` heap non stack-promu non libéré (S2, VÉRIFIÉ)

`remaining.md:206-211` (*verbatim*) : *« a malloc'd `own T` that the escape pass cannot stack-promote (e.g. the value `Shared.try_unwrap` recovers) is not auto-freed: a memory-safe leak, never UB. `drop_insertion` would need an owned-local free path (with the existing escape-skip…). »* L'exemple est exactement le `own` récupéré par `try_unwrap` — directement lié au flux `Shared`.

#### L-2 — Teardown des handle-classes : fuite stdlib `HashMap` (S2, soundness-critique, VÉRIFIÉ)

`remaining.md:211-235` : `synth_dtor` génère bien un dtor de champ pour les classes **utilisateur** (corrigé), mais une classe **stdlib** avec champs est une *handle class* (`add_stdlib_handle_class`) : `new HashMap<K,V>()` descend en handle opaque, et `drop_insertion` n'a **aucun teardown pour les locals handle-class** → `HashMap::__dtor` est émis dans le bitcode stdlib mais **jamais invoqué**. Fuite des buffers internes. *Soundness-critique : un teardown faux double-free le handle.*

#### L-3 — Champ objet `HeapOwned<T>` simple non libéré (S2, VÉRIFIÉ)

`remaining.md:236-244` : pour `class Outer { inner : Inner }`, `owned_field_cleanup` renvoie `None` → `inner` fuit. Un `free` libc aveugle crasherait (le tier de `inner` est décidé par l'escape analysis) → il faut un **dtor-then-free tier-aware** du champ.

#### L-4 — Allocations huge jamais libérées (S2, fuite + UB latent, VÉRIFIÉ)

`memory.rs` (*verbatim*) : *« The caller never frees the result today. A future explicit-free path needs a paired `munmap` — codegen would track the allocator origin per binding… »*. Le routing huge est stampé pour `T[N]` ≥ `HUGE_PAGE_MIN_BYTES` (`alloc.rs:108,172`) ; `__axle_runtime_huge_free(ptr, size)` (munmap) **existe** (`memory.rs:263`) mais **aucun site codegen ne l'appelle** (grep `huge_free`/`munmap` côté codegen = vide). Conséquence : sur un process long qui alloue beaucoup de tableaux huge, fuite non bornée (reclaim seulement à l'exit). **UB latent** : si on « corrige » naïvement en libérant un buffer mmap'd via `libc::free`, c'est un *deallocator mismatch* = UB. (Note : les tableaux **dynamiques** `malloc<T>` passent eux par `libc::malloc`/`libc::free` — cohérents et libérés ; le problème est cantonné au huge statique.)

### Correctif unifié — *teardown `own` tier-aware & escape-aware*

Une seule capacité ferme L-1→L-4 proprement :

1. **Étendre le tag de tier à tout binding possédé.** Sema (`alloc_routing`) stampe déjà `HirAllocStrategy` (Stack / Arena / LibcMalloc / Huge / Shared) sur les allocations. Le porter sur **chaque `own` local et chaque champ `HeapOwned<T>`**, pas seulement les tableaux. Ce tag **est** l'« allocator origin per binding » que `memory.rs` réclame.

2. **Un chemin `drop_insertion` unique** qui, au scope-exit d'un `own` heap (ou à la destruction d'un objet pour ses champs), émet :
   - `~Class()`/`__dtor` si présent, **puis**
   - le déallocateur **dicté par le tier** : Stack → rien ; Arena → rien (reset) ; LibcMalloc → `libc_free` ; **Huge → `__axle_runtime_huge_free(ptr, size)`** ; Shared → diamant `refcount_dec (== 1) → dtor → shared_free`.

3. **Garde anti-double-free (la barre de sûreté).** Réutiliser le skip existant : binding `Consumed` (retourné/déplacé) ou alias (`owned_origins`/`is_alias`) → **pas** de free. C'est ce que le roadmap exige explicitement (« a handle returned, stored in a field, or moved must not be freed by the caller »).

**Pourquoi c'est *sûr*** : (a) le tag de tier supprime le *deallocator mismatch* (on libère un mmap avec `munmap`, un malloc avec `free` — jamais l'inverse, fin de l'UB latent L-4) ; (b) le skip escape/alias supprime le *double-free* (la faute soundness-critique de L-2/L-3) ; (c) `dtor` avant `free` garantit l'ordre de destruction.

**Pourquoi c'est *optimal*** : (a) tout est **décidé en sema, transcrit en codegen** (CONV-001) — le choix du déallocateur est statique, **zéro branche runtime** pour le sélectionner ; (b) tiers Stack/Arena → teardown à coût nul ; (c) compose avec l'élision `inc/dec` refcount déjà prévue (`remaining.md:761`) pour effacer les paires retain/release redondantes ; (d) `__axle_runtime_huge_free` fait un *trim* munmap déjà optimisé (`memory.rs:128-211`).

**Pour L-2 spécifiquement**, deux voies (le roadmap les nomme) : soit un *handle-lifecycle drop* (au scope-exit d'un local handle-class : appeler le dtor enregistré puis libérer le struct handle), soit — **recommandé** — modéliser les collections stdlib en `HeapOwned<T>` pour qu'elles tombent dans le chemin class-drop ci-dessus **sans nouvelle logique de drop**. La seconde voie réduit la surface de soundness (un seul chemin de teardown à prouver).

**Ordre de réalisation** : (3.1) tag de tier sur `own`/champs → (3.2) chemin teardown + dispatch tier → (3.3) câbler `__axle_runtime_huge_free` (ferme L-4 + l'UB latent) → (3.4) `HeapOwned<T>` pour `HashMap` (ferme L-2) → (3.5) champ objet simple (ferme L-3). Chaque étape gated par les samples anti-double-free.

### L-5 — Fuite sur cycle de `Shared<T>` (S2, VÉRIFIÉ)

**Constat.** Header `Shared` = `[strong (AtomicU64) | size (u64)]` (`refcount.rs:36-43`), pas de slot faible (`grep weak` = vide). Un cycle `A.shared → B.shared → A` ne descend jamais à zéro → fuite (`philosophy.md:43-44`).

**Correctif propre — `Weak<T>`, pas de collecteur de cycles.** Ajouter un compteur faible : header `[strong | weak | size]` (16 → 24 o), `Shared::downgrade() : Weak<T>`, `Weak::upgrade() : Nullable<Shared<T>>`. Le backing n'est libéré que quand `strong == 0` ; le header n'est `dealloc`'d que quand `strong == 0 && weak == 0`.
- **Sûr** : casse les cycles dès lors qu'une arête est `Weak` (responsabilité du concepteur de structure, comme `Rc`/`Arc` + `Weak` en Rust) ; pas de collecteur runtime contraire à la philosophie.
- **Optimal** : coût **nul tant qu'on n'utilise pas `Weak`** ; `upgrade` est un `fetch_add` conditionnel atomique (pattern `Arc::upgrade`). L'extension du header est le seul coût ABI fixe (16→24 o) — à arbitrer.
- **Mise en œuvre** : étendre `refcount.rs` (3 primitives : `weak_inc`/`weak_dec`/`upgrade`), le type `Weak<T>` côté sema, et les transitions. La logique de free de §3 doit lire le tier Shared et router le `dealloc` du header sur la condition `strong==0 && weak==0`.

---

## 4. CARTE DE CONFIANCE (reliquat)

| Sujet | Statut | Note |
|---|---|---|
| Dangling borrow non suivi | **V** | `philosophy.md:40-42`, `flow-lattice.md:71` (T-1). |
| `noalias` non prouvé | **V** | `lower_param.rs:63` + aliasing autorisé (T-2). |
| `own T` heap non libéré | **V** | `remaining.md:206-211` + absence de chemin dans `emit_dec.rs` (L-1). |
| Handle-class `HashMap` dtor non invoqué | **V** | `remaining.md:211-235` (L-2). |
| Champ `HeapOwned<T>` non libéré | **V** | `remaining.md:236-244` (L-3). |
| Huge alloc non libérée | **V** | `memory.rs:28-31,60`, codegen sans appel `huge_free` (L-4). |
| `Weak<T>` absent / cycle | **V** | `refcount.rs:36-43`, grep vide (L-5). |
| Robustesse de l'escape-skip réutilisé par §3 | **S** | la skip existe pour les tableaux ; **non re-prouvée** sur objets/handles — à valider par sample double-free (cf. tripwires). |

---

## 5. PLAN ORDONNÉ (reliquat uniquement)

Effort : **S** ≤ 1 j · **M** 1-5 j · **L** 1-2 sem.

| Ordre | Action | Réf | Sév | Effort |
|---|---|---|---|---|
| 1 | Check « emprunt non persistable » (`E0509`) + samples `compile_fail` | T-1 | S1 | M |
| 2 | `noalias` prouvé-ou-omis (lecture `owned_origins`/`is_alias`) | T-2 | S1 | M |
| 3 | Tag de tier sur tout `own`/champ + chemin teardown `drop_insertion` (dtor→free tier-aware, gated escape/alias) | L-1/L-3 | S2 | L |
| 4 | Câbler `__axle_runtime_huge_free(ptr,size)` via le tag de tier | L-4 | S2 | M |
| 5 | `HashMap` en `HeapOwned<T>` (voie recommandée) → ferme L-2 par le chemin de (3) | L-2 | S2 | L |
| 6 | `Weak<T>` : header `[strong|weak|size]`, downgrade/upgrade, free conditionnel | L-5 | S2 | L |

**Chemin critique fuites :** 3 → 4 → 5 (une capacité ferme L-1/L-3/L-4/L-2). **Chemin critique UAF :** 1 → 2.

---

## 6. TRIPWIRES (anti-régression / anti-double-free)

1. `compile_fail` : retour d'un emprunt, champ initialisé à un emprunt, `spawn(borrow)` → `E0509` (verrou T-1).
2. IR / `compile_pass` : deux args aliasés vers params `own` → **pas** de `noalias` sur l'IR (ou `E0510`) (verrou T-2).
3. `compile_pass` : `Shared.try_unwrap` → `own` utilisé puis sorti de scope → **un seul** `libc_free` sur l'IR (verrou L-1, anti-double-free).
4. `compile_pass` : `HashMap` local sorti de scope → `HashMap::__dtor` **appelé une fois** puis free (verrou L-2, anti-double-free).
5. IR : tableau huge `T[N]` (≥ 2 MiB) sorti de scope → appel `__axle_runtime_huge_free`, **jamais** `libc_free` (verrou L-4, anti-mismatch UB).
6. `compile_pass` : binding `own` **retourné/déplacé** → **aucun** free émis (verrou transversal escape-skip).
7. Matrice fuzz `--sanitizer={address,leak}` sur ces samples (le roadmap §1307 la prévoit déjà) : zéro fuite, zéro double-free.

---

## 7. CONCLUSION

Le reliquat *temporel* et *fuites* se réduit à **trois chantiers cohérents** :

1. **UAF safe** (T-1/T-2) — fermable **sans borrow checker** : rendre les emprunts non-persistables (`E0509`) et ne stamper `noalias` que prouvé. Coût quasi nul, sûr par construction.
2. **Une seule capacité de teardown** (L-1/L-2/L-3/L-4) — un *free d'`own` heap tier-aware et escape-aware* dans `drop_insertion`, dicté par un tag de tier sema (CONV-001), gated par la skip escape/alias existante. C'est **à la fois** optimal (décision statique, zéro branche runtime, tiers Stack/Arena gratuits) **et** sûr (le tag tue le mismatch de déallocateur ; la skip tue le double-free). Le runtime a déjà la primitive manquante (`__axle_runtime_huge_free`) — il faut juste l'appeler.
3. **`Weak<T>`** (L-5) — la seule réponse propre au cycle-leak, à coût nul tant qu'inutilisée, sans collecteur contraire à la philosophie.

Aucun de ces correctifs ne réintroduit de lifetimes ni de GC. Tous restent dans le cadre « sûr par défaut, danger marqué, possession déterministe ». Le risque résiduel à surveiller est **le double-free** lors de l'ajout du teardown objet/handle (barre soundness explicitement posée par le roadmap) — d'où les tripwires 3-6 comme condition de fusion.
