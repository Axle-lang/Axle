# Codegen bugs — Garde de terminateur du FnBuilder

**Date:** 2026-07-13

**Lens:** Chasse aux blocs mal terminés — double terminateur (deux `ret`/`br`
sur le même bloc) et bloc **tombant** (fall-through) sans branche. Cible : la
garde `require_open_block` du `FnBuilder` (`axle_codegen_kernel`) et les
dispatchers / lowerers qui s'y appuient. Consolidation seule — aucun code
modifié. `file:line` réels ; incertitudes **(à confirmer)**.

Périmètre lu en entier :
- `crates/3-codegen/axle_codegen_kernel/src/builder/mod.rs`
  (`is_terminated`, `require_open_block`, `br`, `cond_br`, `unreachable`)
- `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs`
  (`ret`, `switch`, `store`, `load`, `call`, `alloca`)
- `crates/3-codegen/axle_codegen_kernel/src/builder/gep.rs` (les deux GEP gardés)
- usages : `expr/logic.rs`, `expr/control.rs`, `stmt/if_stmt.rs`,
  `exceptions/{dispatch,try_catch}.rs`, `loops/range/{mod,latch}.rs`,
  `functions/emit_body.rs`.

---

## Résumé

La garde **contre le double terminateur** est complète et honnête. Les cinq ops
terminantes — `br` (`mod.rs:248`), `cond_br` (`mod.rs:259`), `unreachable`
(`mod.rs:276`), `ret` (`ops.rs:63`), `switch` (`ops.rs:462`) — passent toutes par
`require_open_block(invariant)` (`mod.rs:210-215`) qui renvoie une
`IrError::Shape` typée si le bloc courant est déjà terminé, en **tout profil de
build** (le doc `mod.rs:206-209` explique pourquoi ce n'est pas un
`debug_assert!`). C'est la bonne posture : un second terminateur est de l'IR
invalide que seul `verify()` rejetterait sinon. La garde déborde le cercle des
terminateurs sur une famille : les deux GEP (`gep.rs:96`, `gep.rs:127`) la
prennent aussi, sous `TERMINATED_GEP` (`mod.rs:113-115`).

Côté appelants, la fermeture des fall-through est disciplinée : `branch_if_live`
(helper codegen) est appelé partout où un bloc peut soit tomber soit avoir
déjà terminé (`latch.rs:100`, `logic.rs:66`, `control.rs:102`,
`if_stmt.rs:60,69`, `exceptions/dispatch.rs:41,200`), et les sites vérifient
`current_block_is_terminated()` avant de brancher (`emit_body.rs:147`,
`control.rs:169`, `range/mod.rs:329`).

Le point faible est **structurel et double** : (1) le kernel ne peut pas
attraper l'**absence** de terminateur (un bloc laissé tombant sans `br`), et
(2) `require_open_block` ne protège que les terminateurs et les deux GEP — un
`store`/`call`/`load` émis dans un bloc déjà terminé n'est PAS refusé et produit
de l'IR invalide qcallée seulement par `verify()`. Les deux relèvent de la
robustesse (S3) : `verify()` attrape en amont de l'émission binaire, donc pas de
miscompile ni de crash du binaire produit — mais le diagnostic est opaque et
distant du site fautif.

Comptes : **0 S1**, **0 S2**, **2 S3**, **1 S4**.

---

## Findings

### [S3-001] mod.rs:199-215 — `require_open_block` ne garde ni `store`, ni `call`, ni `load` ; posés sur un bloc terminé ils produisent de l'IR invalide
**Problème.** `store` (`ops.rs:48`), `load` (`ops.rs:183`), `call` (`ops.rs:339`),
`int_compare`, etc. délèguent directement à inkwell **sans**
`require_open_block` — contrairement aux terminateurs et aux deux GEP
(`gep.rs:96,127`), qui l'ont. Or `position_at_end` d'un bloc terminé insère la
nouvelle instruction **après** le terminateur — IR invalide (« Instruction does
not dominate all uses » / instruction après terminateur).

**Pourquoi ça compte.** Le garde-fou du kernel est asymétrique : il empêche un
2ᵉ *terminateur* mais laisse passer une instruction *ordinaire* posée après un
`ret`/`br`. Scénario concret : un lowerer lowere une sous-expression qui
`return` (le bloc courant devient terminé), puis — sans re-vérifier
`current_block_is_terminated()` — émet un `store` du résultat. inkwell l'insère
après le `ret` ; `seal`/verify le rejette bien plus loin. Les sites actuels
évitent ça par des checks `current_block_is_terminated()` explicites
(`control.rs:169`, `match_expr.rs:84`, `post_call_check.rs:44`), mais rien dans
le kernel ne le **force** : la
protection dépend de la vigilance de chaque appelant. Pas un miscompile
(verify attrape), donc S3.

