# Codegen bugs — Scellement des nœuds φ (PhiSeal / Diamond)

**Date:** 2026-07-13

**Lens:** Chasse aux φ mal scellés — prédécesseurs manquants ou en trop,
φ lu avant scellement, valeurs incohérentes en type. Cible : le type-state
`PhiSeal` et le `Diamond` du kernel (`axle_codegen_kernel`), et **tous** les
sites codegen qui les consomment (loops range, logique court-circuit, diamants
de contrôle, chaînes, arène inline, concurrence). Consolidation seule — aucun
code modifié. Citations `file:line` ; incertitudes marquées **(à confirmer)**.

Périmètre lu en entier :
- `crates/axle_codegen_kernel/src/builder/phi_seal.rs`
- `crates/axle_codegen_kernel/src/diamond.rs`
- `crates/axle_codegen_kernel/src/builder/mod.rs` (`phi`, `phi_seal`)
- usages : `loops/range/mod.rs`, `loops/range/latch.rs`, `expr/logic.rs`,
  `expr/control.rs`, `expr/diamond.rs`, `builtins/strings.rs`,
  `ops/cmp/strings.rs`, `alloc/arena_inline.rs`, `alloc/transitions.rs`,
  `concurrency/await_op.rs`, `concurrency/thunk.rs`.

Ne double PAS `sprint-11/CODEGEN_NULLABLE_DIAMOND` (qui traitait la coercition
de largeur au merge du `??` / ternary) : cette passe regarde le **scellement**
lui-même.

---

## Résumé

Le type-state `PhiSeal` est **sain** et fait ce qu'il annonce. `seal()`
(`phi_seal.rs:77-89`) refuse deux formes d'IR invalide en **tout profil de
build** (pas un `debug_assert!` qui disparaîtrait en release) : le φ à zéro
incoming (`count == 0`, ligne 78) et le φ dont un incoming a un type ≠ type du
φ (`type_mismatch`, ligne 83). Le `FnBuilder::phi` monoshot (`mod.rs:191-214`)
porte les deux mêmes gardes. `Diamond::seal` (`diamond.rs:41-72`) traite
correctement les quatre formes de vivacité (2 vivants → φ 2-incoming ou valeur
nue si `tv == ev` ; 1 vivant → φ 1-incoming ; 0 vivant → `unreachable` +
`zero_of(ty)`), et `require_exit` (ligne 77) transforme un « branche vivante
sans bloc de sortie » en `IrError::Shape` typée plutôt qu'en panic.

