# Axle — Spec d'outillage sémantique LLM-first

> **Statut** : draft de design. **Aucune de ces commandes n'existe** — le binaire `axle`
> expose aujourd'hui `new`, `build`, `run`, `check`, `ports`, `fmt`, `bench`, `profile`
> (`crates/6-tools/axle_cli/src/cli_args.rs`).
> **Scope** : commandes du binaire `axle` (et `axle <sub>`) destinées à analyser, documenter, générer et faire évoluer du code `.axle` utilisateur. Aucune de ces commandes ne s'applique au code Rust du compilateur lui-même.
> **Cible primaire** : agents LLM (Claude Code, etc.) opérant sur des projets Axle. Cible secondaire : développeurs humains.
>
> **Recouvrement à trancher avant de reprendre** : le dépôt sert déjà des agents par un
> **serveur MCP** (`crates/7-dev/axle_mcp/`) — familles `health`, `sandbox`, `compile`,
> `ir`, plus `axle_facts` / `axle_verify` / `axle_matrix`. Les familles `search.*` /
> `api.*` / `docs.*` restées non construites sont recensées dans
> [`AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md).
> Une même capacité ne se construit pas deux fois : chaque famille ci-dessous doit dire si
> elle est une sous-commande CLI ou un outil MCP.
>
> **Ce que le serveur MCP sert déjà de la famille 2 (§4), pour une seule source et non
> pour un projet** : `axle_own` (§4.1, la vie de chaque binding : alias, mains, libération),
> `axle_why` (§4.2 le tier d'allocation choisi et refusé par site, §4.5 la décision de
> vectorisation d'une boucle et son blocage), `axle_facts` (§4.3, `throws` et `escapes` par
> fonction). Restent non servis : la vue par projet et par signature (`--summary`, le
> parcours `--from main`), `axle async` (§4.4), et les familles 1, 3, 4 et 5.

---

## Table des matières

1. [Préambule — principes directeurs](#1-préambule--principes-directeurs)
2. [Conventions transversales](#2-conventions-transversales)
3. [Famille 1 — Exploration structurelle](#3-famille-1--exploration-structurelle)
   - `axle tree`
   - `axle docs`
   - `axle calls`
   - `axle types`
4. [Famille 2 — Analyses spécifiques Axle](#4-famille-2--analyses-spécifiques-axle)
   - `axle ownership`
   - `axle escape`
   - `axle exceptions`
   - `axle async`
   - `axle simd`
5. [Famille 3 — Évolution dans le temps (git × HIR)](#5-famille-3--évolution-dans-le-temps-git--hir)
   - `axle compare`
   - `axle since`
   - `axle hotzones`
   - `axle whatif`
   - `axle reach`
   - `axle dups`
6. [Famille 4 — Génération de doc en masse](#6-famille-4--génération-de-doc-en-masse)
   - Flow général
   - `axle doc-gen plan / pack / apply / review / run / rollback`
   - Garde-fous
7. [Famille 5 — Scaffolding sémantique](#7-famille-5--scaffolding-sémantique)
   - Vue d'ensemble
   - Grammaire du format ASCII tree
   - `axle scaffold / add / from-interface / round-trip / status`
8. [Workflows combinés](#8-workflows-combinés)
9. [Annexes](#9-annexes)

---

## 1. Préambule — principes directeurs

L'outillage Axle est pensé pour qu'un LLM puisse opérer un projet Axle sans jamais sortir du terrain sémantique. Quatre principes structurent tout ce qui suit :

**Principe 1 — Toute sortie est consommable par un LLM.** Pas de couleurs ANSI dans le canal de sortie, pas de bordures Unicode décoratives (les caractères de tree `├ └ │ ─` sont OK, ils sont parsables), ordre déterministe, préfixes mono-caractère pour le grep (`+ - ~ = > < ! ?`).

**Principe 2 — Le compilateur ne parle pas aux LLM directement.** Toute commande qui implique de l'intelligence générative produit ou consomme du JSONL. La partie LLM est externalisée à un wrapper choisi par l'utilisateur. Conséquence : `axle` n'a aucune dépendance réseau, aucune clé API, aucune configuration de modèle.

**Principe 3 — Composabilité Unix.** Stdin/stdout, NDJSON pivot, exit codes propres. `axle tree --flat --pub | grep UserStore | axle docs --stdin` doit fonctionner.

**Principe 4 — Tout ce qui modifie du code est paranoïaque.** Dry-run par défaut, vérification d'invariants après modification, backups automatiques, refus hors-VCS. Le compilateur écrit dans des fichiers source uniquement quand l'utilisateur l'a explicitement demandé.

---

## 2. Conventions transversales

### 2.1 Symboles canoniques

Format universel pour référencer une entité Axle :

```
<file-path>::<qualified-name>
```

Exemples :

```
src/services/user_store.axle::UserStore::find_by_email
src/main.axle::main
src/models/user.axle::User
src/models/user.axle::User::email          # field
stdlib::collections::List::push            # stdlib
```

Le path peut être omis quand le `qualified-name` est non-ambigu dans le scope courant. Toutes les commandes acceptent `--by-id <FunctionId>` pour les cas où le path n'est pas stable cross-commit.

### 2.2 Préfixes mono-caractère

Utilisés systématiquement en première colonne d'une ligne de sortie pour la grep-ability :

| Préfixe | Sens |
|---------|------|
| `+` | ajout |
| `-` | suppression |
| `~` | modification |
| `=` | inchangé |
| `>` | appel sortant |
| `<` | appel entrant |
| `!` | warning / anomalie / non-conformité |
| `?` | non résolu / inconnu |
| `✓` | OK (sorties humaines uniquement) |
| `✗` | KO (sorties humaines uniquement) |

### 2.3 Flags globaux

Disponibles sur toutes les commandes sauf indication contraire :

```
--json                  Sortie JSON (structurée, pour scripts)
--ndjson                Sortie NDJSON (streaming, pour pipelines)
--budget <tokens>       Troncature intelligente diversité-préservante
--filter <regex>        Filtre sur les symboles
--scope <glob>          Restreint à un sous-arbre (e.g. src/services/)
--at <git-ref>          Snapshot du HIR à un commit donné
--no-noop               Masque les entrées inchangées (utile en diff)
--quiet / -q            Supprime les en-têtes et statistiques
```

### 2.4 Format pivot inter-commande

NDJSON, une entité par ligne :

```json
{"id": "src/x.axle::Foo::bar", "kind": "method", "file": "src/x.axle", "line": 42, "sig": "fn bar(self) : void"}
```

Toute commande qui accepte un input en stdin peut consommer ce format avec `--stdin`.

---

## 3. Famille 1 — Exploration structurelle

### 3.1 `axle tree` — recensement ASCII

Recense **toutes les entités** d'un répertoire en arborescence. C'est un inventaire structurel pur : pas de relations d'appels, pas de doc, pas de body.

#### Sortie par défaut (`--sigs`)

```
$ axle tree src/

src/
├── main.axle
│   └── fn main() : void
├── config.axle
│   ├── class Config
│   │   ├── field path : string
│   │   ├── field max_users : i32
│   │   ├── constructor(path : string)
│   │   └── fn load(self) : Config ! IoError, ParseError
│   └── fn default_path() : string
├── models/
│   └── user.axle
│       └── class User
│           ├── field id : i64
│           ├── field email : string
│           └── field name : string
└── services/
    ├── user_store.axle
    │   ├── class UserStore
    │   │   ├── field users : ArrayList<Shared<User>>
    │   │   ├── field db : Shared<Database>
    │   │   ├── constructor(db : Shared<Database>)
    │   │   ├── fn add_user(self, user : own User) : void
    │   │   ├── fn find_by_email(self, email : string) : User | null ! DbError
    │   │   └── fn all_users(self) : ArrayList<Shared<User>>
    │   └── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
    └── auth.axle
        ├── trait AuthProvider
        │   ├── fn authenticate(self, token : string) : User | null
        │   └── fn refresh(self, token : string) : string ! AuthError
        ├── class JwtAuth : AuthProvider
        └── const JWT_SECRET_ENV : string
```

#### Mode `--flat` (grep-able)

```
$ axle tree src/ --flat --pub

src/main.axle::main
src/config.axle::Config
src/config.axle::Config::path
src/config.axle::Config::max_users
src/config.axle::Config::load
src/config.axle::default_path
src/services/user_store.axle::UserStore::find_by_email
...
```

#### Flags

```
--sigs                  (défaut) signatures complètes
--names                 noms seuls (plus compact)
--flat                  un path::symbol par ligne, sans arborescence
--depth N               limite la profondeur dossiers
--kind class,enum,fn    filtre par sorte d'entité
--pub                   seulement les entités publiques
--mark <ref>            ajoute +/~/- vs ref git
--counts                agrège en compteurs (n files, n classes, ...)
```

---

### 3.2 `axle docs` — extraction de doc

Extrait les axdocs d'un périmètre, formatées pour consommation LLM.

#### Sortie par défaut

```
$ axle docs src/services/

────────────────────────────────────────
src/services/user_store.axle::UserStore
class UserStore
────────────────────────────────────────
A thread-safe in-memory store for users, backed by a shared database
handle. Used as the single source of truth for user lookups across
HTTP handlers.

────────────────────────────────────────
src/services/user_store.axle::UserStore::add_user
fn add_user(self, user : own User) : void
────────────────────────────────────────
Add a new user to the store. Consumes the user (`own`) — the caller
cannot reuse it after this call.

────────────────────────────────────────
src/services/user_store.axle::UserStore::find_by_email
fn find_by_email(self, email : string) : User | null ! DbError
────────────────────────────────────────
Look up a user by email address. Returns null when no user matches —
this is not an error. Throws DbError only on connection failure.

# Example
let user : User | null = store.find_by_email("alice@example.com");

────────────────────────────────────────
src/services/user_store.axle::UserStore::all_users
fn all_users(self) : ArrayList<Shared<User>>
────────────────────────────────────────
(no documentation)
```

#### Recherche d'occurrences

```
$ axle docs src/ --grep "thread.?safe"

────────────────────────────────────────
src/services/user_store.axle::UserStore
class UserStore
────────────────────────────────────────
A thread-safe in-memory store for users, backed by a shared database
                                                ^^^^^^^^^^^^
```

Le match est surligné via `^^^^` sur la ligne suivante (pas de couleur, ne casse pas un copy-paste).

#### Flags

```
--min                   première phrase seulement (synopsis)
--full                  (défaut) doc complète
--missing               ne lister que les entités SANS doc
--grep <regex>          filtrer par contenu de doc (peut être répété, AND)
--grep-not <regex>      exclusion
--list                  forme courte : juste path::symbol
--pub                   seulement les entités publiques
--kind class,fn,...     filtre par sorte
--markdown              sortie markdown propre (## au lieu des séparateurs)
--with-source           ajoute les 3-5 premières lignes du corps
--no-examples           ne pas chercher dans les code fences
--recursive             pour une classe : inclure ses méthodes
--max-lines N           tronque les docs très longues
```

#### Cas dérivés utiles

```
$ axle docs src/ --grep "TODO|FIXME|XXX" --list      # dette de doc
$ axle docs src/ --grep "deprecated" --kind fn       # API à dégager
$ axle docs src/ --missing --pub                     # à documenter
```

---

### 3.3 `axle calls` — graphe d'appels

Plusieurs modes selon la question posée.

#### Mode `--from` (call graph descendant)

```
$ axle calls --from main --depth 3 -p ./myapp.axle

main
├─> Console.println                        [stdlib, FFI]
├─> Config.load                            [config.axle:14]
│   ├─> File.read_to_string                [stdlib]
│   └─> Json.parse                         [stdlib, ! ParseError]
├─> UserStore::new                         [user_store.axle:8]   → Shared<UserStore>
└─> run_server (own UserStore)            [server.axle:22]
    ├─> Http.listen                        [stdlib, async]
    └─> handle_request                     [server.axle:45]
        ├─> UserStore::find_by_email       [user_store.axle:31]
        └─> Response.json                  [stdlib]
```

Annotations enrichies :
- `[stdlib]` vs `[stdlib, FFI]` vs `[fichier:line]` — origine
- `→ Shared<UserStore>` — type de retour avec ownership
- `! ParseError` — flux d'exceptions inféré
- `async` — propagation async visible

#### Mode `--to` (call graph inversé)

```
$ axle calls --to UserStore::find_by_email

UserStore::find_by_email
├─< handle_request                         [server.axle:51, 1×]
├─< tests::find_existing_user              [tests/test_users.axle:14, 1×]
└─< tests::find_missing_user               [tests/test_users.axle:21, 1×]
```

#### Modes complémentaires

```
$ axle calls --unused --pub                # fonctions pubs jamais appelées
$ axle calls --cycles                      # cycles + récursions, groupés en SCC
$ axle calls --redundant                   # sous-graphes isomorphes (candidats refacto)
$ axle calls --hot --top 10                # fonctions les + appelées
$ axle calls --depth-rank                  # fonctions les + profondes
$ axle calls --cross-module                # matrice module × module
```

`--redundant` hash les sous-arbres `HirExprKind`/`HirStmtKind` et reporte les isomorphes. Détecte le copy-paste sémantique que le clone-detection textuel rate.

---

### 3.4 `axle types <T>` — exploration centrée type

```
$ axle types User

defined: src/models/user.axle:8
kind: class
fields: 3 (id, email, name)
methods: 4 inherent
constructors: 1 (in user.axle), invoked at 12 sites
matched in: 0 functions
referenced as type in: 14 signatures across 6 files

implementors: (n/a, not a trait)
subclasses: (none)

callers of constructor:
  src/services/user_store.axle::UserStore::add_user
  src/models/user.axle::User::from_row
  ...
```

---

## 4. Famille 2 — Analyses spécifiques Axle

Ces commandes exploitent des invariants qu'un parseur générique ne peut **pas** produire. C'est le différenciateur fort de l'outillage Axle.

### 4.1 `axle ownership` — ownership & lifetimes

```
$ axle ownership src/services/user_store.axle

UserStore::add_user(self, user : own User)
  param `user`     own User       consumed at line 14 (stored in self.users)
                                  ✓ no E0501 risk

UserStore::find_by_email(self, email : string)
  param `email`    borrowed       string, read-only, lifetime: call scope
  return           User | null    borrowed from self.users
                                  ⚠ caller cannot mutate self while holding result

UserStore::all_users(self)
  return           ArrayList<Shared<User>>   refcount +1 on each call
                                        hint: prefer .as_slice() for read-only
```

Signale aussi :
- `mut<T>` inutiles (E0502)
- moves potentiels qui violent l'API (E0501)
- captures de lambda qui capturent en `own` sans le déclarer

---

### 4.2 `axle escape` — escape analysis exposée

```
$ axle escape src/server.axle

handle_request:
  ✓ Response.json(...)         line 47   →  Stack    (no escape)
  ✓ String concat in log msg   line 49   →  Arena    (request-scoped)
  ✗ User { ... } constructor   line 52   →  Shared   (returned to caller)
                                          hint: returning mut<User> would promote to Stack

run_server:
  ✓ Listener instance          line 24   →  Stack
  ✓ Request batches            line 31   →  Arena
```

Statistiques globales :

```
$ axle escape src/ --summary

47 allocations analyzed:
  Stack    : 23 (49%)   ← escape-promoted
  Arena    : 18 (38%)
  Shared   :  4 ( 9%)
  Heap     :  2 ( 4%)   ← raw `new` not promoted
```

---

### 4.3 `axle exceptions` — propagation de la clause `!`

```
$ axle exceptions --from main

main peut lever : (none — all caught)
├─ Config.load              !  IoError, ParseError
│  └─ caught at main:8       → ConfigError (rethrow as)
├─ run_server               !  IoError
│  ├─ Http.listen           !  IoError
│  └─ handle_request        !  DbError (caught), HttpError (rethrow)
└─ caught at main:14         → log + exit(1)
```

Aussi disponible :

```
$ axle exceptions --uncaught               # exceptions qui remontent à un entry point
$ axle exceptions --catch-all              # try/catch génériques (anti-pattern)
$ axle exceptions --silent                 # catch qui ne rethrow ni log (suspect)
```

---

### 4.4 `axle async` — frontières async/await

```
$ axle async src/server.axle

async fn run_server(store : own UserStore)
  await points: 1
    line 24    Http.listen(...)        → suspends task

async fn handle_request(req : Request)
  await points: 3
    line 47    db.query(...)           → suspends task
    line 52    template.render(...)    → suspends task
    line 58    Response.json(...).send()  → suspends task

  ⚠ holds reference to req across await at line 47
    → req must be Send-safe (currently borrowed, OK)
```

Vue d'ensemble :

```
$ axle async --summary

12 async functions across 5 files.
3 sync→async boundaries (callers from sync code, requires .block_on()).
1 async→sync boundary (sync call from async, OK).
```

---

### 4.5 `axle simd` — résultats d'auto-vectorisation

```
$ axle simd src/math/vector.axle

Vector3::normalize
  ✓ inner loop at line 18    vectorized as 4x f32
                             SIMD ops: load → mul → hsum → rsqrt → mul → store

Matrix::multiply
  ✗ inner loop at line 32    NOT vectorized
                             reason: irregular memory access pattern
                             hint: transpose B before the loop

dot_product
  ✓ loop at line 8           vectorized as 8x f32 (AVX2)
```

---

## 5. Famille 3 — Évolution dans le temps (git × HIR)

L'idée fondatrice : substituer aux diffs textuels des diffs sémantiques produits à partir du HIR sérialisé à chaque commit. Le HIR d'Axle est entièrement résolu (types, call targets, storage), donc un diff de HIR ne demande pas de recompilation supplémentaire — juste une sérialisation.

### 5.1 `axle compare <ref-a> <ref-b>` — diff HIR

```
$ axle compare HEAD~3 HEAD --scope src/services/

~ src/services/user_store.axle::UserStore::find_by_email
  sig:  return type +null     (was: User, now: User | null)
  body: 12→14 stmts, +1 null-check at line 9
  callers: 2 (1 needs update — handle_request unwraps without null check)

+ src/services/user_store.axle::UserStore::find_by_id
  defined at line 38
  callers: 0 (newly added)

- src/services/user_store.axle::UserStore::find_legacy
  was at line 67 (removed)
  last callers: 0

~ src/services/user_store.axle::UserStore::add_user
  sig:  unchanged
  body: identical
  flag: =noop

summary: 1 added, 1 removed, 2 modified (1 noop), 1 sig-breaking change
```

Flags :

```
--callgraph-impact      étend aux callers transitifs
--llvm                  descend jusqu'à l'IR émis
--invariants            refait tourner les checks (E0001, E0501, E0005, ...)
--breaking-only         masque les changements compatibles
```

---

### 5.2 `axle since <ref>` — changelog HIR topologique

Ordonné **par profondeur dans le graphe d'appels** (feuilles d'abord, entry points après), pas chronologiquement. Un LLM lit dans l'ordre des primitives vers les usages.

```
$ axle since HEAD~10

# Leaves (primitives, low-level)
~ stdlib::collections::List::push       sig: +param hint : SizeHint
+ src/util/hash.axle::fast_hash

# Mid-tier
~ src/services/user_store.axle::UserStore::find_by_email   return type +null
+ src/services/user_store.axle::UserStore::find_by_id

# Roots (entry points)
~ src/server.axle::handle_request       no direct change (ripple from find_by_email)
~ src/main.axle::main                   no direct change
```

---

### 5.3 `axle hotzones <git-range>` — instabilité sémantique

Croisement git × HIR : fonctions modifiées N fois récemment, indicateur de zones instables.

```
$ axle hotzones --since 3.weeks

src/services/user_store.axle::UserStore::find_by_email   8 modifications, 4 authors
src/codegen/strings.axle::concat                         5 modifications, 1 author
src/parser/expr.axle::parse_call                         4 modifications, 2 authors
```

---

### 5.4 `axle whatif <symbol> --change <kind>` — analyse d'impact

```
$ axle whatif src/services/user_store.axle::UserStore::find_by_email --change sig

If you change `find_by_email` signature:
  direct callers:    3
  transitive impact: 17 functions reach it (across 4 files)
  test impact:       8 test samples touch this path
  watchdogs at risk: tests/integration_users.axle::test_user_lookup
```

C'est `git grep` sémantique : pas de faux positifs textuels, remonte à travers indirections (`Box<dyn>`, trait dispatch, generic monomorphization).

---

### 5.5 `axle reach <symbol>` — chemins d'atteinte

Tous les chemins depuis un entry point public jusqu'au symbole donné. Utile pour répondre à "à quel moment cette fonction est-elle réellement atteinte ?".

```
$ axle reach stdlib::arena::axle_arena_allocate

3 distinct entry-paths reach this function:
  main → handle_request → User::from_row → ABI_ARENA_ALLOC       (hot, ∀ request)
  main → Config.load → Json.parse → ABI_ARENA_ALLOC              (cold, startup only)
  test::* → ...                                                  (test-only)
```

---

### 5.6 `axle dups` — duplication structurelle HIR

Hash isomorphe de sous-arbres `HirExprKind` / `HirStmtKind`, groupé par cluster. Détecte le copy-paste sémantique.

```
$ axle dups --min-size 8

cluster #1 [score 0.97, 4 occurrences, body size 14 stmts]:
  src/handlers/users.axle::list_users          lines 12-30
  src/handlers/products.axle::list_products    lines 14-32
  src/handlers/orders.axle::list_orders        lines 18-36
  src/handlers/invoices.axle::list_invoices    lines 22-40
  shared shape: validate-input → query-db → paginate → render-json
  suggestion: extract generic `list_resource<T>` helper
```

---

## 6. Famille 4 — Génération de doc en masse

### 6.1 Vue d'ensemble

```
                  ┌───────────────────────────────┐
   tree --missing │ 1. INVENTORY (axle doc-gen plan)
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
   calls / docs   │ 2. CONTEXT PACK (axle doc-gen pack)
   ownership      │ Bundle tout ce qu'un LLM doit savoir
   escape         │ pour écrire la doc sans halluciner
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
                  │ 3. LLM (externe, JSONL in/out)
                  │ Reçoit context, écrit doc
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
   doc-gen apply  │ 4. APPLY (axle doc-gen apply)
                  │ Insérer aux bons endroits,
                  │ atomique, vérifié, réversible
                  └───────────────────────────────┘
```

Quatre étapes, débogables séparément. Chaque étape produit un artefact persistant (`.jsonl`) que l'utilisateur peut inspecter.

---

### 6.2 `axle doc-gen plan` — inventaire

```
$ axle doc-gen plan src/ --missing --pub > docs.plan.jsonl

planned 23 entities across 7 files (12 fns, 8 methods, 2 classes, 1 enum).
output: docs.plan.jsonl
next:   axle doc-gen pack docs.plan.jsonl > docs.context.jsonl
```

Flags :

```
--missing               (défaut) entités sans doc
--stale                 signature divergente depuis la dernière doc
--update                forcer regénération sur ce qui a déjà une doc
--kind fn,class         filtre
--scope <glob>          restriction
--exclude <glob>        exclusion
--max N                 limite la taille du plan
```

---

### 6.3 `axle doc-gen pack` — bundle de contexte

Pour chaque entité, produit une ligne JSONL avec **tout ce qu'un LLM doit savoir** pour écrire une doc correcte :

```json
{
  "id": "src/services/user_store.axle::UserStore::find_by_email",
  "kind": "method",
  "file": "src/services/user_store.axle",
  "insert_at": {"line": 31, "column": 5, "anchor_hash": "a3f9b21c"},
  "signature": "fn find_by_email(self, email : string) : User | null ! DbError",
  "owner": {
    "kind": "class",
    "name": "UserStore",
    "doc": "A thread-safe in-memory store for users..."
  },
  "body_preview": "    let row = self.db.query_one(...);\n    if (row == null) { return null; }\n    return User.from_row(row);",
  "body_lines": 12,
  "ownership": {
    "params": [{"name": "email", "mode": "borrowed", "type": "string"}],
    "return": {"mode": "borrowed", "type": "User | null"}
  },
  "exceptions": ["DbError"],
  "callers": [
    {"id": "src/server.axle::handle_request", "count": 1, "context": "auth check"},
    {"id": "src/tests/test_users.axle::find_existing", "count": 1}
  ],
  "calls_out": [
    {"id": "stdlib::Db::query_one", "raises": ["DbError"]},
    {"id": "src/models/user.axle::User::from_row"}
  ],
  "sibling_docs": [
    "UserStore::add_user — Add a new user to the store...",
    "UserStore::all_users — (no documentation)"
  ],
  "project_style": {
    "tone": "concise-technical",
    "examples": "encouraged",
    "max_lines": 12
  }
}
```

Justifications point par point :

- **`signature` complet** — le LLM voit les ownership keywords et la clause `!`, n'écrit pas "throws nothing" sur une fonction qui lève.
- **`owner.doc`** — ton cohérent avec la classe parente.
- **`body_preview`** — 5-10 lignes : compréhension de l'algo, sans risque de paraphrase de l'implémentation.
- **`callers` avec `context`** — la fonction utilisée pour "auth check" se documente différemment.
- **`calls_out` avec sa clause `!`** — origine des exceptions propagées, sans invention.
- **`sibling_docs`** — exemples de style implicites.
- **`project_style`** — extrait d'un `.axle/docstyle.toml` ou inféré statistiquement.
- **`anchor_hash`** — hash de la ligne précédant l'insertion, vérifié à l'apply.

---

### 6.4 Le LLM produit `docs.generated.jsonl`

Format de retour attendu :

```json
{
  "id": "src/services/user_store.axle::UserStore::find_by_email",
  "anchor_hash": "a3f9b21c",
  "doc": "Look up a user by email address. Returns null when no user matches — this is not an error.\n\nThrows DbError only on connection failure, never on missing rows."
}
```

L'`anchor_hash` est répété : signature que la doc a bien été générée à partir du contexte fourni.

---

### 6.5 `axle doc-gen apply` — écriture

```
$ axle doc-gen apply docs.generated.jsonl --dry-run

src/services/user_store.axle
  ~ UserStore::find_by_email   line 31    +8 lines doc
  ~ UserStore::all_users       line 47    +4 lines doc

src/services/cache.axle
  ~ Cache::evict               line 22    +3 lines doc
  ! Cache::resize              line 88    SKIPPED (anchor mismatch — file changed since pack)

src/models/user.axle
  ~ User::from_row             line 14    +6 lines doc

20 inserts, 0 conflicts, 3 skipped.
no files modified (--dry-run). re-run without --dry-run to apply.
```

---

### 6.6 Garde-fous (par ordre d'importance)

1. **`--dry-run` par défaut** — il faut explicitement passer `--write` pour modifier des fichiers.
2. **Vérification de l'`anchor_hash`** — si une ligne a changé entre `pack` et `apply`, skip avec `!`. Pas d'écrasement silencieux.
3. **Vérification que la doc compile** — relance lexer + parser sur le fichier après insertion (en mémoire). Si KO, patch rejeté.
4. **Atomicité par fichier** — toutes les docs d'un fichier ou aucune.
5. **Backup automatique** — `.axle-docs.backup/<timestamp>/` avec les originaux. `axle doc-gen rollback` restaure.
6. **Refus hors-VCS** — refus de modifier un fichier non commité. `--force` outrepasse.
7. **Limite de taille** — refus d'insérer une doc > N lignes (défaut 30). LLM qui balance 80 lignes sur une fn de 5 lignes = probable hallucination.
8. **Idempotence** — relancer le même `apply` deux fois ne change rien la deuxième fois.

---

### 6.7 Modes de confort

#### `axle doc-gen run` — pipeline en une commande

```
$ axle doc-gen run src/ --missing --llm <command> --write
```

Wrapper qui enchaîne les 4 étapes en passant `<command>` à l'étape LLM (qui doit lire JSONL sur stdin et écrire JSONL sur stdout). `--dry-run` reste implicite sauf `--write`.

#### `axle doc-gen review` — relecture interactive

```
$ axle doc-gen review docs.generated.jsonl

────────────────────────────────────────
src/services/user_store.axle::UserStore::find_by_email
────────────────────────────────────────
Look up a user by email address. Returns null when no user matches —
this is not an error.

Throws DbError only on connection failure, never on missing rows.

[a]ccept  [s]kip  [e]dit  [r]egenerate  [q]uit
> _
```

Mode TUI pour les workflows où on veut relire avant d'`apply`.

#### `axle doc-gen rollback` — restauration

```
$ axle doc-gen rollback                    # dernier backup
$ axle doc-gen rollback --list             # liste les backups
$ axle doc-gen rollback 2026-05-22T14-03   # backup spécifique
```

---

## 7. Famille 5 — Scaffolding sémantique

### 7.1 Vue d'ensemble

L'inverse de l'exploration : on fournit une **arborescence sémantique**, le compilateur produit les fichiers `.axle` correspondants, avec signatures résolues et bodies stubbed. Le code généré **compile immédiatement** — chaque stub `throw UnimplementedError(...)` est syntaxiquement et sémantiquement valide.

### 7.2 Grammaire du format ASCII tree

Format unique pour les scaffolds. Symétrique exact avec la sortie de `axle tree --sigs`.

#### Caractères de branche

```
├ └ │ ─    (Unicode standard, recommandé)
| + - \    (variantes ASCII pures, acceptées pour compatibilité)
```

#### Forme d'une ligne

```
<branch-chars> <kind> <signature-or-name>
```

#### Kinds acceptés (obligatoires, non-inférés)

```
fn            fonction libre ou méthode
field         champ de classe/struct
const         constante de module
let           variable globale (déconseillé)
class         déclaration de classe
struct        déclaration de struct
enum          déclaration d'enum
trait         déclaration de trait
exception     déclaration d'exception
import        import (rare en scaffold, mais autorisé)
constructor   cas spécial — pas de nom, signature seulement
```

#### Héritage et implémentation

Inline sur la ligne de la classe :

```
class JwtAuth : AuthProvider
class HttpError : Exception
class TimeoutError : HttpError, Retryable
```

#### Variantes d'enum

Forme inline (≤ 80 colonnes) :

```
├── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
```

Forme arbre (variantes complexes ou doc) :

```
├── enum UserError
│   ├── variant NotFound
│   ├── variant DuplicateEmail
│   └── variant DbDown(string)
```

Le générateur émet l'inline si toutes les variantes tiennent sous 80 caractères, sinon l'arbre.

#### Exemple complet

```
src/
├── main.axle
│   └── fn main() : void
├── config.axle
│   ├── class Config
│   │   ├── field path : string
│   │   ├── field max_users : i32
│   │   ├── constructor(path : string)
│   │   └── fn load(self) : Config ! IoError, ParseError
│   └── fn default_path() : string
├── models/
│   └── user.axle
│       └── class User
│           ├── field id : i64
│           ├── field email : string
│           └── field name : string
└── services/
    ├── user_store.axle
    │   ├── class UserStore
    │   │   ├── field users : ArrayList<Shared<User>>
    │   │   ├── field db : Shared<Database>
    │   │   ├── constructor(db : Shared<Database>)
    │   │   ├── fn add_user(self, user : own User) : void
    │   │   ├── fn find_by_email(self, email : string) : User | null ! DbError
    │   │   └── fn all_users(self) : ArrayList<Shared<User>>
    │   └── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
    └── auth.axle
        ├── trait AuthProvider
        │   ├── fn authenticate(self, token : string) : User | null
        │   └── fn refresh(self, token : string) : string ! AuthError
        ├── class JwtAuth : AuthProvider
        └── const JWT_SECRET_ENV : string
```

#### Conventions de fichiers

```
project.scaffold.tree           racine du projet, scaffold complet
src/services/auth.scaffold.tree scaffold ciblé sur un sous-dossier
```

`axle scaffold` sans argument cherche `*.scaffold.tree` dans le répertoire courant.

---

### 7.3 `axle scaffold` — génération principale

#### Pipeline interne

```
ASCII tree spec
      ↓
[parse spec]
      ↓
[build skeletal HirProgram]    ← bodies = stubs
      ↓
[validate]                     ← types résolus, traits honorés,
      ↓                          pas de cycle, imports auto-résolus
[emit .axle files]
```

L'étape de validation est ce qui distingue ça d'un générateur naïf. Avant d'écrire quoi que ce soit, on construit un vrai `HirProgram` où chaque type est résolu. Toute incohérence est rapportée comme erreur, pas comme texte généré.

#### Sortie (dry-run)

```
$ axle scaffold --from myapp.scaffold.tree --dry-run

8 files would be created:
  src/main.axle                     1 fn
  src/config.axle                   1 class (Config), 1 fn (default_path)
  src/models/user.axle              1 class (User)
  src/services/user_store.axle      1 class (UserStore), 1 enum (UserError)
  src/services/auth.axle            1 trait, 1 class, 1 const

23 entities (12 fns, 4 classes, 1 trait, 1 enum, 1 const).
all signatures validated.
all type references resolved (User from src/models/user.axle, Database from stdlib).
no cycles, no missing implementations.

re-run with --write to create files.
```

#### Fichier généré (exemple)

```axle
// SCAFFOLD: generated 2026-05-22T14:03 by axle scaffold
// Implement the bodies marked `// SCAFFOLD: implement this`.

import { Database } from "stdlib::db";
import { User } from "../models/user.axle";

enum UserError {
    NotFound,
    DuplicateEmail,
    DbDown(string),
}

class UserStore {
    users : ArrayList<Shared<User>>;
    db : Shared<Database>;

    constructor(db : Shared<Database>) {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::constructor");
    }

    fn add_user(self, user : own User) : void {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::add_user");
    }

    fn find_by_email(self, email : string) : User | null ! DbError {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::find_by_email");
    }

    fn all_users(self) : ArrayList<Shared<User>> {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::all_users");
    }
}
```

#### Points de design

- **En-tête traçable** — première ligne identifie un fichier scaffoldé, utile pour `axle status`.
- **Imports auto-résolus** — le scaffolder fait l'analyse de résolution de types.
- **Pas de doc générée** — séparation propre, la doc passe par `axle doc-gen` ensuite.
- **Ordre stable et déterministe** — classes avant enums, fields avant méthodes, ordre alphabétique au sein de chaque groupe. Re-générer la même spec → même fichier.
- **Stubs = `throw` compilables** — choisir `throw UnimplementedError(...)` plutôt qu'un placeholder syntaxique permet à `axle build` de réussir immédiatement.

#### Flags

```
--from <file>           spec (défaut: ./*.scaffold.tree)
--from-stdin            lit la spec sur stdin
--dry-run               (défaut) montre sans écrire
--write                 écrit les fichiers
--allow-bodies          autorise les bodies non-stub dans la spec (avancé)
--force                 outrepasse les vérifications (utiliser avec parcimonie)
--style <toml>          fichier de style (ordering, header, ...)
```

---

### 7.4 `axle scaffold add` — ajout incrémental

```
$ axle scaffold add "class Cache { get(key : string) : Value | null; set(key : string, v : own Value) : void; }" --in src/services/cache.axle
```

Mini-scaffold qui fusionne avec un fichier existant si présent, ou le crée. Pratique pour ajouter une classe en cours de route depuis la ligne de commande.

---

### 7.5 `axle scaffold from-interface` — implémentation d'un trait

Génère un stub-class qui implémente un trait donné :

```
$ axle scaffold from-interface AuthProvider --as MockAuth --in tests/mocks/

generated tests/mocks/mock_auth.axle:
  class MockAuth : AuthProvider
    fn authenticate(self, token : string) : User | null
    fn refresh(self, token : string) : string ! AuthError
```

Les signatures viennent du HIR du trait — garanties compatibles. Utile pour générer des mocks de test sans re-frapper les signatures.

---

### 7.6 `axle scaffold round-trip` — sanity check

```
$ axle scaffold round-trip src/

reading src/ ...
extracting tree ...
re-generating scaffold ...
diffing ...

✓ structure identical (only bodies differ — expected)
```

Lit un projet, en extrait l'arbre, le regénère, et diffe. Valide que `tree` ↔ `scaffold` est une vraie bijection sur la structure.

---

### 7.7 `axle status` — état d'avancement scaffold

Basé sur les marqueurs `// SCAFFOLD: implement this`.

```
$ axle status

scaffold progress:
  src/main.axle                  ✓ implemented
  src/config.axle                ⋯ 1/2 functions implemented
  src/services/user_store.axle   ⋯ 1/4 methods implemented
  src/services/auth.axle         ✗ all stubs (0/3)

23 stubs remaining across 6 files.
next suggestion: src/services/user_store.axle::find_by_email
  reason: no caller depends on it yet — safe to implement in isolation
```

La suggestion "next" est sémantiquement classée : `axle calls` détermine les stubs en feuilles (rien ne dépend d'eux, faciles à tester isolément).

---

## 8. Workflows combinés

### 8.1 Bootstrap d'un projet from zero (LLM-assisted)

```
# 1. Description prose → tree (via LLM externe)
$ echo "I want a CLI tool that reads a config, opens HTTP, serves /users" \
  | my-llm "convert to axle scaffold tree" \
  > scaffold.tree

# 2. Revue humaine
$ vim scaffold.tree

# 3. Génération du squelette
$ axle scaffold --from scaffold.tree --write

# 4. Vérification que ça compile
$ axle build
ok. 23 stubs throw UnimplementedError as expected.

# 5. Doc des signatures
$ axle doc-gen plan src/ --missing > plan.jsonl
$ axle doc-gen pack plan.jsonl | my-llm | axle doc-gen apply --write

# 6. Implémentation fonction par fonction
$ axle status
$ vim src/services/user_store.axle    # implémente find_by_email
$ axle build && axle test

# 7. Maintenance continue
$ axle calls --from main --depth 3    # map des flux
$ axle docs src/ --missing             # trous restants
$ axle compare HEAD~5 HEAD             # voir ce qui a bougé
```

### 8.2 Modernisation d'un projet existant

```
# 1. Vue d'ensemble
$ axle tree src/ --counts
$ axle calls --hot --top 20

# 2. Détection de patterns
$ axle dups --min-size 8                       # candidats refacto
$ axle calls --unused --pub                    # API morte
$ axle exceptions --silent                     # catch suspects
$ axle escape src/ --summary                   # allocation hotspots

# 3. Documentation des trous
$ axle docs src/ --missing --pub --list | wc -l   # combien à doc
$ axle doc-gen plan src/ --missing --pub > plan.jsonl
$ axle doc-gen pack plan.jsonl | my-llm | axle doc-gen apply --write

# 4. Tracking des hotzones
$ axle hotzones --since 6.months              # zones instables
```

### 8.3 Revue de PR sémantique

```
$ axle compare main..feature-branch --callgraph-impact --invariants

modified: 4 functions
breaking-changes: 1 (find_by_email return type)
affected callers: 7
new invariant violations: 0

$ axle whatif find_by_email --change sig
$ axle docs --grep find_by_email --list       # qui dépend de la signature dans la doc ?
```

---

## 9. Annexes

### 9.1 Récap des commandes

| Commande | Famille | Usage principal |
|----------|---------|-----------------|
| `axle tree` | Exploration | Inventaire ASCII des entités |
| `axle docs` | Exploration | Extraction doc + recherche |
| `axle calls` | Exploration | Graphe d'appels (descendant, inversé, redondance, ...) |
| `axle types` | Exploration | Exploration centrée type |
| `axle ownership` | Analyse Axle | Ownership / lifetimes |
| `axle escape` | Analyse Axle | Escape analysis exposée |
| `axle exceptions` | Analyse Axle | Propagation de la clause `!` |
| `axle async` | Analyse Axle | Frontières async/await |
| `axle simd` | Analyse Axle | Auto-vectorisation |
| `axle compare` | Évolution | Diff HIR entre commits |
| `axle since` | Évolution | Changelog topologique |
| `axle hotzones` | Évolution | Zones modifiées fréquemment |
| `axle whatif` | Évolution | Analyse d'impact contrefactuelle |
| `axle reach` | Évolution | Chemins d'atteinte depuis entry points |
| `axle dups` | Évolution | Duplication structurelle HIR |
| `axle doc-gen plan` | Doc bulk | Inventaire à documenter |
| `axle doc-gen pack` | Doc bulk | Bundle de contexte LLM |
| `axle doc-gen apply` | Doc bulk | Insertion dans les fichiers |
| `axle doc-gen review` | Doc bulk | Relecture interactive |
| `axle doc-gen run` | Doc bulk | Pipeline complet en une cmd |
| `axle doc-gen rollback` | Doc bulk | Restauration depuis backup |
| `axle scaffold` | Scaffold | Génération depuis ASCII tree |
| `axle scaffold add` | Scaffold | Ajout incrémental |
| `axle scaffold from-interface` | Scaffold | Stub implémentant un trait |
| `axle scaffold round-trip` | Scaffold | Sanity check tree↔scaffold |
| `axle status` | Scaffold | Avancement des stubs |

### 9.2 Différenciateurs

Ce que **seul** un compilateur Axle peut produire (impossible pour un outil générique ctags / tree-sitter) :

- **`ownership`** — analyse des 4 keywords (`mut`, `own`, `shared`, borrowed)
- **`escape`** — décisions de promotion stack/arena/shared/heap
- **`exceptions`** — propagation typée via E0005
- **`async`** — frontières et points de suspension
- **`simd`** — succès/échec d'auto-vectorisation
- **`calls`** (en bien meilleur que générique) — call graph fiable post-typecheck, avec resolved targets
- **`compare`** — diff HIR avec invariants typés revérifiés

Ce qui reste utile mais moins différenciant : `tree`, `docs`, `dups`, `hotzones` (un outil générique pourrait approcher).

### 9.3 Décisions de design à confirmer / trancher

Quelques points laissés ouverts qui méritent une décision explicite avant implémentation :

**D1 — Convention de docstring Axle — tranchée.** Axle documente en blocs `/** … */`
(JSDoc / TS-doc), récupérés hors flux de tokens par `axle_lexer::doc_scan` (le lexer les
saute comme tout commentaire bloc ; seuls les runs `///` survivent en
`Token::DocComment`). C'est cette route que la référence d'API et le hover LSP empruntent
déjà.

**D2 — Module-level doc.** Il n'y a pas d'équivalent de `//!` : `doc_scan` rattache un
bloc à la déclaration qui le suit immédiatement (seul du blanc peut s'intercaler). Un doc
de module demanderait donc une convention à créer, pas seulement une présentation à
choisir.

**D3 — `--allow-bodies` dans scaffold.** Off par défaut (suggéré). Garde la séparation "scaffold = architecture, implémentation = phase suivante".

**D4 — Ordre des fichiers dans le tree-scaffold.** L'ordre déclaré dans le tree-ASCII est-il respecté à l'écriture, ou imposé alphabétique ? Recommandation : respecter l'ordre déclaré, c'est intentionnel quand l'utilisateur le fait.

**D5 — Manifest projet — tranchée.** `axle.toml` existe
(`axle_project::manifest`, `MANIFEST_FILE`), avec les crates membres et leurs
dépendances ; `axle build` / `axle check` acceptent déjà un répertoire de projet. Les
commandes qui veulent un défaut (`scaffold`, `calls --from`, `doc-gen plan`) peuvent le
lire au lieu d'exiger `--from <fn>`.

**D6 — Persistance du HIR sérialisé.** Pour `compare` / `since` / `hotzones`, il faut un cache de HIR par commit. Stocké où (`.axle/cache/hir/<sha>.bin`) et géré comment (LRU, gc) ?

**D7 — Format de docstyle.** Le `project_style` du `pack` vient d'un `.axle/docstyle.toml` ou d'une inférence statistique ? Les deux ?

### 9.4 Codes erreur référencés

Le catalogue vivant est [`.claude/docs/errors/catalogue.md`](../../../docs/errors/catalogue.md).
Une copie ici se périmerait — celle qu'elle remplace l'était : elle listait
`E0281` comme un code vivant, alors que `E0281` et `E0280` ne sont plus que des
**alias hérités** de `E0502` et `E0501` (`axle_diagnostics::ErrorCode::legacy_name`).

---

## Note finale

Cette spec a été construite incrémentalement à partir d'une intuition initiale (coupler git avec un AST/HIR pour LLM) et a évolué vers un véritable écosystème de commandes. Les principes structurants — sortie LLM-first, compilateur sans dépendance LLM, paranoïa sur les écritures, composabilité Unix — sont l'épine dorsale et doivent guider toute extension future.

Le différenciateur stratégique d'Axle ici n'est pas l'existence d'un AST queryable (Rust, TypeScript, etc. en ont), mais **l'exposition des analyses spécifiques au langage** (ownership, escape, exception flow, async, SIMD). Chaque commande de la Famille 2 répond à une question qu'**aucun autre langage ne peut répondre aussi précisément** avec son outillage. C'est là que l'investissement paye et que l'argument "TypeScript ergonomique sans GC" devient opérationnel — pas juste un slogan.
