# Audit — `axle_codegen::hir_codegen::stmt` (dispatcher de statements, defer, exhaustivité)

**Périmètre.** `crates/axle_codegen/src/hir_codegen/stmt/` : `dispatcher.rs`,
`mod.rs`, `cleanup.rs`, `break_continue.rs`, `drop_enum.rs`, `if_stmt.rs`,
`return_stmt.rs`, `var_decl.rs`, `tests.rs`. Examiné en complément (pour comprendre
le contrat de pile LIFO et le funnel de sortie) :
`ctx/cleanup_chain.rs`, `functions/emit_body.rs`, `exit.rs`, `termination.rs`,
`axle_hir/src/stmt/mod.rs`, `axle_parser/src/statements/jumps.rs`.

**Thématique.** Routage `HirStmtKind` → lowerer, discipline de la pile `defer_stack`
(garde frame absente = `internal_err`), exhaustivité du match, recherche d'un
statement avalé / d'une pile LIFO non gardée.

**Sévérité dominante.** S2 (un trou de garde dans la boucle de flush des defers qui
peut produire de l'IR malformée sur un cas-source légal), le reste S3/S4.

**Risque de régression des corrections proposées.** Faible. Les durcissements
proposés ajoutent des gardes (`current_block_is_terminated`) symétriques à celles
déjà présentes ailleurs, ou remplacent un `_` par une énumération exhaustive ; aucun
ne change la sémantique d'un programme valide.

---

## Ce qui est SAIN (pour éviter une « correction » destructrice)

Avant les findings, le calibrage honnête — la majeure partie de ce code est correcte
et il ne faut pas la « réparer » :

- **Exhaustivité du dispatcher `HirStmtKind` (CONV-003).** Le `match &stmt.kind`
  (`dispatcher.rs:49`) énumère les **30 variants** de `HirStmtKind`
  (`axle_hir/src/stmt/mod.rs:153-314`) sans bras `_`. Vérifié variant par variant :
  `VariableDecl, Expression, Return, If, While, DoWhile, ForLoop, ForOf, Break,
  Continue, Throw, TryCatch, TryResources, Synchronized, Defer, Free, FreeArray,
  StringFree, MutexDestroy, StackDtor, DropOwnedObject, DropArray, DropEnumPayload,
  SuperCall, Block, ArrayFill, ArrayCopy, NestedItem, Error`. Un nouvel ajout cassera
  la compilation de codegen — exactement le garde-fou voulu. **Ne pas y toucher.**

- **Garde de la frame defer absente (le point central du périmètre).**
  `dispatcher.rs:155-157` :
  `let Some(frame) = cg.state.scopes.defer_stack.last_mut() else { return Err(internal_err(msg::DEFER_WITHOUT_FRAME)); };`
  La frame est poussée une fois par corps de fonction (`emit_body.rs:116`) et dépilée
  une fois (`emit_body.rs:134`), avec une assertion anti-leak inter-fonctions
  (`emit_state.rs:306-308`). Le `Defer` n'avale rien et n'émet aucun IR : il pousse
  le corps cloné pour flush LIFO ultérieur. C'est correct et bien documenté.

- **Pile LIFO des defers gardée sur l'erreur.** `flush_pending_defers`
  (`cleanup_chain.rs:109-131`) et `flush_pending_defers_above_depth`
  (`cleanup_chain.rs:144-168`) re-poussent le statement dépilé sur le chemin d'échec
  (`frame.push(stmt)`), pour que la pile reste cohérente. Bonne hygiène.

- **Chaîne de sortie unique.** `return` (`return_stmt.rs`), tail-expr
  (`emit_body.rs:lower_body`) et fallback passent tous par `emit_function_exit`
  (`exit.rs:59`), qui réordonne defers → cleanups → ffi-string-frees → arena-reset →
  terminator et garde l'idempotence par `current_block_is_terminated` (exit.rs:73,
  81, 109). C'est le bon design : aucun chemin de sortie ne peut sauter les cleanups.