Les **neuf** sites consommateurs respectent tous la discipline
`add_incoming(...) → seal()` avec les bons handles de bloc :
`strings.rs:109-135` (φ header de la boucle `strlen`), `ops/cmp/strings.rs:138`,
`arena_inline.rs:367`, `transitions.rs:182`, `await_op.rs:206`, `thunk.rs:159`
(tous des joins à 2 incoming connus d'avance), et les trois sites à edge vivant
conditionnel — `logic.rs:75-83`, `control.rs:142-150`, `range/mod.rs:226-230` —
gèrent **manuellement** l'ajout d'incoming uniquement pour les arêtes vivantes
(`branch_if_live`), ce que `PhiSeal` seul ne peut garantir (voir S3-001).

Aucun **S1/S2**. Les défauts sont des **limites structurelles** du garde-fou
(ce qu'il ne peut PAS attraper) et un ordonnancement de validation tardif —
tous à sévérité S3/S4, aucun bloquant.

Comptes : **0 S1**, **0 S2**, **2 S3**, **2 S4**.

---

## Findings

### [S3-001] phi_seal.rs:77-89 — `seal()` ne vérifie PAS l'égalité #incoming == #prédécesseurs CFG
**Problème.** `seal()` garantit exactement deux choses : φ non-vide et types
cohérents. Il ne vérifie **pas** que le nombre d'arêtes ajoutées égale le nombre
de prédécesseurs réels du bloc dans le CFG. Un φ à 1 incoming posé sur un bloc
qui a 2 prédécesseurs passe `seal()` sans broncher, puis se fait rejeter par
`module.verify()` (« PHINode should have one entry for each predecessor »).

**Pourquoi ça compte.** La complétude de l'ensemble des prédécesseurs reste
**entièrement à la charge de l'appelant**. Les trois sites à vivacité
conditionnelle la traitent à la main : `logic.rs:75-83` n'ajoute l'incoming
`rhs` que si `(rhs_live, rhs_exit)` est `(true, Some)`, idem
`control.rs:142-150`. Un **nouveau** consommateur du kernel qui ferait confiance
à `seal()` pour « valider le φ » — au lieu de raisonner lui-même sur les arêtes
vivantes — expédierait un φ sous-peuplé. Scénario concret : un lowerer ajoute un
bloc `then` qui tombe (fall-through) dans le merge mais oublie qu'un `else`
vivant y branche aussi ; il n'ajoute qu'un incoming, `seal()` renvoie `Ok`, et
seule la passe `verify()` en fin de pipeline refuse la fonction — erreur de
compilation opaque, loin du site fautif. Ce n'est pas un miscompile (verify
attrape avant émission binaire), donc S3 (robustesse), pas S1.

**Correction.** Documenter explicitement dans le `//!` de `phi_seal.rs` que la
complétude des prédécesseurs n'est PAS couverte et reste la responsabilité de
l'appelant (le doc actuel ne le dit pas — il ne parle que du « ≥1 incoming »).
Optionnellement, offrir un `seal_checked(&self, expected_preds: usize)` qui
compare `count` au nombre de prédécesseurs du bloc courant quand celui-ci est
déjà entièrement construit.

**Réf.** `phi_seal.rs:77-89` ; mitigations manuelles : `logic.rs:75-83`,
`control.rs:142-150`.

---

### [S3-002] range/mod.rs:163-230 & strings.rs:109-138 — la valeur est prise via `value()` AVANT `seal()`, la vérif de type arrive donc en fin de lowering
**Problème.** Dans la boucle range (`range/mod.rs:167` : `let i_value = phi.value();`)
et dans `strlen` (`strings.rs:111` : `let i_val = expect_int(phi.value(), …)`),
la valeur SSA du φ est extraite **avant** que le back-edge existe et **avant**
`seal()`. Le corps de boucle est ensuite lowered en s'appuyant sur cette valeur.
`seal()` (`range/mod.rs:230`, `strings.rs:135`) n'est appelé qu'à la toute fin,
et sa valeur de retour `Ok(...)` est **jetée** (la valeur jointe a déjà été
consommée).

**Pourquoi ça compte.** La vérification `type_mismatch` de `seal()` ne se
déclenche donc qu'**après** avoir émis tout le corps de boucle + le compare +
l'incrément. Si un drift sema/codegen faisait arriver un `next_value`
(`range/mod.rs:227`) d'un type ≠ `ll_elem`, l'erreur ne remonterait qu'en fin de
`for_of_range`, après des dizaines d'instructions déjà émises dans le module
partiel. Pas de crash ni de miscompile — l'`Err` fait échouer proprement la
compilation et le module partiel est jeté — mais la validation tardive rend le
diagnostic moins localisé qu'il pourrait l'être. C'est le prix assumé du pattern
« header-φ lu avant le back-edge » ; à documenter, pas à corriger en dur.

**Correction.** Aucune corrective fonctionnelle nécessaire. Éventuellement,
lorsque `seal()` renvoie l'`Err` de type-mismatch, le mapper vers un message
qui nomme le site (« induction φ type drift ») plutôt que le `&'static str`
générique du kernel, pour raccourcir le chemin de diagnostic.

**Réf.** `range/mod.rs:167,226-230` ; `strings.rs:111,131-135`.

---

### [S4-001] phi_seal.rs — aucune application au `Drop` : un `?` entre `phi_seal()` et `seal()` laisse un φ non scellé dans le module
**Problème.** `PhiSeal` n'a pas d'impl `Drop`. Si un lowerer fait
`let mut phi = cg.ir().phi_seal(...)?;`, prend `phi.value()`, puis rencontre un
`?` (early-return sur erreur) **avant** d'appeler `seal()`, le `PhiSeal` est
droppé silencieusement et le nœud φ (potentiellement vide, ou à 1 incoming)
reste dans la fonction LLVM.

**Pourquoi ça compte.** La garantie affichée du type-state — « un appelant ne
peut pas extraire la valeur jointe sans sceller » — porte sur la **valeur**, pas
sur la **présence** du φ dans l'IR. Un chemin d'erreur laisse donc un φ
non-conforme derrière lui. Inoffensif en pratique (ce chemin renvoie `Err`, le
module partiel est jeté par `compile`, cf. `program_codegen.rs:418-420`), mais
c'est un écart entre l'invariant annoncé dans le `//!` et ce qui est réellement
garanti.

**Correction.** Préciser le `//!` : le type-state protège l'extraction de la
valeur, non l'absence de φ orphelin sur un chemin d'`Err`. Ne pas ajouter de
panic au `Drop` (interdit — `Drop` panicking pendant un unwind aborte).

**Réf.** `phi_seal.rs:24-46` (pas de `Drop`).

---

### [S4-002] diamond.rs:67-70 — branche « both-dead » : `zero_of(ty)` renvoyé dans un bloc `unreachable`, valeur consommable par erreur
**Problème.** Quand les deux branches d'un diamant terminent tôt
(`(None, None)`), `Diamond::seal` cape le merge avec `unreachable()` puis renvoie
`fb.zero_of(ty)` (une constante). Le merge est bien mort, donc la valeur n'est
jamais atteinte à l'exécution.

**Pourquoi ça compte.** C'est **correct** (le commentaire `diamond.rs:32-34` le
justifie : « garder le slot type-correct »). Signalé seulement parce que
l'appelant reçoit une valeur SSA d'apparence normale (`const_zero`) issue d'un
bloc `unreachable` ; s'il l'utilisait comme incoming d'un φ **aval** situé dans
un bloc atteignable, il introduirait un prédécesseur mort — sûr pour LLVM (les
prédécesseurs unreachable sont acceptés dans un φ, cf. `latch.rs:150-153`) mais
sémantiquement trompeur. Aucun cas d'usage actuel ne fait ça. Note de vigilance.

