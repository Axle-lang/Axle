# Audit — `axle_codegen::binary` (émission objet + lld + temp dirs)

**Thématique** : émission de l'objet natif (inkwell `TargetMachine`), pilotage du linker `lld`
en sous-processus (Windows `lld-link.exe` / Unix `cc -fuse-ld=lld`), gestion des répertoires
scratch temporaires, résolution des staticlibs Axle.
**Périmètre** : `crates/axle_codegen/src/binary/{mod.rs,object.rs,linker.rs,lib_lookup.rs}`
(+ contexte d'appel direct dans `compiler/emit.rs`).
**Sévérité dominante** : S3 (le périmètre est SAIN sur l'axe sûreté mémoire ; les findings sont
de la dette de robustesse/diagnostic, plus un manquement SSOT).
**Risque de régression d'une correction** : FAIBLE. Toutes les corrections proposées sont
iso-sémantiques (un message centralisé, un code de sortie ajouté au texte d'erreur, un nettoyage
de fichier de sortie partiel). Aucune ne touche le chemin nominal d'un build qui réussit.

---

## Constat préalable — ce qui est SAIN (à ne pas « corriger »)

Pour éviter une refonte destructrice, je calibre d'abord ce qui est correct et ne doit pas bouger :

- **Sûreté mémoire / pointeurs : RIEN à signaler.** Ce périmètre n'a aucun `unsafe` de
  production, aucun deref, cast de pointeur, GEP, ni alloc/free manuel. Les seuls `unsafe`
  sont des `std::env::set_var` confinés au module `#[cfg(test)]` de `lib_lookup.rs`
  (lignes 136/144/175), correctement annotés `// SAFETY:`. C'est de l'orchestration
  processus/FS pure. La priorité n°1 (« pas de merde mémoire ») est respectée.
- **Le code de sortie du linker n'est PAS ignoré.** `linker.rs:134` teste
  `if !result.status.success()` et propage un `CodegenError`. Le code de sortie est bien gardé
  exactement une fois (contre-pied de la consigne « cherche un code de sortie ignoré » : il ne
  l'est pas — voir F-2 pour le seul détail manquant, la *valeur* du code dans le message).
- **Aucune fuite de répertoire temp.** `TempBuildDir` (object.rs:131-155) est un garde RAII :
  son `Drop` fait `fs::remove_dir_all`, donc même un `?` qui court-circuite
  `compile_module_to_object` ou `link_to_executable` nettoie le scratch. L'alias `ld.lld`
  est déposé *dans* le scratch (linker.rs:263), donc il part avec lui. Pas de fuite de symlink.
- **Le choix linker/extension suit le `target`, pas l'hôte** (object.rs:91-95, linker.rs:111) —
  le cross-compile est honoré, conforme à la doc du module.
- **Messages d'erreur quasi tous centralisés** dans `error::msg::linker::*` (un seul écart, F-1).
- **`create_temp_dir` est anti-collision** (pid + thread id + seq atomique + nonce ns) et son
  `unwrap_or(0)` sur le nonce est légitime (CONV-021 : c'est un `unwrap_or`, pas un `unwrap`).

---

## Findings

### F-1 — Message d'erreur inline non centralisé : « Failed to create target machine » (CONV-008)

**Le fait.** `object.rs:220` construit l'erreur avec un littéral en dur au lieu d'une factory :

```rust
let target_machine = target
    .create_target_machine(/* … */)
    .ok_or_else(|| emit_err("Failed to create target machine"))?;
```

Or une factory au sens *strictement équivalent* existe déjà et est utilisée ailleurs
(`error/msg/linker.rs:12`) :

```rust
pub fn pass_manager_target_machine_failed() -> &'static str {
    "PassManager: failed to create TargetMachine"
}
```

Tous les autres sites de `binary/` passent par une factory (`emit_object_failed`,
`target_lookup_failed`, `linker_spawn_failed`, …). Celui-ci est le seul littéral inline.

**Pourquoi c'est un risque.** CONV-008 : un message dupliqué/inline au site de diagnostic est
un canal de dérive — toute reformulation oblige à chasser les copies, et le grep-gate qui veille
sur la centralisation des messages laisse passer ce site (il n'est pas multi-ligne). Deux phrasés
distincts (« Failed to create target machine » ici vs « PassManager: failed to create
TargetMachine » dans le PassManager) pour la *même* défaillance LLVM donnent à l'utilisateur deux
messages incohérents selon le chemin emprunté.

**Correction iso-sémantique.** Ajouter une factory dédiée dans `error/msg/linker.rs`
(p.ex. `pub fn target_machine_create_failed() -> &'static str { "Failed to create target machine" }`),
conservant le texte exact actuel pour ne rien changer d'observable, et remplacer le site par
`.ok_or_else(|| emit_err(crate::error::msg::target_machine_create_failed()))?`.
Le texte reste identique ⇒ aucun test de message ne casse.

**Sévérité : S3** (convention/SSOT, CONV-008).

**Statut au 2026-07-04 — RÉSOLU.** La factory proposée existe :
`target_machine_create_failed()` (`error/msg/linker.rs:20-22`, texte
inchangé « Failed to create target machine ») et le site l'utilise :
`object.rs:220` `.ok_or_else(|| emit_err(crate::error::msg::target_machine_create_failed()))`.
Plus aucun littéral inline dans `binary/`.

---

### F-2 — Le code de sortie numérique du linker est perdu dans le message d'échec

**Le fait.** `linker.rs:134-137` :

```rust
if !result.status.success() {
    let stderr = String::from_utf8_lossy(&result.stderr);
    return Err(emit_err(crate::error::msg::linker_exit_failed(stderr)));
}
```

`linker_exit_failed` (msg/linker.rs:78) rend `format!("Linker failed: {}", stderr)`. Ni le
code de sortie (`result.status.code()`), ni `result.stdout` ne sont surfacés.

**Pourquoi c'est un risque (latent, diagnostic).** Quand lld plante sans rien écrire sur stderr
(crash interne, SIGSEGV du linker, ou échec où le message part sur stdout), l'utilisateur reçoit
littéralement `Linker failed: ` — chaîne vide, sans le moindre indice ni le code de sortie qui,
lui, dirait au moins « le linker est mort sur signal N » vs « exit 1 attendu ». Le diagnostic
devient inactionnable précisément dans le cas le plus difficile à reproduire.

**Correction iso-sémantique.** Enrichir la factory pour inclure le code de sortie, sans changer
le préfixe stable « Linker failed: » (le contenu de `stderr` reste le corps principal) :

```rust
pub fn linker_exit_failed(
    stderr: impl std::fmt::Display,
    code: Option<i32>,
) -> String {
    match code {
        Some(c) => format!("Linker failed (exit {}): {}", c, stderr),
        None    => format!("Linker failed (terminated by signal): {}", stderr),
    }
}
```

et au site : `linker_exit_failed(stderr, result.status.code())`. Iso-sémantique au sens
comportemental (l'erreur est toujours levée dans exactement les mêmes cas) ; seul le *texte*
gagne en information. À synchroniser avec un éventuel test qui matche le préfixe (le préfixe
« Linker failed » est conservé).

**Sévérité : S3** (qualité de diagnostic / dette).

**Statut au 2026-07-04 — RÉSOLU.** La factory a exactement la forme
proposée : `linker_exit_failed(stderr, code: Option<i32>)`
(`error/msg/linker.rs:91-96` — « Linker failed (exit N): … » /
« Linker failed (terminated by signal): … »), et le site passe
`result.status.code()` (`linker.rs:143-146`).

---

### F-3 — L'exécutable de sortie partiel n'est pas nettoyé sur échec de link

**Le fait.** Le scratch dir est nettoyé par RAII (F-sain ci-dessus), mais le fichier `output`
(l'exécutable final) est écrit *hors* du scratch, directement par lld via `/out:` (linker.rs:199)
ou `-o` (linker.rs:316). Si lld échoue *après* avoir commencé à écrire `output` (link partiel,
ou crash en cours d'écriture), `link_to_executable` retourne `Err` mais laisse un `output`
tronqué/obsolète sur le disque. `module_to_binary_with_*` propage l'erreur sans toucher `output`.

**Pourquoi c'est un risque (latent).** Un script de build qui (à tort) ignore le code retour
d'`axle build` et teste `if [ -x ./prog ]` exécuterait un binaire corrompu d'un build précédent
ou d'un link partiel — comportement faussement « réussi ». Sur un rebuild après échec, lld
écrase normalement le fichier, donc l'impact est borné, mais l'invariant « si le build échoue,
aucun exécutable n'est produit » n'est pas garanti.

**Correction iso-sémantique.** Dans `link_to_executable`, sur la branche d'échec, retirer le
fichier de sortie best-effort avant de retourner l'erreur :

```rust
if !result.status.success() {
    let _ = fs::remove_file(output); // best-effort: pas d'exécutable d'un link raté
    let stderr = String::from_utf8_lossy(&result.stderr);
    return Err(emit_err(crate::error::msg::linker_exit_failed(stderr, result.status.code())));
}
```

Iso-sémantique sur le chemin nominal (un link réussi n'est jamais supprimé) ; renforce seulement
le chemin d'échec. (Le `let _ =` est ici justifié : un best-effort de nettoyage de chemin
d'erreur n'a pas d'erreur exploitable à propager.)

**Sévérité : S3** (robustesse ; renforcement d'invariant).

**Statut au 2026-07-04 — RÉSOLU.** `linker.rs:134-147` : la branche
d'échec fait `let _ = fs::remove_file(output);` avant de retourner
l'erreur, avec le commentaire d'invariant (« a failed build produces no
executable ») et la justification du best-effort.

---

### F-4 — `compile_hir_to_binary` ne crée pas le répertoire parent de `output` (incohérence de chemin)

**Le fait** (contexte d'appel direct, `compiler/emit.rs`). Les chemins `--emit=asm/object`
(`compile_hir_to_target_file`, emit.rs:139) et bitcode (`compile_hir_to_bitcode_file`,
emit.rs:105) appellent tous `ensure_parent_dir(output)` (mkdir -p, factory
`failed_to_create_dir`). Le chemin binaire — `compile_hir_to_binary` (emit.rs:42-77) — **ne le
fait pas** : il passe `output` directement à `module_to_binary_with_*` → lld.

**Pourquoi c'est un risque.** Si l'utilisateur fait `axle build -o dist/app` et que `dist/`
n'existe pas, les chemins object/asm/bitcode créent `dist/` et réussissent, mais le chemin
binaire échoue avec une erreur lld de bas niveau (« cannot open output file dist/app: No such
file or directory ») au lieu du `failed_to_create_dir` typé et lisible. Comportement incohérent
entre modes d'émission, et message moins bon précisément sur le mode le plus courant.

**Correction iso-sémantique.** Appeler `ensure_parent_dir(output)?;` au début de
`compile_hir_to_binary`, comme sur les trois autres chemins, *avant* `verify_runtime_libs_available`
ou juste avant l'appel d'émission. Aligne le comportement : un répertoire parent absent donne le
même diagnostic typé partout. (Création d'un répertoire qui existe déjà = no-op ⇒ aucun build
existant ne change.)

**Sévérité : S3** (cohérence + qualité de diagnostic ; finding hors fichier strict mais dans le
flux direct du périmètre « émission binaire »).

**Statut au 2026-07-04 — RÉSOLU.** `compile_hir_to_binary` appelle
`ensure_parent_dir(output)?` (`compiler/emit.rs:57`), après
`verify_runtime_libs_available` et avant tout codegen, avec un
commentaire citant précisément l'incohérence corrigée. Les quatre modes
d'émission fichier partagent désormais le même diagnostic typé
(`emit.rs:57`, `emit.rs:110`, `emit.rs:144`). Le helper est en outre
couvert par des tests unitaires depuis le 2026-07-04
(`emit.rs`, module `tests` : no-op nom nu, no-op parent `.`, création
d'une chaîne `a/b/` manquante).

---

### F-5 — `locate_windows_linker` résout le chemin puis le jette (recomputation / fragilité PATH)

**Le fait.** `linker.rs:161-166` :

```rust
fn locate_windows_linker() -> Result<&'static str, CodegenError> {
    if find_on_path(&[LINKER_WINDOWS_CMD]).is_some() {
        return Ok(LINKER_WINDOWS_CMD);
    }
    Err(emit_err(crate::error::msg::linker_not_found()))
}
```

`find_on_path` calcule le `PathBuf` complet résolu sur `$PATH`, puis on jette ce résultat
(`.is_some()`) et on retourne le nom nu `"lld-link.exe"`. `Command::new("lld-link.exe")` re-résout
ensuite via PATH. Sur Unix le frère `locate_ld_lld` (linker.rs:278) retourne, lui, le `PathBuf`
résolu — asymétrie.

**Pourquoi c'est un risque (mineur, TOCTOU + recomputation).** (1) On paie deux résolutions PATH
pour le même binaire. (2) Fenêtre TOCTOU : entre la probe et le spawn, le PATH effectif ou
l'entrée pourrait différer (rare, mais l'asymétrie avec le chemin Unix est une dette). (3) Le
type `&'static str` empêche de retourner le chemin réel, donc force la re-résolution.

**Correction iso-sémantique.** Faire retourner `PathBuf` (le chemin déjà résolu par
`find_on_path`), comme `locate_ld_lld`, et `Command::new(bin)` sur ce chemin :

```rust
fn locate_windows_linker() -> Result<PathBuf, CodegenError> {
    find_on_path(&[LINKER_WINDOWS_CMD])
        .ok_or_else(|| emit_err(crate::error::msg::linker_not_found()))
}
```

Le comportement observable est identique quand le binaire est sur PATH (on spawn le même exe) ;
on supprime juste la double résolution et on aligne les deux plateformes.

**Sévérité : S4** (info/dette mineure — micro-optimisation + symétrie).

**Statut au 2026-07-04 — RÉSOLU.** `locate_windows_linker` a exactement
la forme proposée : `-> Result<PathBuf, CodegenError>` retournant le
chemin résolu par `find_on_path` (`linker.rs:171-174`), consommé par
`Command::new(bin)` (`linker.rs:112-113`). Symétrie rétablie avec
`locate_ld_lld` (`linker.rs:286-288`).

---

### F-6 — Lacunes de tests unitaires sur le pilotage du linker

**Le fait.** Les tests présents couvrent : la reconnaissance du nom `ld.lld`
(linker.rs:375), la résolution du CPU hôte + défaut `Generic` (object.rs:281/293), la création
d'un temp dir (object.rs:298), et le suffixe de lib selon le target (lib_lookup.rs:132). C'est
correct mais il manque les **cas d'erreur** centraux du module (CONV-033 exige happy path *et* au
moins un cas d'erreur par unité) :

- Aucun test sur `find_on_path` (le `which` maison) — ni un cas où le candidat existe, ni un cas
  PATH absent/vide retournant `None`. C'est la brique de décision linker, non couverte.
- Aucun test que `append_windows_user_libs` / `append_unix_user_libs` produisent bien
  `/DEFAULTLIB:Foo.lib` vs `/DEFAULTLIB:Foo.lib` (déjà suffixé) et `-lFoo` / `-LPath` — la logique
  conditionnelle `ends_with(".lib")` (linker.rs:176) n'est pas testée.
- `ensure_unversioned_lld_alias` : pas de test que le cas « nom déjà `ld.lld` » retourne
  `Ok(None)` (branche linker.rs:260-262).

**Pourquoi c'est un risque.** Ces unités encodent des décisions de plateforme silencieuses ; une
régression (p.ex. inverser la condition `ends_with(".lib")`, ou casser le filtrage PATH) ne serait
attrapée par aucun test unitaire — seulement par un build e2e sur la bonne plateforme.

**Correction iso-sémantique.** Ajouter des tests purs (sans spawn) :
`test_append_windows_user_libs_suffixes_bare_name`,
`test_append_windows_user_libs_passes_dotlib_verbatim`,
`test_append_unix_user_libs_emits_dash_l_and_dash_capital_l`,
`test_find_on_path_returns_none_when_path_empty`,
`test_ensure_unversioned_alias_noop_when_already_ld_lld`. `append_*` prennent un `&mut Command` —
le tester sans introspection d'arguments est limité par l'API `std::process::Command` (pas de
getter d'args portable) ; un découplage léger (faire construire un `Vec<String>` par une fonction
pure, puis `cmd.args(...)`) rendrait ces fonctions testables ET resterait iso-sémantique. À
arbitrer : utile mais c'est un refactor structurel, pas une simple addition.

**Sévérité : S3** (dette de tests, CONV-033).

**Statut au 2026-07-04 — RÉSOLU (résiduel non actionnable).** Trois des
quatre tests demandés sont landés dans `linker.rs` :
- `find_on_path_returns_none_for_absent_candidate` (linker.rs:405) —
  la branche d'erreur `linker_not_found` / `ld_lld_not_found`.
- `append_windows_user_libs_suffixes_bare_name_only` (linker.rs:420) —
  suffixe `.lib` sur nom nu, verbatim sur `.lib`, `/LIBPATH:`.
- `append_unix_user_libs_emits_dash_l_and_dash_capital_l`
  (linker.rs:444) — `-l` / `-L`.

Le découplage structurel envisagé (`Vec<String>` + `cmd.args`) s'est
avéré inutile : les tests introspectent le rendu `Debug` du `Command`,
ce qui verrouille la logique sans refactor. Résiduel : le test direct du
no-op `ensure_unversioned_lld_alias` (branche « déjà `ld.lld` ») n'est
pas portable — la fonction appelle `locate_ld_lld()` avant la branche,
donc exige un `ld.lld` réel sur PATH (flaky sur Windows/CI). La logique
de décision (comparaison de `file_name`) est verrouillée par
`unversioned_ld_lld_is_recognised_by_filename` (linker.rs:384).

---

### F-7 — `linker.rs` flirte avec le plafond de taille de fichier (CONV-017)

**Le fait.** `linker.rs` fait ~392 lignes au total ; en retirant le module de test
(linker.rs:371-391, ~21 lignes) on reste sous le plafond de 450 lignes de prod — donc **conforme**.
Je le signale uniquement comme point de vigilance : le fichier porte deux responsabilités bien
distinctes (le linker Windows MSVC-shape et le linker Unix cc-driver, séparées par les bandeaux
`── Windows ──` / `── Unix ──`) plus l'utilitaire `find_on_path`. Toute addition future
(p.ex. F-2/F-3) le rapprochera du plafond.

**Pourquoi ce n'est PAS un finding actionnable maintenant.** Le fichier est sous le cap et le
watchdog `check_file_lengths.sh` passe. Un split prématuré violerait l'esprit « pas de feature,
consolidation » sans bénéfice immédiat.

**Correction (préventive, à NE faire que si une addition franchit le cap).** Si besoin plus tard,
scinder par taxonomie : `linker/windows.rs` (configure_windows_linker + append_windows_user_libs +
locate_windows_linker + consts `LINKER_LIB_*`), `linker/unix.rs` (configure_unix_linker +
append_unix_user_libs + pick_cc_driver + alias `ld.lld`), `linker/mod.rs`
(`link_to_executable` + `LinkInputs` + `LinkConfig` + `find_on_path`).

**Sévérité : S4** (info — vigilance, rien à faire dans l'immédiat).

**Statut au 2026-07-04 — TOUJOURS CONFORME (vigilance maintenue).**
`linker.rs` fait ~461 lignes totales, dont ~83 de module `#[cfg(test)]`
(linker.rs:379-461) → ~378 lignes de production, sous le cap 450
(CONV-017). Les additions F-2/F-3/F-5/F-6 ont été absorbées sans
franchir le plafond. Le plan de split par taxonomie ci-dessus reste le
bon si une future addition le franchit.

---

## Tableau de synthèse priorisé

| #   | Finding                                                                 | Fichier:ligne                       | Sévérité | Action |
|-----|------------------------------------------------------------------------|-------------------------------------|----------|--------|
| F-1 | Message inline « Failed to create target machine » non centralisé      | `object.rs:220`                     | S3       | Factory `error::msg::linker` (CONV-008) |
| F-2 | Code de sortie lld absent du message d'échec (`Linker failed: ` vide)  | `linker.rs:134-137` / `msg/linker.rs:78` | S3  | Inclure `result.status.code()` dans la factory |
| F-3 | Exécutable de sortie partiel non nettoyé sur échec de link             | `linker.rs:134-137`                 | S3       | `let _ = fs::remove_file(output)` sur la branche d'échec |
| F-4 | `compile_hir_to_binary` ne fait pas `ensure_parent_dir` (incohérence)  | `compiler/emit.rs:42-77`            | S3       | Ajouter `ensure_parent_dir(output)?` comme les 3 autres chemins |
| F-5 | `locate_windows_linker` résout puis jette le chemin (recompute/TOCTOU) | `linker.rs:161-166`                 | S4       | Retourner le `PathBuf` résolu, comme `locate_ld_lld` |
| F-6 | Cas d'erreur non testés (`find_on_path`, append_*_user_libs, alias)    | `linker.rs` (tests)                 | S3       | Tests purs + léger découplage testable des `append_*` |
| F-7 | `linker.rs` proche du cap 450 lignes (encore conforme)                 | `linker.rs` (~392 l.)               | S4       | Vigilance ; split par taxonomie si une addition franchit le cap |

**Verdict global.** Périmètre robuste et bien factorisé. **Zéro problème de sûreté mémoire**
(orchestration FS/process pure). **Le code de sortie du linker EST gardé** (la consigne supposant
le contraire ne se vérifie pas), **aucune fuite de temp dir** (RAII correct), messages quasi tous
centralisés. Les sept findings sont de la dette/robustesse/diagnostic, tous corrigeables de façon
strictement iso-sémantique. Aucune correction proposée ne modifie le comportement d'un build qui
réussit.

---

## Re-vérification du 2026-07-04 (HEAD `ad2658d1`)

F-1 à F-6 sont **RÉSOLUS** sur HEAD (preuves fichier:ligne dans les
encarts « Statut au 2026-07-04 » de chaque finding) ; F-7 reste un point
de vigilance conforme (~378 lignes prod, sous le cap). Seul résiduel non
actionnable : le test direct du no-op `ensure_unversioned_lld_alias`
(F-6), non portable car dépendant d'un `ld.lld` réel sur PATH — la
logique de décision est verrouillée par le test de filename existant.