- **`break` / `continue` bornés à la frame de la boucle.** `break_continue.rs` flush
  finallies / defers / ffi-strings / cleanups *au-dessus* du snapshot de profondeur
  de la boucle, avec garde de terminaison intermédiaire (lignes 33, 60). Le commentaire
  de module explique précisément le leak évité. Sain.

- **`if_stmt.rs`** : diamant 2-ou-3 blocs, `merge_bb` jamais partagé, `unreachable`
  inséré seulement si le merge est sans usage. Raisonnement de dominance correct.

---

## Findings

### Finding 1 — `flush_pending_defers` ne garde pas la terminaison entre deux defers : un `defer return;` / `defer { … return … }` injecte de l'IR après un terminator

**Sévérité : S2** (IR malformée sur un cas-source légal ; rejetée à `module.verify()`
mais le contrat « sema décide, codegen transcrit » est rompu, et selon le niveau d'opt
le `verify` n'est pas toujours sur le chemin).

**Le fait.**
La boucle de flush ne re-teste jamais l'état de terminaison du bloc courant entre deux
itérations (`ctx/cleanup_chain.rs:109-131`) :

```rust
pub(in crate::hir_codegen) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
    loop {
        let Some(stmt) = self
            .state.scopes.defer_stack.last_mut()
            .and_then(|frame| frame.pop())
        else { return Ok(()); };
        if let Err(e) = crate::hir_codegen::dispatch_stmt::lower(self, &stmt) {
            …restore…
            return Err(e);
        }
    }                       // ← aucun `if self.current_block_is_terminated() { … }`
}
```

Or `dispatch_stmt::lower` (`dispatcher.rs:45`) **n'a aucune garde de terminaison** —
seule `lower_block` (`dispatcher.rs:28`) en a une. Un corps deferré qui termine le
bloc (`defer return;`, `defer { cleanup(); return; }`, `defer break;` à l'intérieur
d'une boucle) est parfaitement parseable : `parse_defer` accepte n'importe quel
statement via `parse_statement()` (`axle_parser/src/statements/jumps.rs:31-39`), et
aucune passe sema du périmètre ne le rejette (`hir_checks/unsupported_features.rs`
ne filtre pas le corps de `Defer`). Donc :

1. `defer A; defer B;` → `defer_stack = [B, A]` (push dans l'ordre source).
2. `emit_function_exit` appelle `flush_pending_defers` (`exit.rs:87`).
3. Itération 1 : `pop()` → `B`. Si `B` est `return;`, il lower via
   `lower_return → emit_function_exit → emit_valued_terminator`, qui pose un
   `ret` / `br` : **le bloc courant est maintenant terminé**.
4. Itération 2 : `pop()` → `A`. La boucle ne teste pas la terminaison, appelle
   `dispatch_stmt::lower(self, &A)` qui émet ses instructions **après** le terminator
   du bloc → « Terminator found in the middle of a basic block ».

Comparer avec les deux helpers voisins qui, eux, gardent correctement :
`emit_finallies_above_depth` teste `current_block_is_terminated()` à chaque tour
(`cleanup_chain.rs:245`) ; `lower_body` teste après chaque statement
(`emit_body.rs:184`) ; `lower_block` aussi (`dispatcher.rs:28`). `flush_pending_defers`
et `flush_pending_defers_above_depth` sont les **seules** boucles de lowering de
statements du chemin de sortie qui omettent cette garde.

Noter que `emit_function_exit` re-teste la terminaison *après* `flush_pending_defers`
(`exit.rs:109`) — ce qui prouve que les auteurs savent qu'un defer peut terminer le
bloc — mais le test arrive *trop tard* : il protège le terminator final de
`emit_function_exit`, pas les defers restants à l'intérieur de la boucle de flush.

**Pourquoi c'est un risque / un bug.**
- IR invalide pour une entrée source légale : le contrat est qu'un programme accepté
  par sema produit de l'IR valide. `defer return;` casse ce contrat.
- La détection ne se fait qu'à `module.verify()`, qui n'est pas systématiquement sur
  le chemin de tous les niveaux d'optimisation / d'émission ; sans lui, on émet un
  `.o` corrompu.
- C'est exactement le motif « statement avalé / pile non gardée » recherché : ici, ce
  n'est pas un statement *avalé* mais l'inverse — des statements **émis dans le vide**
  après terminaison.

**Correction / durcissement proposé (iso-sémantique).**
Ajouter la garde de terminaison en tête de chaque itération, symétrique à
`emit_finallies_above_depth`. Sur un programme valide sans `defer return;`, le test
est toujours faux et le comportement est inchangé :

```rust
pub(in crate::hir_codegen) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
    loop {
        // Un corps deferré qui termine le bloc (`defer return;`) supersede
        // les defers restants : ne rien émettre dans un bloc déjà scellé.
        if self.current_block_is_terminated() {
            return Ok(());
        }
        let Some(stmt) = self
            .state.scopes.defer_stack.last_mut()
            .and_then(|frame| frame.pop())
        else { return Ok(()); };
        if let Err(e) = crate::hir_codegen::dispatch_stmt::lower(self, &stmt) {
            if let Some(frame) = self.state.scopes.defer_stack.last_mut() {
                frame.push(stmt);
            }
            return Err(e);
        }
    }
}
```

Appliquer la même garde dans `flush_pending_defers_above_depth`
(`cleanup_chain.rs:144`). *Note de sémantique* : un `defer` qui termine le bloc
empêche l'exécution des defers source-antérieurs — c'est la sémantique « finally qui
sort abruptement supersede le transfert en cours » déjà documentée pour les finallies
(`cleanup_chain.rs:228-234`), donc cohérente avec le reste du compilateur, pas une
nouvelle décision. (Si la sémantique voulue était au contraire « tous les defers
s'exécutent quoi qu'il arrive », alors le vrai correctif serait en amont — sema
devrait rejeter un terminator dans un corps de `defer` ; à arbitrer par `@tests` /
`@architect`. Dans les deux cas l'état actuel — IR malformée — est faux.)

---

### Finding 2 — Le bras `ForOf` du dispatcher contient un `match &iterable.ty { … _ => Err }` : un futur variant de `HirType` sera silencieusement routé en « unsupported »

**Sévérité : S3** (dette / garde-fou affaibli ; pas de bug aujourd'hui).

**Le fait.**
Le bras `ForOf` ne se contente pas de router : il prend une décision de forme en
matchant sur le **type** de l'itérable, avec un bras `_` masquant
(`dispatcher.rs:86-105`) :

```rust
} => match &iterable.ty {
    axle_hir::HirType::Range(elem_ty) => { … loops::for_of_range(…) }
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
},
```

C'est cohérent fonctionnellement (seul `Range` est supporté aujourd'hui), mais le `_`
signifie que si `HirType` gagne un jour un variant itérable (p. ex. un `Array` ou un
`Iterator` une fois le protocole d'itération implémenté), il sera **silencieusement**
classé « unsupported » au lieu de casser la compilation pour forcer le traitement —
l'inverse de l'esprit CONV-003 (« adding a variant must break codegen until it is
handled »). Le `match &iterable.ty` n'est pas un `match &x.kind` sur `HirStmtKind`,
donc le watchdog `check_no_kind_match_outside_dispatcher.sh` ne le couvre pas, mais le
principe d'exhaustivité de la constitution s'y applique par analogie.

**Pourquoi c'est un risque.**
Un trou d'exhaustivité différé : le jour où un nouveau type itérable est ajouté, le
compilateur le rejettera en silence comme « for over non-range » au lieu de signaler
au développeur qu'un bras de lowering manque. Pour un compilateur, un échec bruyant à
la compilation vaut mieux qu'un rejet runtime trompeur.

**Correction / durcissement proposé (iso-sémantique).**
Énumérer explicitement les variants de `HirType` actuellement non supportés au lieu du
`_`, OU au minimum déplacer la décision « cet itérable est-il un Range » vers une passe
sema qui stampe un champ sur le `HirForOfStmt` (la voie pure CONV-001 : sema décide,
codegen lit). À court terme, iso-sémantique :

```rust
} => match &iterable.ty {
    axle_hir::HirType::Range(elem_ty) => { … }
    // Énumération exhaustive : un nouveau type itérable casse ici et force
    // l'ajout de son bras de lowering plutôt qu'un rejet runtime trompeur.
    HirType::I8 | HirType::I16 | … | HirType::User(_) | … => {
        Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE))
    }
},
```

(Le `match &iterable.ty` complet est verbeux mais c'est précisément le garde-fou voulu ;
si l'enum `HirType` est trop large, la solution propre est de stamper en sema.)

---

### Finding 3 — `drop_enum.rs` : `disc as u64` peut perdre/mal-représenter un discriminant signé dans la `const_int` du switch

**Sévérité : S3** (latent ; aucun cas connu de discriminant négatif d'enum
aujourd'hui, mais aucune garde n'empêche d'en construire un).

**Le fait.**
`drop_enum.rs:107` construit la valeur de case du `switch` :

```rust
cases.push((tag_ty.const_int(*disc as u64, false), case_bb));
```

`disc` est un `i64` (cf. `OwningVariant = (i64, …)`, `drop_enum.rs:23` ; alimenté par
`v.discriminant`, `drop_enum.rs:142`). Le tag chargé (`drop_enum.rs:62`) est de type
`tag_ty` (la largeur réelle du tag, p. ex. `i8`/`i32`). Le cast `*disc as u64` avec
`sign_extend = false` suppose que le discriminant tient non-signé dans la largeur du
tag. Un discriminant négatif (ou supérieur à la largeur) produirait une valeur de case
qui ne correspond jamais au tag réellement stocké → le case de teardown n'est jamais
pris → **fuite** des champs `string` de ce variant (pas un crash, mais un leak mémoire,
priorité du périmètre).

**Pourquoi c'est un risque.**
La sûreté du teardown (libérer les `string` du variant actif) dépend silencieusement de
l'hypothèse « discriminant ∈ [0, 2^width) ». Rien dans `drop_enum.rs` ne la vérifie ;
l'invariant vit ailleurs (assignation des discriminants en sema) et peut dériver
(CONV-001 : un fait supposé non vérifié au point d'usage).

**Correction / durcissement proposé (iso-sémantique).**
Sur le code valide actuel (discriminants ≥ 0 et dans la largeur), `const_int` produit
déjà la bonne valeur — donc tronquer/étendre correctement est iso-sémantique. Aligner
l'extension de signe du `const_int` sur la signedness réelle du tag, ou — mieux —
documenter et asserter l'invariant à un seul endroit. A minima, ajouter un commentaire
`// invariant: discriminant non-signé dans la largeur du tag (stampé par sema …)` au
point d'usage pour que le lien soit traçable. Idéalement, la valeur de case devrait
être construite via un helper partagé avec le `match`-expr sur enum (qui fait
nécessairement le même cast `disc → const_int` ailleurs) pour garantir une seule
convention de signedness.

---

### Finding 4 — Signatures `lower_variable_decl(local_id: u32, …)` et `lower_drop_enum_payload(local_idx: u32, …)` : ID dénudé en u32 au lieu du newtype (CONV-016)

**Sévérité : S3** (convention ; le `.0` est dé-wrappé au call-site puis re-wrappé dans
le corps, ce qui annule la protection du newtype sur la traversée).

**Le fait.**
Le dispatcher dé-wrappe le newtype au call-site :

- `dispatcher.rs:56` : `var_decl::lower_variable_decl(cg, v.local.0, &v.name, …)`
- `dispatcher.rs:127` : `drop_enum::lower_drop_enum_payload(cg, local.0, *enum_ty)`

et les signatures reçoivent un `u32` nu (`var_decl.rs:15` `local_id: u32`,
`drop_enum.rs:27` `local_idx: u32`), qui est **re-wrappé** immédiatement dans le corps
(`var_decl.rs:33` `axle_hir::LocalId::new(local_id)`, ligne 46/48/etc. ; `drop_enum.rs:39`
`LocalId(local_idx)`). La constitution exige que les IDs restent des newtypes dans les
signatures, le `.0` n'étant dé-wrappé « qu'au dernier moment » (CONV-016, l'exemple
`string_literal::lower(cg, id.0)` cité y est l'exception extrême du tout-dernier appel
LLVM, pas une fonction de lowering interne qui re-wrappe aussitôt).

**Pourquoi c'est un risque.**
Sur cette traversée dispatcher → lowerer, un `LocalId` et n'importe quel autre `u32`
sont interchangeables pour le compilateur Rust ; une inversion d'argument (échanger
`local_id` avec un autre `u32` futur) ne serait pas détectée. Le test
`sparse_local_ids_resolve_to_correct_binding` (`tests.rs:136`) prouve d'ailleurs que la
correspondance `LocalId → HirLocal` est délicate (ids sparses) — raison de plus pour ne
pas la transporter en `u32` nu.

**Correction / durcissement proposé (iso-sémantique).**
Changer les deux signatures pour prendre `local: axle_hir::LocalId` et supprimer les
re-wrap internes ; les call-sites passent `v.local` / `*local` directement. Pur
refactor de type, aucun changement d'IR.

---

### Finding 5 — `cleanup.rs` / `drop_enum.rs` : `expect_pointer("string_free")` etc. utilisent des littéraux de contexte ad hoc (légère dispersion de strings)

**Sévérité : S4** (info ; n'est pas un message-diagnostic utilisateur, mais un label de
contexte interne dupliqué).

**Le fait.**
`cleanup.rs:23` `v.expect_pointer("string_free")`, ligne 42 `expect_pointer("mutex_destroy")`,
ligne 62 `expect_pointer("stack_dtor")` ; `cleanup_chain.rs:93,191`
`expect_pointer("ffi_string_free")`. Ces chaînes nourrissent un message d'erreur interne
(via `BasicValueExt::expect_pointer`). Elles ne tombent pas sous CONV-008 (ce ne sont
pas des messages utilisateurs multi-lignes) mais ce sont des littéraux de contexte
répétés à la main, alors que `axle_codegen::error::msg` et `labels` centralisent ce
genre d'étiquettes ailleurs.

**Pourquoi c'est un risque.**
Faible : dérive possible si le même contexte est réutilisé avec une orthographe
différente, et incohérence avec la centralisation pratiquée pour les labels LLVM
(`crate::labels::*`) juste à côté dans les mêmes fonctions.

**Correction / durcissement proposé (iso-sémantique).**
Optionnel : exposer ces contextes comme `const` dans `error::msg` (p. ex.
`msg::CTX_STRING_FREE`) ou les laisser tels quels si la convention de l'équipe tolère
les littéraux de contexte de `expect_pointer`. Aucune urgence — purement cosmétique.

---

### Finding 6 — Couverture de tests : le bras `Defer` (cœur du périmètre) et les chemins d'erreur du dispatcher ne sont pas testés unitairement (CONV-033)

**Sévérité : S3** (lacune de tests sur le code le plus à risque du périmètre).

**Le fait.**
`tests.rs` couvre `If`/`else` (ligne 38), `while`+`break` (65), `ForOf` non-range
rejeté (88), ids sparses (136), `do-while`+`continue` (193). **Aucun** test ne couvre :

- `Defer` : ni le push sur la frame, ni le flush LIFO à la sortie, ni — surtout — le
  cas du Finding 1 (`defer return;` doit soit produire de l'IR valide, soit être rejeté
  proprement). C'est le sujet annoncé du périmètre et il n'a pas de test.
- `DEFER_WITHOUT_FRAME` : le chemin `internal_err` de `dispatcher.rs:156` n'est pas
  exercé (difficile à atteindre par construction, mais c'est justement le garde-fou).
- `TRY_RESOURCES_LEAKED_PAST_SEMA`, `NESTED_TYPE_LEAKED_PAST_SEMA`,
  `HIR_STMT_ERROR_REACHED_CODEGEN` : les trois bras `internal_err` du dispatcher
  (`dispatcher.rs:144,176,179`) n'ont aucun test « si ça remonte jusqu'au codegen, on
  échoue bruyamment ».
- `DropEnumPayload` : le seul lowering non trivial (switch + free de champs string) du
  périmètre n'a pas de test ciblé.

CONV-033 exige happy-path **et** au moins un cas d'erreur par unité testée.

**Pourquoi c'est un risque.**
Le bug du Finding 1 serait passé inaperçu précisément parce qu'aucun test n'exerce un
defer en présence d'un terminator. Les bras `internal_err` qui protègent contre une
dérive sema↔codegen ne sont pas verrouillés par un test : une refactorisation pourrait
les transformer en `Ok(())` silencieux sans rien casser de rouge.

**Correction / durcissement proposé (iso-sémantique — ajout de tests).**
Ajouter dans `tests.rs` :
1. `test_defer_runs_at_function_exit_lifo` — deux defers, vérifier l'ordre LIFO dans
   l'IR émise (et `m.verify()` vert).
2. `test_defer_with_return_produces_valid_ir` — `defer return;` (ou `defer { return; }`) :
   doit compiler et `verify`er (révèle le Finding 1 tel quel ; deviendra vert après
   correctif).
3. `test_drop_enum_payload_frees_string_variant` — enum avec un variant `string`,
   vérifier l'émission du `switch` + `axle_string_free`.
4. Tests des trois bras `internal_err` du dispatcher en injectant les variants
   `TryResources` / `NestedItem::Type` / `Error` directement dans un `HirProgram` et en
   asseyant `expect_err(... CodegenError::Internal ...)`.

---

## Tableau de synthèse priorisé

| # | Sévérité | Fichier:ligne | Problème | Correctif iso-sémantique |
|---|----------|---------------|----------|--------------------------|
| 1 | **S2** | `ctx/cleanup_chain.rs:109-131` (+ `:144-168`) | `flush_pending_defers` ne garde pas la terminaison entre defers → `defer return;` émet de l'IR après un terminator | Ajouter `if current_block_is_terminated() { return Ok(()) }` en tête de boucle (symétrique aux finallies) |
| 2 | S3 | `dispatcher.rs:86-105` | `match &iterable.ty { … _ => Err }` masque un futur type itérable (anti-CONV-003) | Énumérer les variants `HirType` non supportés, ou stamper la décision en sema |
| 3 | S3 | `drop_enum.rs:107` | `disc as u64`, `sign_extend=false` suppose un discriminant non-signé dans la largeur du tag → leak si violé | Aligner la signedness du `const_int` sur le tag ; helper partagé + invariant documenté |
| 4 | S3 | `var_decl.rs:15`, `drop_enum.rs:27` (call-sites `dispatcher.rs:56,127`) | ID transporté en `u32` nu puis re-wrappé (anti-CONV-016) | Signatures en `LocalId` ; passer `v.local` / `*local` directement |
| 5 | S4 | `cleanup.rs:23,42,62`, `cleanup_chain.rs:93,191` | littéraux de contexte `expect_pointer("…")` dispersés | Centraliser dans `error::msg` (optionnel) |
| 6 | S3 | `tests.rs` | aucun test sur `Defer`, `DropEnumPayload`, ni les bras `internal_err` (CONV-033) | Ajouter 4 tests (LIFO, defer+return, drop-enum-string, leak-markers) |

**Conclusion.** Le dispatcher de statements est exhaustif et bien construit ; la garde
de frame defer absente est correcte. Le seul risque réel est le **Finding 1** : la
boucle de flush des defers est la seule boucle de lowering du chemin de sortie qui omet
la garde de terminaison universelle, ce qui produit de l'IR malformée pour un
`defer return;` source-légal. Les autres points sont de la dette de convention et des
trous d'exhaustivité différés. À traiter en priorité : Finding 1, puis le test 2 du
Finding 6 pour le verrouiller.