**Correction.** Aucune. Le contrat est correct et documenté ; item de complétude.

**Réf.** `diamond.rs:67-70`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | phi_seal.rs:77-89 | `seal()` ne vérifie pas #incoming == #préds CFG → φ sous-peuplé possible, attrapé seulement par `verify()` | documenter la limite ; option `seal_checked(expected_preds)` |
| S3-002 | 🟡 S3 | range/mod.rs:167,230 ; strings.rs:111,135 | valeur prise via `value()` avant `seal()` → vérif de type tardive (fin de lowering) | RAS fonctionnel ; message d'erreur nommant le site |
| S4-001 | 🔵 S4 | phi_seal.rs | pas de `Drop` : `?` avant `seal()` laisse un φ orphelin (module jeté quand même) | préciser le `//!` |
| S4-002 | 🔵 S4 | diamond.rs:67-70 | both-dead renvoie `zero_of` dans un bloc `unreachable` | RAS ; vigilance si réutilisé en φ aval |

**Verdict de la passe : APPROVED (aucun bloquant).** Le type-state `PhiSeal` et
`Diamond` tiennent leurs promesses : φ vide et φ type-incohérent sont refusés en
tout profil, et les neuf sites consommateurs respectent le protocole. Le seul
angle mort réel — la **complétude de l'ensemble des prédécesseurs** — est
délégué à l'appelant et correctement géré par les trois sites à edge vivant
conditionnel ; il ne devient un risque que pour un futur consommateur qui
ferait à tort confiance à `seal()` seul. À confirmer : qu'aucun site hors des
neuf recensés n'appelle `phi_seal`/`phi` (grep `phi_seal\|\.phi(` propre).