**Correction.** Soit documenter clairement dans le `//!` de `ops.rs` que les ops
non-terminantes n'ont pas de garde « bloc ouvert » et que l'appelant DOIT
vérifier `is_terminated()` après tout lowering pouvant diverger ; soit ajouter
un `require_open_block` (ou au moins un `debug_assert!` en plus du chemin
release) sur `store`/`call` qui sont les vecteurs les plus fréquents d'un
after-terminator.

**Réf.** `ops.rs:48,183,339` (pas de garde) vs `mod.rs:210-215` +
`ops.rs:63,462` + `gep.rs:96,127` (les sept sites qui l'appellent).

---

### [S3-002] mod.rs — aucune détection du bloc **tombant** (absence de terminateur), seul `verify()` l'attrape
**Problème.** Le dual de la garde double-terminateur n'existe pas : rien ne
signale qu'un bloc a été rempli d'instructions puis **jamais** terminé. Un
lowerer qui `position(new_bb)`, émet du code, puis oublie le `br`/`ret` final
laisse un bloc sans terminateur — rejeté par `verify()` (« Basic Block does not
have terminator! »).

**Pourquoi ça compte.** C'est l'absence, pas la présence — le kernel ne peut la
détecter qu'à la construction complète de la fonction, ce qu'il ne fait pas
(pas de passe de clôture par fonction). La mitigation est entièrement dans les
appelants : `emit_body.rs:147-149` pose un `emit_default_return` de secours si
le bloc final n'est pas terminé, et `branch_if_live` ferme les fall-through
intermédiaires. Mais un bloc **intermédiaire** ouvert (p.ex. un `update_bb`
appended puis jamais rempli/branché sur un chemin d'erreur précoce) échapperait
à `emit_default_return` (qui ne regarde que le bloc courant). Robustesse S3 :
verify attrape, pas de binaire fautif.

**Correction.** Envisager une garde par-fonction en fin de `emit_body` : itérer
les basic blocks de la fonction et vérifier que chacun a un terminateur, en
renvoyant une `CodegenError` nommant le bloc fautif — diagnostic bien plus
localisé que le message générique de `verify()`. À évaluer côté coût (une passe
linéaire par fonction).

**Réf.** `emit_body.rs:147-149` (secours sur le bloc courant seulement) ;
`mod.rs:199-204` (`is_terminated` ne concerne que le bloc positionné).

---

### [S4-001] mod.rs:199-204 — `is_terminated()` renvoie `false` quand aucun bloc n'est positionné : « rien à terminer » et « pas encore terminé » se confondent
**Problème.** `is_terminated()` renvoie `false` si `get_insert_block()` est
`None`. `require_open_block` laisse donc passer un `br`/`ret` émis alors
qu'aucun bloc n'est positionné ; l'échec surgit ensuite dans inkwell
(`BuilderError::UnsetPosition`).

**Pourquoi ça compte.** Le doc (`mod.rs:193-198`) assume ce choix explicitement
(« an emission on an unpositioned builder still fails with its own
`UnsetPosition` error »). Donc l'erreur remonte quand même, juste via un autre
canal (`IrError::Builder` au lieu de `IrError::Shape`). Pas de faille — deux
messages pour deux causes voisines. Signalé pour complétude : un appelant qui
lit l'`invariant` de `Shape` pour diagnostiquer ne le verra pas dans ce cas.

**Correction.** Aucune requise. Éventuellement, faire remonter un `Shape("no
block positioned")` plus parlant que le `UnsetPosition` brut d'inkwell.

**Réf.** `mod.rs:193-204`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | ops.rs:48,183,339 | `store`/`load`/`call` sans garde « bloc ouvert » → after-terminator possible, attrapé par `verify()` | garde ou doc explicite ; `debug_assert!` sur `store`/`call` |
| S3-002 | 🟡 S3 | mod.rs / emit_body.rs:147 | bloc **tombant** (sans terminateur) indétectable par le kernel ; secours ne couvre que le bloc courant | passe par-fonction en fin d'`emit_body` nommant le bloc fautif |
| S4-001 | 🔵 S4 | mod.rs:199-204 | `is_terminated()==false` sans bloc positionné → erreur via `UnsetPosition` et non `Shape` | RAS ; message plus parlant |

**Verdict de la passe : APPROVED (aucun bloquant).** La garde contre le **double
terminateur** est complète, typée et active en tout profil — c'est le risque
principal et il est couvert. Les deux angles morts (ops non-terminantes non
gardées ; bloc tombant indétectable) sont **structurels au kernel** et
entièrement rattrapés en pratique par la discipline des appelants
(`branch_if_live`, checks `current_block_is_terminated()`) puis, en dernier
ressort, par `module.verify()` avant émission binaire — donc jamais un
miscompile ni un segfault du binaire produit. À confirmer : qu'aucun lowerer
n'émet un `store`/`call` sans check de terminaison sur un chemin où le lowering
précédent peut diverger (audit ciblé des sites `lower_expr` suivis d'un `store`).
