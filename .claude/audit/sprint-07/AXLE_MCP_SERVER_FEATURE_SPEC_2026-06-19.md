# Axle MCP Server — Spécification de features & commandes

> **Statut** : SPEC — à implémenter.
> **Public cible** : Claude Code (agent d'implémentation).
> **Date** : 19 juin 2026.
> **But** : doter un agent IA d'un **plan de travail autonome** sur le compilateur Axle, en déplaçant le maximum de workflow vers des outils déterministes, économes en tokens, et sûrs à enchaîner sans validation humaine permanente.

---

# Partie 0 — Pourquoi ce serveur existe

## 0.1 Le problème qu'on résout

Un agent qui travaille « à la main » sur Axle aujourd'hui :

1. **brûle des tokens** à lire des fichiers entiers, à `grep` à l'aveugle, à re-dumper du HIR/LLVM brut ;
2. **se fait piéger** par des erreurs qui ne sont pas les siennes : un compilateur qui ne build pas, une stdlib stale, une mauvaise version de LLVM, une surprise Rust (borrow checker, monomorphisation) ;
3. **boucle** : il re-tente la même action ratée parce qu'il ne sait pas qu'il l'a déjà tentée à l'identique ;
4. **dépend de l'humain** pour valider chaque action (auto-accept H24), ce qui casse l'enchaînement ;
5. **perd le fil** : pas de roadmap codifiée, pas de changelog tenu, pas de mémoire de session.

## 0.2 Le principe directeur

> **Chaque commande doit rendre un verdict d'abord, des données ensuite — et coûter moins de tokens que la procédure manuelle équivalente.**

Le serveur n'est pas un wrapper de CLI. C'est une **couche de distillation** : il transforme « lis 10 fichiers et déduis » en « pose une question, reçois un verdict + le strict nécessaire ». Quand l'agent a besoin du détail, il le demande explicitement via `depth`/`select`/`budget`.

## 0.3 Non-buts

- Ce n'est **pas** un LSP générique (on **proxifie** `axle_lsp` quand utile, on ne le réimplémente pas).
- Ce n'est **pas** un orchestrateur de CI (il **appelle** les watchdogs, il ne les remplace pas).
- Il ne **devine** jamais l'état du compilateur : il le **mesure** (cf. famille `health`).

---

# Partie 1 — Axiomes de conception

Ces six axiomes gouvernent **chaque** commande. Une commande qui les viole est un bug de spec.

### A1 — Économie de tokens (verdict-first)
Toute réponse expose un `verdict` (1 mot) + un `summary` (≤ ~40 mots) **lisibles sans ouvrir `data`**. `data` n'est peuplé que si l'appel l'a demandé (`format:"full"` ou `select:[…]`). Objectif : l'agent décide de la suite **sans** parser une charge lourde.

### A2 — Déterminisme & empreinte
Même entrée ⇒ même `fingerprint` (hash stable de l'input normalisé + version compilateur). Permet à l'agent (et au garde-fou `flow.guard`) de **détecter une répétition** et donc d'éviter les boucles.

### A3 — Honnêteté de la toolchain (anti-scam)
Avant d'imputer une erreur au code Axle de l'agent, le serveur sait dire si **le compilateur lui-même** est cassé, si la **stdlib est stale**, si la **toolchain est mauvaise**. Une erreur de domaine (`code Axle faux`) et une erreur d'environnement (`compilateur cassé`) ne se confondent **jamais** dans le retour (cf. §2.5).

### A4 — Sûreté de boucle (bounded by construction)
Tout outil exécutant du code ou du build est **borné** : timeout dur, taille de sortie maximale, pas de réseau dans le bac à sable. Aucune commande ne peut tourner indéfiniment. Les commandes mutantes sont **idempotentes** ou **réversibles**.

### A5 — Autonomie sous confiance (trusted)
Le serveur est *trusté* : l'agent peut enchaîner sans validation humaine. En contrepartie, **toute mutation est traçable et réversible** (`dry_run`, backups horodatés, `diff` de prévisualisation). Les outils sont étiquetés `read` (toujours sûrs) ou `mutate` (réversibles).

### A6 — Propriété du workflow
Le serveur possède les **artefacts de pilotage** : roadmap, changelog, specs Claude, mémoire de session. L'agent planifie, exécute, enregistre **via le serveur**, sans dépendre d'un humain pour tenir ces fichiers à jour.

---

# Partie 2 — Conventions transverses (protocole)

## 2.1 Nommage

`namespace.verbe` en `snake_case`. Familles : `health`, `sandbox`, `compile`, `ir`, `search`, `api`, `docs`, `roadmap`, `changelog`, `flow`, `test`.

## 2.2 Enveloppe de réponse universelle

**Toute** commande retourne ce JSON (champs absents = `null`/omis) :

```jsonc
{
  "schema": "axle.mcp/v1",
  "tool": "ir.hir",
  "ok": true,                 // le TOOL a pu s'exécuter (≠ verdict métier)
  "verdict": "pass",          // mot-clé métier : pass|fail|stale|broken|empty|partial|exists|created|updated|deleted|noop|blocked
  "summary": "HIR de `foo` : 3 locals, 1 HeapAlloc promu en StackAlloc.",
  "data": { /* … */ },        // peuplé seulement si demandé (format/select)
  "diagnostics": [ /* … */ ], // si pertinent (compile/check)
  "truncated": false,         // true si la sortie a été coupée par le budget
  "fingerprint": "sha1:9af…", // A2 : stable pour (input normalisé + compiler_version)
  "cost": { "tokens_out_est": 120, "ms": 340, "cached": true },
  "next": [                   // A6 : chaînage suggéré (jamais auto-exécuté)
    { "tool": "ir.facts", "args": {"fn":"foo"}, "why": "vérifier escape" }
  ],
  "trace_id": "01J…"
}
```

**Règle d'or A1** : `verdict` + `summary` suffisent à décider. `data` est optionnel et borné.

## 2.3 Paramètres communs (lecture)

Tout outil `read` accepte :

| Param | Type | Défaut | Effet |
|-------|------|--------|-------|
| `format` | `"summary" \| "full"` | `"summary"` | `summary` ne renvoie pas `data` (ou un extrait) ; `full` renvoie tout, sous budget |
| `select` | `string[]` | `null` | projection de champs (`["functions.name","functions.facts.purity"]`) — A1 |
| `budget_tokens` | `int` | `1500` | plafond estimé de la sortie ; au-delà → `truncated:true` + curseur |
| `cursor` | `string` | `null` | pagination déterministe (curseur opaque, pas d'offset) |
| `depth` | `int` | `0` | profondeur de résolution des références (cf. `docs.read`, `ir.hir_query`) |

## 2.4 Paramètres communs (mutation)

Tout outil `mutate` accepte :

| Param | Type | Défaut | Effet |
|-------|------|--------|-------|
| `dry_run` | `bool` | `false` | calcule et renvoie le `diff` sans écrire (A5) |
| `expect_fingerprint` | `string` | `null` | écriture conditionnelle : refuse si l'état actuel ≠ fingerprint attendu (anti-écrasement concurrent) |
| `reason` | `string` | requis | justification courte, journalisée (audit) |

Toute mutation crée un **backup horodaté** sous `.axle-mcp/backups/<ts>/<path>` et renvoie `data.backup_ref` (réversible via `flow.checkpoint restore`).

## 2.5 Modèle d'erreur à TROIS niveaux (axiome A3, cœur anti-scam)

Le retour distingue **toujours** la nature de l'échec :

```jsonc
"error": {
  "class": "TOOLCHAIN" | "DOMAIN" | "TOOL",
  "code": "E_LLVM_MISSING" | "E_AXLE_E0507" | "E_BAD_ARGS",
  "blame": "environment" | "user_code" | "mcp",
  "message": "…",
  "actionable": "…",          // que faire (ex. « lance health.doctor », « corrige le borrow »)
  "retryable": false          // re-tenter à l'identique a-t-il un sens ?
}
```

- **`TOOLCHAIN`** (`blame:environment`) : compilateur ne build pas, LLVM absent, stdlib stale. ⇒ l'agent **ne doit pas** corriger son code Axle ; il doit réparer/reconstruire l'environnement. `retryable:false` tant que l'env n'a pas changé.
- **`DOMAIN`** (`blame:user_code`) : le code Axle/Rust soumis est fautif (E0507, mismatch de type…). ⇒ l'agent corrige le code.
- **`TOOL`** (`blame:mcp`) : mauvais arguments, ressource introuvable. ⇒ l'agent corrige l'appel.

> **C'est ce qui empêche « de se faire scam »** : un échec de compilation `TOOLCHAIN` ne sera jamais présenté comme « ton code est faux ». L'agent ne perdra pas 20 tours à débuguer du code juste alors que c'est `cargo` qui ne build pas.

## 2.6 Anti-boucle (axiome A4)

Trois mécanismes cumulés :

1. **Bornes dures** : `compile`/`run`/`test` ont `timeout_ms` (défaut 30 000) et `max_output_bytes` (défaut 256 KiB). Dépassement ⇒ `verdict:"blocked"`, jamais un hang.
2. **Empreinte de répétition** : `flow.guard` (cf. famille J) garde un anneau des N derniers `(tool, fingerprint)`. Un même `(tool, fingerprint)` réémis ≥ `k` fois (défaut 3) ⇒ le serveur répond `verdict:"blocked"` + `error.class:"TOOL"` + `actionable:"tu répètes une action identique sans changement d'état ; change d'approche ou escalade"`.
3. **Idempotence des mutations** : `roadmap.add` d'une entrée existante ⇒ `verdict:"noop"`, pas un doublon.

## 2.7 Cache adressé par contenu

`compile`/`ir.*`/`test` sont mis en cache par `key = hash(source_normalisé + opts + compiler_version)`. `cost.cached:true` le signale. Le cache est **invalidé automatiquement** quand `compiler_version` change (donc après un rebuild du compilateur). ⇒ pas de résultat périmé silencieux.

## 2.8 Bac à sable

Toute exécution se fait dans `./tmp/axle-mcp/<session>/` : pas de réseau, FS en lecture seule hors de ce dossier, timeout, quota mémoire. Les binaires produits y restent et sont nettoyés par `sandbox.clean`.

---

# Partie 3 — Le pré-requis côté compilateur : `--format=json`

Pour que le serveur reste **fin** (un adaptateur, pas un parser de texte humain), le compilateur Axle doit gagner une sortie machine. **À implémenter en premier, c'est la fondation.**

- `axle <cmd> --format=json` : diagnostics, emit, et statuts en JSON stable, versionné (`"contract":"axle-json/v1"`).
- Le contrat JSON est **possédé par le compilateur** (pas par le MCP), pour que l'évolution du HIR ne casse pas le MCP par couplage.
- Bénéfice secondaire : la CI consomme le même JSON.

Schémas minimaux attendus :

```jsonc
// diagnostics
{ "contract":"axle-json/v1", "diagnostics":[
  { "code":"E0507", "severity":"error", "message":"…",
    "span":{"file":"…","start":123,"end":140,"line":12,"col":5},
    "hint":"…" } ],
  "summary": { "errors":1, "warnings":0 } }

// emit (hir/ast/llvm) : { "contract":…, "stage":"hir", "text":"…", "json": {…opt…} }
```

---

# Partie 4 — Catalogue des commandes

Pour **chaque** commande : *Philosophie* (pourquoi, gain de tokens), *Parsing* (entrée), *Interaction* (sortie), *Sûreté* (déterminisme/boucle/effets).

---

## Famille A — `health.*` : honnêteté de la toolchain (anti-scam)

> **Philosophie de famille** : avant toute chose, savoir si l'échec vient de **l'environnement** ou du **code**. C'est la famille qui économise le plus de tokens : elle évite des heures de débogage du mauvais problème.

### `health.doctor`
- **Philosophie** : un verdict unique « l'environnement est-il sain ? ». À appeler **au début de chaque session** et **dès le premier `TOOLCHAIN` error**. Remplace : lire les versions à la main, lancer un build pour voir, deviner.
- **Parsing** : `{ "checks": ["toolchain","build","stdlib","watchdogs"]?  // sous-ensemble, défaut tous }`
- **Interaction** :
  ```jsonc
  { "verdict":"broken", "summary":"LLVM 18 OK, mais le workspace ne compile pas (axle_sema).",
    "data":{ "toolchain":"pass", "build":"fail", "stdlib":"stale", "watchdogs":"pass",
             "failing":["build:axle_sema: E0599 …"] } }
  ```
- **Sûreté** : `read`, cache court (build status mis en cache jusqu'au prochain `cargo` mtime change). Borné. Verdicts : `pass|degraded|broken`.

### `health.toolchain`
- **Philosophie** : Rust, LLVM 18, lld présents et **aux versions épinglées** (`rust-toolchain.toml`, LLVM 18). La surprise « mauvaise LLVM » est un scam classique.
- **Parsing** : `{}`
- **Interaction** : `data:{ "rustc":"1.79 (pinned 1.75+) pass", "llvm":"18.1 pass", "lld":"18 pass", "env":{"LLVM_SYS_181_PREFIX":"…"} }`
- **Sûreté** : `read`, déterministe.

### `health.build_status`
- **Philosophie** : « le compilateur build-il **là, maintenant** ? » sans relancer un build complet si rien n'a changé (mtime/hash des crates).
- **Parsing** : `{ "crate": "axle_sema"? , "force": false }`
- **Interaction** : `verdict:"pass"|"fail"`, `data.errors:[{crate,code,message,span}]` (issu de `cargo --message-format=json`, distillé).
- **Sûreté** : `read` mais déclenche un `cargo check` borné (timeout). Cache par hash du crate.

### `health.stdlib_freshness` *(répond à « savoir si la stdlib compilée est à jour »)*
- **Philosophie** : la stdlib `.axle` (42 fichiers sous `crates/axle_stdlib/axle/`) est **bincode-bakée** en `STDLIB_METADATA` au build. Si l'agent édite un `.axle` stdlib mais ne rebuild pas, **le compilateur utilise l'ancienne**. C'est un scam silencieux majeur. Cette commande compare le **hash de l'arbre source** au **marqueur du dernier build**.
- **Parsing** : `{}`
- **Interaction** :
  ```jsonc
  { "verdict":"stale",
    "summary":"3 sources stdlib modifiées depuis le dernier build : text/regex.axle, …",
    "data":{ "source_tree_hash":"…", "baked_hash":"…",
             "drifted":["text/regex.axle","net/dns.axle"],
             "rebuild_cmd":"cargo build -p axle_stdlib" } }
  ```
- **Sûreté** : `read`, déterministe. Verdicts : `fresh|stale|unknown(no marker)`. **Le serveur écrit un marqueur** `.axle-mcp/stdlib.hash` après chaque build réussi qu'il déclenche.

### `health.self_test`
- **Philosophie** : « le compilateur est-il *fonctionnellement* sain ? » → compile **un snippet connu-bon** (hello world canonique) en mémoire et vérifie qu'il produit un binaire qui s'exécute. Distingue « build du compilateur OK » de « compilateur produit du faux ».
- **Parsing** : `{ "level": "compile" | "run" }`
- **Interaction** : `verdict:"pass"|"fail"`, `data` minimal.
- **Sûreté** : `read` (n'écrit que dans le bac à sable), borné.

---

## Famille B — `sandbox.*` : bac à sable Axle (`./tmp`)

> **Philosophie de famille** : permettre à l'agent d'**expérimenter du code Axle jetable** sans polluer le repo ni demander à l'humain. Écrire → compiler → exécuter → jeter, le tout borné et sans réseau.

### `sandbox.write`
- **Philosophie** : matérialiser un snippet `.axle` temporaire. Remplace : demander à l'humain de créer un fichier.
- **Parsing** : `{ "name": "repro_e0507.axle", "source": "fn main(){…}", "session": "auto"? }`
- **Interaction** : `verdict:"created"`, `data.path:"./tmp/axle-mcp/<session>/repro_e0507.axle"`.
- **Sûreté** : `mutate` confiné au bac à sable. Idempotent (réécrit). Pas de backup (zone jetable).

### `sandbox.run`
- **Philosophie** : compile **et** exécute un fichier du bac à sable, capture stdout/stderr/exit, **borné**. Le pain quotidien du « est-ce que ça marche ? ».
- **Parsing** : `{ "path": "...", "opt": 0, "args": []?, "timeout_ms": 10000, "stdin": ""? }`
- **Interaction** :
  ```jsonc
  { "verdict":"pass", "summary":"exit 0, stdout 14 lignes",
    "data":{ "exit":0, "stdout":"…(tronqué au budget)…", "stderr":"", "ms":120 },
    "diagnostics":[] }
  ```
  Si la compilation échoue ⇒ `verdict:"fail"`, `error.class` selon §2.5 (DOMAIN si code faux, TOOLCHAIN si compilo cassé), `diagnostics:[…]`.
- **Sûreté** : `read`-équivalent (sandbox jetable), **timeout dur**, `max_output_bytes`, **pas de réseau**, quota mémoire. Anti-boucle : `fingerprint` du couple (source, opts).

### `sandbox.eval`
- **Philosophie** : raccourci « write+run » pour un snippet inline, sans nommer de fichier. Le tour le plus court pour tester une idée.
- **Parsing** : `{ "source":"…", "opt":0, "emit":"run"|"check" }`
- **Interaction** : comme `sandbox.run`.
- **Sûreté** : idem `run`.

### `sandbox.list` / `sandbox.clean`
- **Philosophie** : housekeeping. `list` = inventaire du bac à sable ; `clean` = purge (par session ou tout).
- **Parsing** : `{ "session":"…"? }`
- **Interaction** : `verdict:"deleted"`, `data.removed:n`.
- **Sûreté** : `mutate` confiné. `clean` sans arg = purge tout le bac à sable (jamais hors `./tmp/axle-mcp`).

---

## Famille C — `compile.*` : compilation & diagnostics structurés

> **Philosophie de famille** : ne **jamais** scraper du texte d'erreur. L'agent reçoit des diagnostics typés (code, span, hint) et un verdict. Remplace : lire le stderr brut et le re-parser.

### `compile.check`
- **Philosophie** : analyse **sema seule** (rapide, sans codegen) d'un fichier du repo ou du sandbox. C'est la boucle de feedback la moins chère.
- **Parsing** : `{ "path"|"source": …, "opt": 0?, "for_lsp": false? }`
- **Interaction** : `verdict:"pass"|"fail"`, `diagnostics:[{code,severity,span,message,hint}]`, `data.summary:{errors,warnings}`.
- **Sûreté** : `read`, cache par contenu. §2.5 pour la nature d'échec.

### `compile.build`
- **Philosophie** : pipeline complet jusqu'au binaire/IR. `emit` choisit l'artefact.
- **Parsing** : `{ "path":…, "emit":"binary"|"llvm"|"bitcode"|"asm"|"object"|"hir"|"ast", "opt":0, "out":…? }`
- **Interaction** : `verdict`, `data.artifact_path` ou `data.text`, `diagnostics`.
- **Sûreté** : `read`/`mutate` (selon `out`), borné, cache.

### `compile.explain_code`
- **Philosophie** : « que signifie `E0507` et comment le corriger ? » sans lire `error/code.rs` + `error/msg/*` + les docs. Tire la définition, la factory, le style guide, et un exemple `compile_fail` existant.
- **Parsing** : `{ "code":"E0507" }`
- **Interaction** :
  ```jsonc
  { "verdict":"exists",
    "data":{ "code":"E0507", "family":"ownership/borrow",
             "message_template":"…", "doc":".claude/docs/sema/checks/ownership.md#…",
             "example_fixture":"tests/samples/compile_fail/ownership/…axle",
             "hint":"…" } }
  ```
- **Sûreté** : `read`, déterministe.

### `compile.expect_fail` *(répond aux tests `compile_fail`)*
- **Philosophie** : reproduit le **harnais** `compile_fail` : « ce snippet doit échouer **avec exactement** ce code ». Sert à écrire/valider des fixtures sans deviner.
- **Parsing** : `{ "source"|"path":…, "expect":["E0507"], "strict": true }`
- **Interaction** : `verdict:"pass"` si l'ensemble des codes émis ⊇/== `expect` (selon `strict`), sinon `fail` avec `data.got` vs `data.expected`.
- **Sûreté** : `read`, déterministe. **Anti-faux-positif** : `strict:true` exige égalité exacte (pas seulement « ça échoue »).

---

## Famille D — `ir.*` : introspection AST / HIR / LLVM / bitcode

> **Philosophie de famille** : raisonner sur ce que le compilateur **fait réellement**, pas sur la source. C'est ici que l'agent comprend une optimisation ou une régression. Toujours **distillé** : on ne dump pas 5000 lignes de `.ll`, on **interroge**.

### `ir.ast`
- **Parsing** : `{ "source"|"path":…, "select":["declarations.name","declarations.kind"]? }`
- **Interaction** : AST structuré, projeté par `select`. `format:"summary"` ⇒ juste la liste des déclarations + types.
- **Sûreté** : `read`, déterministe, cache.

### `ir.hir`
- **Philosophie** : le HIR pretty + JSON. Remplace `--emit=hir` + lecture du dump entier.
- **Parsing** : `{ "source"|"path":…, "format":"summary"|"full", "select":…? }`
- **Interaction** : `summary` ⇒ `data:{functions:[{name, n_locals, kinds_histogram}], types:[…]}`.
- **Sûreté** : `read`, cache.

### `ir.hir_query` *(la pièce maîtresse anti-tokens)*
- **Philosophie** : extraire **un** sous-arbre HIR précis au lieu de tout dumper. « Donne-moi le HIR de `foo`, profondeur 2 ».
- **Parsing** : `{ "source"|"path":…, "query":"fn:foo" | "fn:foo/stmt:3" | "type:Vec", "depth":2 }`
- **Interaction** : le sous-arbre demandé, borné par `depth` et `budget_tokens`.
- **Sûreté** : `read`, déterministe.

### `ir.facts`
- **Philosophie** : exposer les **facts** stampés par sema sur une fonction (`may_throw`, `purity`, `termination`, `escape`, `tail_call`, `inline_hint`, `arena_usage`, `known_nonneg`…). C'est ce que codegen lit pour choisir les attributs LLVM.
- **Parsing** : `{ "source"|"path":…, "fn":"foo", "facts":["purity","may_throw","escape"]? }`
- **Interaction** : `data:{ "purity":"pure", "may_throw":false, "escape":{"alloc#3":"stack"} }`.
- **Sûreté** : `read`, déterministe.

### `ir.passes`
- **Philosophie** : tracer **l'ordre des passes** réellement exécutées + leur timing (issu de `--verbose`). Détecte la dérive (une passe attendue qui ne tourne pas).
- **Parsing** : `{ "source"|"path":…, "kind":"all"|"checks"|"transforms"|"analyses" }`
- **Interaction** : liste ordonnée `[{name, phase, ms}]`.
- **Sûreté** : `read`.

### `ir.pass_snapshot` *(comprendre une optimisation)*
- **Philosophie** : snapshot du HIR **avant/après** une passe (escape, const_fold, drop_insertion, licm…), avec **diff**. « Qu'a changé `escape::promote_stack_allocations` ? ».
- **Parsing** : `{ "source"|"path":…, "pass":"escape", "fn":"foo"?, "view":"diff"|"after" }`
- **Interaction** : `data.diff` (HIR before→after, textuel borné).
- **Sûreté** : `read`. Nécessite un point d'instrumentation côté compilateur (emit de snapshots inter-passes) — à prévoir.

### `ir.llvm` / `ir.bitcode` / `ir.asm`
- **Parsing** : `{ "source"|"path":…, "fn":"foo"? }` (filtrer sur une fonction évite de dumper tout le module).
- **Interaction** : `data.text` (le `.ll`/asm de la fonction filtrée), borné.
- **Sûreté** : `read`, cache.

### `ir.verify`
- **Philosophie** : lance `module.verify()` sur l'IR émis → attrape un `ret`/signature désaccordé **au bon endroit**, pas comme un « Invalid record » opaque.
- **Parsing** : `{ "source"|"path":… }`
- **Interaction** : `verdict:"pass"|"fail"`, `data.violations:[…]`.
- **Sûreté** : `read`.

### `ir.fact_attr_contract` *(vérifie « sema décide, codegen transcrit »)*
- **Philosophie** : confirme qu'un **fact sema** a produit l'**attribut LLVM** attendu (`purity:pure → memory(none)`, `may_throw:false → nounwind`…). Le contrat central du compilateur, rendu **testable** en une commande.
- **Parsing** : `{ "source"|"path":…, "fn":"foo" }`
- **Interaction** :
  ```jsonc
  { "verdict":"pass",
    "data":{ "expected":{"memory":"none","nounwind":true},
             "actual":{"memory":"none","nounwind":true}, "mismatches":[] } }
  ```
- **Sûreté** : `read`. Outil de non-régression du contrat.

### `ir.diff`
- **Philosophie** : diff de l'IR émis entre **deux sources** ou **deux versions du compilateur**. « Mon refactor de `licm` a-t-il changé l'IR ? »
- **Parsing** : `{ "stage":"hir"|"llvm", "a":{source|path}, "b":{source|path} }`
- **Interaction** : `data.diff` borné, `verdict:"identical"|"changed"`.
- **Sûreté** : `read`, déterministe.

---

## Famille E — `search.*` : recherche distillée (remplace le grep manuel)

> **Philosophie de famille** : l'agent **ne lit jamais de fichiers entiers pour chercher**. Il pose une requête sémantique, reçoit les **emplacements + extraits minimaux**. Économie de tokens massive.

### `search.text`
- **Philosophie** : `ripgrep` distillé — retourne `path:line` + un extrait d'**une** ligne de contexte, paginé, jamais le fichier entier.
- **Parsing** : `{ "pattern":"build_lookup_tables", "globs":["crates/axle_sema/**"]?, "kind":"literal"|"regex", "max":50 }`
- **Interaction** : `data.hits:[{path,line,col,excerpt}]`, `truncated`, `cursor`.
- **Sûreté** : `read`, déterministe, **borné** (max + budget).

### `search.def`
- **Philosophie** : « où est défini `SemaPipeline` / `drop_insertion::run` ? » → **proxy `axle_lsp`** (goto-definition Rust via rust-analyzer si dispo, sinon index symbolique interne). Remplace : grep + ouvrir le fichier.
- **Parsing** : `{ "symbol":"SemaPipeline", "lang":"rust"|"axle" }`
- **Interaction** : `data:{ path, line, signature }`.
- **Sûreté** : `read`.

### `search.refs`
- **Philosophie** : « qui appelle `materialize_temps::run` ? » → références, distillées.
- **Parsing** : `{ "symbol":"materialize_temps::run", "max":50 }`
- **Interaction** : `data.refs:[{path,line,excerpt}]`.
- **Sûreté** : `read`.

### `search.where_handled`
- **Philosophie** : spécifique compilateur — « où est traité `HirExprKind::Match` dans codegen ? » → le bras de dispatcher exact. Remplace : ouvrir `expr/dispatcher.rs` en entier.
- **Parsing** : `{ "variant":"HirExprKind::Match", "side":"codegen"|"sema" }`
- **Interaction** : `data:{ dispatcher:"…/expr/dispatcher.rs:140", handler:"match_expr::match_expr" }`.
- **Sûreté** : `read`.

### `search.error_codes`
- **Philosophie** : catalogue des codes `Exxxx` + leur couverture de test, en une requête (la cartographie d'audit, en live).
- **Parsing** : `{ "filter":"E05*"?, "with_coverage": true }`
- **Interaction** : `data.codes:[{code, family, has_fixture, factory_path}]`.
- **Sûreté** : `read`.

---

## Famille F — `api.*` : découverte de la stdlib & des symboles Axle

> **Philosophie de famille** : l'agent doit savoir **ce qui est disponible** (fonctions, classes, méthodes, signatures) **sans lire les 42 `.axle`**. Source : `StdlibMetadata` bakée + doc-comments extraits par `axle_doc`.

### `api.search`
- **Philosophie** : recherche floue dans la stdlib. « y a-t-il une fonction de hash ? » → liste de candidats avec signature.
- **Parsing** : `{ "q":"hash", "kind":"fn"|"class"|"method"|"any", "max":20 }`
- **Interaction** : `data.items:[{module, kind, name, signature, doc_excerpt}]`.
- **Sûreté** : `read`, déterministe, lit la métadonnée bakée (donc **dépend de la fraîcheur** — voir note ci-dessous).

### `api.list`
- **Philosophie** : énumérer **tout** ce qui est disponible dans un module ou globalement. « Quelles classes/fonctions la stdlib expose-t-elle ? »
- **Parsing** : `{ "module":"text"?, "kind":"class"|"fn"|"all", "max":200 }`
- **Interaction** : `data.symbols:[{module,kind,name,signature}]`, paginé.
- **Sûreté** : `read`.

### `api.signature`
- **Philosophie** : la signature exacte + ownership des params (`own`/`borrow`) d'un symbole. « Comment appeler `String.split` ? »
- **Parsing** : `{ "symbol":"String.split" }`
- **Interaction** : `data:{ params:[{name,type,ownership}], returns, throws, doc }`.
- **Sûreté** : `read`.

### `api.doc`
- **Philosophie** : le doc-comment complet d'un item stdlib (extrait par `axle_doc`), sans ouvrir le `.axle`.
- **Parsing** : `{ "symbol":"Vec.push" }`
- **Interaction** : `data.markdown`.
- **Sûreté** : `read`.

> **Note de fraîcheur (lien avec `health.stdlib_freshness`)** : `api.*` lit la métadonnée **bakée**. Si la stdlib source a dérivé, ces réponses sont **périmées**. Donc `api.*` renvoie systématiquement `data.stdlib_freshness:"fresh"|"stale"` (un mot), pour que l'agent sache si la signature qu'il lit est à jour. Anti-scam appliqué à l'API.

---

## Famille G — `docs.*` : specs Claude (`.claude/docs`) avec profondeur de référence

> **Philosophie de famille** : posséder le cycle de vie des specs internes. Et — point demandé explicitement — pouvoir récupérer, **en un appel**, un doc **plus le premier niveau des `.md` qu'il référence**, pour que l'agent ait le contexte sans 10 lectures.

### `docs.read`
- **Philosophie** : lire un doc, et **selon `depth`**, inclure le 1er niveau des docs liés. `depth:0` = le doc seul ; `depth:1` = + le **résumé** (titre + 1ʳᵉ section / abstract) de chaque `.md` référencé par un lien relatif.
- **Parsing** :
  ```jsonc
  { "path":".claude/docs/sema/pipeline/overview.md",
    "depth": 1,                  // 0 = seul ; 1 = + 1er niveau des références
    "include":"summary"|"full",  // pour les références : résumé ou corps entier
    "budget_tokens": 3000 }
  ```
- **Parsing des références** : le serveur scanne les liens Markdown `[txt](relpath.md)` (et `[[wikilinks]]` si la convention l'adopte), résout en chemins relatifs, et pour chaque cible inclut soit son `# Titre` + première section (`include:"summary"`), soit son corps (`include:"full"`), sous budget. Les liens externes (http) sont **ignorés** (pas de réseau).
- **Interaction** :
  ```jsonc
  { "verdict":"exists",
    "data":{ "path":"…", "markdown":"…(le doc)…",
             "references":[
               {"path":"…/pre-passes.md","summary":"# Pré-passes\n3 pré-passes : …"},
               {"path":"…/config.md","summary":"…"} ],
             "truncated_refs":false } }
  ```
- **Sûreté** : `read`, déterministe. `depth` **plafonné à 1** par défaut (jamais de récursion transitive non bornée → pas de boucle). Un `depth:2` doit être explicite et reste **borné en largeur** (max refs).

### `docs.list`
- **Parsing** : `{ "under":".claude/docs/sema"?, "with_titles":true }`
- **Interaction** : arbre des docs + titre de chacun (1 ligne).
- **Sûreté** : `read`.

### `docs.link_graph`
- **Philosophie** : graphe des références entre docs — détecte les **liens morts** (cible inexistante) et les docs **orphelins**. Outil anti-dérive (cf. audit doc-drift).
- **Parsing** : `{ "under":".claude/docs"? }`
- **Interaction** : `data:{ edges:[…], dead_links:[…], orphans:[…] }`.
- **Sûreté** : `read`.

### `docs.write` / `docs.delete`
- **Philosophie** : créer/mettre à jour/supprimer une spec, **réversiblement**.
- **Parsing** : `{ "path":…, "content":…, "reason":…, "dry_run":false, "expect_fingerprint":…? }`
- **Interaction** : `verdict:"created"|"updated"|"deleted"`, `data:{ diff, backup_ref }`.
- **Sûreté** : `mutate`, backup horodaté, `dry_run` pour prévisualiser le diff. `docs.delete` exige `reason`.

---

## Famille H — `roadmap.*` : planification codifiée

> **Philosophie de famille** : donner à l'agent une **roadmap structurée et machine-éditable**, pour qu'il sache **quoi faire ensuite** et enchaîne sans humain. On codifie un format (sur `.claude/roadmap/` existant) en items typés.

### Convention de format (à fixer)
Chaque item de roadmap = un bloc :
```md
- [ ] (P1) #A12 Fusionner If/Ternary en Conditional   <!-- area:hir status:todo deps:#A05 -->
```
Champs : `id` (#A12), `priority` (P0..P3), `status` (todo|doing|blocked|done), `area`, `deps`, `title`. Le serveur parse/réécrit ce format de façon stable.

### `roadmap.read`
- **Parsing** : `{ "status":"todo"?, "area":"hir"?, "priority":"P0,P1"? }`
- **Interaction** : `data.items:[{id,title,priority,status,area,deps}]`, filtré/trié.
- **Sûreté** : `read`.

### `roadmap.next`
- **Philosophie** : **« que dois-je faire maintenant ? »** — retourne le prochain item actionnable (priorité max, deps satisfaites, status todo). C'est le cœur de l'autonomie : l'agent demande sa tâche.
- **Parsing** : `{ "area":"hir"?, "respect_deps": true }`
- **Interaction** : `data.item:{…}` ou `verdict:"empty"` si rien d'actionnable (deps bloquantes ⇒ `verdict:"blocked"` + `data.blockers`).
- **Sûreté** : `read`, déterministe.

### `roadmap.add` / `roadmap.update` / `roadmap.remove`
- **Parsing** : `{ "title":…, "priority":"P1", "area":…, "deps":["#A05"], "reason":… }` (update : `{id, set:{status:"doing"}}`).
- **Interaction** : `verdict:"created"|"updated"|"deleted"|"noop"`, `data:{id, diff, backup_ref}`.
- **Sûreté** : `mutate`, **idempotent** (add d'un titre existant ⇒ `noop`), backup, `dry_run`.

### `roadmap.status`
- **Philosophie** : vue agrégée (combien todo/doing/done par area) — pour un rapport de session.
- **Interaction** : `data.counts:{…}`.
- **Sûreté** : `read`.

---

## Famille I — `changelog.*` : journal de modifications

> **Philosophie de famille** : l'agent tient le `CHANGELOG.md` (format **Keep a Changelog** déjà adopté, section `[Unreleased]`) lui-même, à chaque modification significative.

### `changelog.read`
- **Parsing** : `{ "section":"Unreleased"?, "version":"0.1.0"? }`
- **Interaction** : `data.entries:[{type:"Added|Changed|Fixed|Removed", text}]`.
- **Sûreté** : `read`.

### `changelog.add`
- **Philosophie** : ajouter une entrée sous `[Unreleased]`, dans la bonne sous-section (Added/Changed/Fixed/Removed), sans casser le format.
- **Parsing** : `{ "type":"Fixed", "text":"…", "reason":… }`
- **Interaction** : `verdict:"updated"`, `data.diff`.
- **Sûreté** : `mutate`, **idempotent** (même texte ⇒ `noop`), backup, respecte le format Keep-a-Changelog (parse + réinsère).

### `changelog.amend` / `changelog.remove`
- **Parsing** : `{ "match":"texte ou index", "new_text":…?, "reason":… }`
- **Interaction** : `verdict:"updated"|"deleted"`, `data.diff`.
- **Sûreté** : `mutate`, backup, `dry_run`.

### `changelog.release`
- **Philosophie** : promouvoir `[Unreleased]` en `[x.y.z] - date` (SemVer), créer une nouvelle section `[Unreleased]` vide.
- **Parsing** : `{ "version":"0.2.0", "date":"2026-06-19", "reason":… }`
- **Interaction** : `verdict:"updated"`, `data.diff`.
- **Sûreté** : `mutate`, backup. Vérifie que `version` > dernière (SemVer) ⇒ sinon `error TOOL`.

---

## Famille J — `flow.*` : orchestration, mémoire de session, anti-boucle

> **Philosophie de famille** : c'est le **cerveau de workflow**. Il aide l'agent à enchaîner, à se souvenir de ce qu'il a fait, et l'**empêche de boucler**. C'est ce qui rend l'autonomie « trustée » sûre.

### `flow.guard` *(anti-boucle, axiome A4)*
- **Philosophie** : avant une action coûteuse/répétée, l'agent (ou le serveur, automatiquement) vérifie qu'il ne refait pas une action identique sans changement d'état. Garde un anneau `(tool, fingerprint, verdict)`.
- **Parsing** : `{ "tool":"sandbox.run", "fingerprint":"sha1:…" }`
- **Interaction** : `verdict:"ok"|"repeat"`, et si `repeat` ≥ seuil : `verdict:"blocked"`, `data.history:[…]`, `actionable:"tu as déjà tenté ceci 3× avec le même résultat ; change d'approche"`.
- **Sûreté** : `read` (consultation) ou auto-armé sur chaque appel mutant/exécutant.

### `flow.record` / `flow.recall`
- **Philosophie** : mémoire de session persistante (`.axle-mcp/session/<id>.jsonl`). `record` = noter une décision/observation ; `recall` = relire (« qu'ai-je conclu sur la passe escape tout à l'heure ? »). Évite de re-deriver / re-lire.
- **Parsing** : `record {key, value, tags}` ; `recall {key?|tag?|since?}`.
- **Interaction** : `data.notes:[…]`.
- **Sûreté** : `mutate` (append-only, donc sûr), `read`.

### `flow.plan`
- **Philosophie** : décomposer un objectif en étapes ordonnées **chaînant les outils**. « Implémente la fusion If/Ternary » ⇒ une séquence `[search.where_handled, ir.hir_query, edit, compile.check, test.run, changelog.add, roadmap.update]`.
- **Parsing** : `{ "goal":"…", "area":"hir"? }`
- **Interaction** : `data.steps:[{tool, args, why, gate}]` où `gate` = condition de passage à l'étape suivante (ex. « compile.check pass »).
- **Sûreté** : `read` (ne fait qu'élaborer un plan ; n'exécute rien).

### `flow.next`
- **Philosophie** : « étant donné mon plan + mon dernier résultat, quelle est l'étape suivante ? » — l'enchaîneur. Lit l'état (`flow.record`) + le `gate` non satisfait.
- **Parsing** : `{ "plan_id":…?, "last_verdict":… }`
- **Interaction** : `data.next:{tool,args,why}` ou `verdict:"done"`/`"blocked"`.
- **Sûreté** : `read`.

### `flow.checkpoint`
- **Philosophie** : créer un point de restauration de l'arbre de fichiers touchés (snapshot des backups), et pouvoir **restaurer** si une voie échoue. Le « undo » de session — indispensable pour oser enchaîner.
- **Parsing** : `create {label, reason}` | `restore {label}` | `list {}`.
- **Interaction** : `verdict:"created"|"updated"`, `data.checkpoint_ref`.
- **Sûreté** : `mutate` (mais **réversible par nature**), borné.

---

## Famille K — `test.*` : vérification & non-régression

> **Philosophie de famille** : fermer la boucle. Après chaque changement, l'agent **mesure** au lieu d'espérer. Tout est distillé (pass/fail + premiers échecs, pas 10k lignes de sortie de test).

### `test.run`
- **Parsing** : `{ "filter":"escape"?, "crate":"axle_sema"?, "max_failures":20 }`
- **Interaction** : `verdict:"pass"|"fail"`, `data:{ passed, failed, failures:[{name, message_excerpt}] }`, `truncated`.
- **Sûreté** : `read`-équivalent, **borné** (timeout, max_failures). Cache invalidé au changement de source.

### `test.watchdogs`
- **Philosophie** : lance les 27 `check_*.sh` et retourne les violations par règle (R-01…R-08, exhaustivité, longueurs…). Remplace : lancer chaque script et lire la sortie.
- **Parsing** : `{ "only":["check_layers","check_no_unwrap"]? }`
- **Interaction** : `verdict:"pass"|"fail"`, `data.violations:[{rule, path, line, message}]`.
- **Sûreté** : `read`, borné.

### `test.coverage`
- **Philosophie** : carte de couverture des codes `Exxxx` par les fixtures `compile_fail` (les trous d'audit, en live).
- **Parsing** : `{ "family":"E05"? }`
- **Interaction** : `data:{ covered:[…], uncovered:[…] }`.
- **Sûreté** : `read`.

### `test.differential`
- **Philosophie** : compile un programme à `-O0` **et** `-O3`, compare la sortie d'exécution. Le compilateur prétend qu'elles matchent (transforms HIR identiques) → cette commande le **prouve**.
- **Parsing** : `{ "path"|"source":…, "levels":[0,3] }`
- **Interaction** : `verdict:"identical"|"diverged"`, `data:{ o0_out, o3_out, diff? }`.
- **Sûreté** : `read` (sandbox), borné.

---

# Partie 5 — Recettes de workflow (chaînage type)

Ces séquences montrent comment les familles **s'enchaînent** sans humain. `flow.plan` peut les générer.

### Recette R1 — « Implémenter une correction d'audit »
```
roadmap.next → search.where_handled → ir.hir_query (comprendre)
  → [édition fichiers]
  → compile.check → ir.fact_attr_contract (si codegen)
  → test.run (filtré) → test.watchdogs
  → changelog.add → roadmap.update(status:done) → flow.record
```
À chaque `gate` non satisfait : `flow.next` réoriente. Si `compile.check` renvoie `TOOLCHAIN` ⇒ `health.doctor` (pas de débogage du code).

### Recette R2 — « Reproduire un bug rapporté »
```
sandbox.write (repro) → sandbox.run
  → si DOMAIN: ir.passes + ir.pass_snapshot (localiser la passe fautive)
  → ir.diff (avant/après hypothèse de fix)
  → compile.expect_fail (verrouiller en fixture) → flow.record
```

### Recette R3 — « Démarrer une session proprement »
```
health.doctor → (si stale) build + health.stdlib_freshness
  → roadmap.status → flow.recall (où en étais-je ?) → roadmap.next
```

### Recette R4 — « Vérifier qu'un refactor n'a rien cassé »
```
ir.diff(stage:llvm, a:avant, b:après) → test.run → test.watchdogs
  → test.differential (programmes témoins) → changelog.add
```

---

# Partie 6 — Sécurité, confiance & garde-fous

| Risque | Garde-fou |
|--------|-----------|
| Exécution de code arbitraire | Bac à sable confiné `./tmp/axle-mcp`, pas de réseau, timeout, quota mémoire |
| Boucle infinie | Bornes dures (§2.6) + `flow.guard` + cache adressé contenu |
| Écrasement concurrent | `expect_fingerprint` sur les mutations |
| Mutation destructrice | Backups horodatés + `dry_run` + `flow.checkpoint restore` |
| Résultat périmé (stdlib/compilo) | `health.stdlib_freshness` + `api.*` renvoie `stdlib_freshness` + cache invalidé par `compiler_version` |
| Mauvaise imputation d'erreur | Modèle d'erreur à 3 classes (§2.5) — jamais « ton code » quand c'est l'env |
| Couplage fragile aux internes | Le MCP consomme le **contrat JSON** du compilateur, pas ses types Rust |

**Étiquetage des outils** : chaque commande déclare `effect: "read" | "mutate"` et `domain: "code|env|workflow"`. Un client peut auto-accepter les `read` et demander confirmation sur les `mutate` **hors** zone jetable — mais comme le serveur est trusté et que tout `mutate` est réversible, l'enchaînement reste fluide.

---

# Partie 7 — Notes d'implémentation pour Claude Code

## 7.1 Ordre de construction (MVP → complet)

1. **Pré-requis** : `--format=json` côté `axle_cli` (diagnostics + emit). Sans ça, rien n'est fiable. *(Partie 3)*
2. **MVP token-loop** : `health.doctor`, `health.stdlib_freshness`, `compile.check`, `sandbox.eval`, `sandbox.run`, `search.text`. ⇒ déjà 80 % du gain.
3. **Introspection** : `ir.hir`, `ir.hir_query`, `ir.facts`, `ir.llvm`, `ir.verify`, `ir.fact_attr_contract`.
4. **Workflow** : `roadmap.*`, `changelog.*`, `flow.guard/record/recall/next/checkpoint`, `docs.read(depth)`.
5. **Découverte & vérif** : `api.*`, `search.*` complet, `test.*`.
6. **Avancé** : `ir.pass_snapshot`, `ir.diff`, `test.differential` (nécessitent de l'instrumentation compilateur).

## 7.2 Stack suggérée

- **Langage** : Rust (réutilise directement `axle_cli`/`axle_lsp`/`axle_stdlib` comme bibliothèques pour `search.def`/`api.*`, sans shell-out) **ou** TypeScript (plus rapide à écrire si on reste sur des shell-outs vers `axle --format=json`). Recommandation : **Rust**, pour partager les types et éviter le re-parsing.
- **Protocole** : MCP standard (stdio). Suivre la skill `mcp-builder` du repo pour la structure du serveur.
- **Cache** : sled/sqlite local sous `.axle-mcp/cache`, clé = hash contenu + `compiler_version`.
- **État** : `.axle-mcp/` (cache, backups, session, stdlib.hash, checkpoints) — à `.gitignore`.

## 7.3 Le contrat `compiler_version`

Toute réponse cache-able encode `compiler_version = hash(binaire axle + STDLIB_METADATA hash)`. Un rebuild du compilateur **ou** de la stdlib change la version ⇒ invalidation automatique du cache. **C'est le mécanisme qui empêche de servir du vieux IR après un changement de passe.**

## 7.4 Ce qu'il NE faut PAS faire

- Ne pas faire que le MCP `match` sur des types `axle_hir` internes → passer par le JSON du compilateur.
- Ne pas réimplémenter goto/refs → proxifier `axle_lsp`/rust-analyzer.
- Ne pas exposer d'outil non borné (tout `run`/`build`/`test` a un timeout).
- Ne pas laisser une commande retourner un dump > budget sans `truncated:true` + curseur.
- Ne pas confondre `ok` (le tool a tourné) et `verdict` (résultat métier).

---

# Partie 8 — Annexes

## 8.1 Tableau récapitulatif des commandes

| Famille | Commande | Effet | Verdicts | Gain principal |
|---------|----------|-------|----------|----------------|
| health | doctor, toolchain, build_status, stdlib_freshness, self_test | read | pass/degraded/broken/stale | **anti-scam** |
| sandbox | write, run, eval, list, clean | mutate(jetable) | created/pass/fail/deleted | bac à sable borné |
| compile | check, build, explain_code, expect_fail | read/mutate | pass/fail/exists | diagnostics structurés |
| ir | ast, hir, hir_query, facts, passes, pass_snapshot, llvm, bitcode, asm, verify, fact_attr_contract, diff | read | pass/fail/changed | introspection distillée |
| search | text, def, refs, where_handled, error_codes | read | — | remplace grep + lectures |
| api | search, list, signature, doc | read | exists/empty | découverte stdlib |
| docs | read(depth), list, link_graph, write, delete | read/mutate | exists/created/updated/deleted | specs + 1er niveau réf |
| roadmap | read, next, add, update, remove, status | read/mutate | todo/doing/done/noop/blocked | **planification** |
| changelog | read, add, amend, remove, release | read/mutate | updated/noop | **journal** |
| flow | guard, record, recall, plan, next, checkpoint | read/mutate | ok/repeat/blocked/done | **anti-boucle + mémoire** |
| test | run, watchdogs, coverage, differential | read | pass/fail/identical | non-régression |

## 8.2 Glossaire

- **Verdict** : mot-clé métier en tête de réponse (A1).
- **Fingerprint** : empreinte stable input+version (A2, anti-boucle).
- **Fact** : information stampée par sema sur le HIR, lue par codegen.
- **Contrat fact→attr** : correspondance fact sema ↔ attribut LLVM.
- **Stale** : stdlib source modifiée mais non rebuilt (scam silencieux).
- **Sandbox** : zone jetable `./tmp/axle-mcp`, sans réseau, bornée.

## 8.3 Schéma d'erreur (rappel, à implémenter strictement)

```jsonc
"error": { "class":"TOOLCHAIN|DOMAIN|TOOL", "code":"…", "blame":"environment|user_code|mcp",
           "message":"…", "actionable":"…", "retryable": false }
```

---

## Mot de la fin (philosophie en une phrase)

> Le MCP Axle déplace le workflow de « l'agent lit, devine, et demande à l'humain » vers « l'agent interroge, mesure, planifie et enregistre lui-même » — en garantissant qu'il ne confondra jamais une erreur d'environnement avec une erreur de code, et qu'il ne bouclera jamais sur une action déjà tentée.
