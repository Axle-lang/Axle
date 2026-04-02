# 📐 Core Rules — Rust & Clean Code

> Règles fondamentales applicables à tout le code du projet. Framework-agnostic.

---

## 1. Ownership & Borrowing

### 1.1 Règles d'Or

```rust
// ❌ INTERDIT — clone() pour esquiver le borrow checker
let data = expensive_struct.clone(); // paresse déguisée
let name = user.name.clone();        // quand une référence suffit

// ✅ OBLIGATOIRE — comprendre pourquoi on clone
// Clone uniquement si :
//   1. La valeur doit vivre plus longtemps que sa source
//   2. On a besoin d'une mutation indépendante
//   3. Cross-thread (Arc<T> ou Send + 'static requis)
fn display_name(user: &User) -> &str { &user.name }   // référence suffit
fn store_name(user: &User) -> String { user.name.clone() } // vit plus longtemps
```

### 1.2 Lifetimes Explicites

```rust
// ❌ AMBIGU — lifetime elision masque l'intention
fn first_word(s: &str) -> &str { ... }

// ✅ EXPLICITE quand plusieurs lifetimes entrent en jeu
fn longest<'a>(x: &'a str, y: &'a str) -> &'a str { ... }

// ✅ STRUCT avec lifetime documentée
struct Important<'a> {
    part: &'a str, // documente que la struct ne survit pas à sa source
}
```

### 1.3 Règles de Mutabilité

```rust
// ❌ mut partout par défaut
let mut config = Config::default();
let mut name = "alice";

// ✅ immutable par défaut, mut uniquement si nécessaire
let config = Config::default();
let mut counter = 0; // mutation justifiée
```

---

## 2. Gestion des Erreurs

### 2.1 Result<T, E> Obligatoire — Jamais de unwrap() en prod

```rust
// ❌ CRASH GARANTI EN PROD
let file = File::open("config.toml").unwrap();
let n: i32 = "abc".parse().expect("should be a number");

// ✅ Propager avec ?
fn load_config() -> Result<Config, AppError> {
    let content = fs::read_to_string("config.toml")?;
    let config: Config = toml::from_str(&content)?;
    Ok(config)
}
```

### 2.2 AppError Typé — Pas de Box<dyn Error> Anémique

```rust
// ❌ TYPE D'ERREUR TROP VAGUE
fn process(id: &str) -> Result<User, Box<dyn std::error::Error>> { ... }

// ✅ ERREUR DOMAINE TYPÉE (avec thiserror)
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("User not found: {id}")]
    UserNotFound { id: String },

    #[error("Validation failed on field `{field}`: {reason}")]
    ValidationFailed { field: String, reason: String },

    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 2.3 Option<T> — Pas de unwrap(), Pas de if let Imbriqués

```rust
// ❌ CRASH
let name = user.profile.as_ref().unwrap().name.clone();

// ❌ NESTING
if let Some(profile) = &user.profile {
    if let Some(name) = &profile.name {
        // logique enterrée
    }
}

// ✅ CHAÎNAGE
let name = user.profile.as_ref()
    .and_then(|p| p.name.as_deref())
    .unwrap_or("Unknown");

// ✅ EARLY RETURN avec ?  (dans un contexte Option)
fn get_name(user: &User) -> Option<&str> {
    let profile = user.profile.as_ref()?;
    let name = profile.name.as_deref()?;
    Some(name)
}
```

### 2.4 Ne Jamais Avaler une Erreur

```rust
// ❌ ERREUR SILENCIEUSE
let _ = send_notification(user_id);

// ✅ FIRE-AND-FORGET DOCUMENTÉ
if let Err(e) = send_notification(user_id) {
    tracing::warn!("Notification failed (non-critical): {:?}", e);
}

// ✅ OU SPAWN EXPLICITE
tokio::spawn(async move {
    if let Err(e) = send_analytics(event).await {
        tracing::warn!("Analytics dropped: {:?}", e);
    }
});
```

### 2.5 Sécurité des Erreurs Côté Client

```rust
// ❌ EXPOSITION DE DÉTAILS INTERNES
HttpResponse::InternalServerError().json(json!({ "error": format!("{:?}", e) }));

// ✅ MESSAGE GÉNÉRIQUE — log côté serveur uniquement
tracing::error!(error = ?e, request_id = %req_id, "Unhandled error");
HttpResponse::InternalServerError().json(json!({ "error": "Internal server error" }));
```

---

## 3. Typage & Structs

### 3.1 Newtype Pattern — Pas de Primitives Nues

```rust
// ❌ CONFUSION GARANTIE
fn transfer(from: u64, to: u64, amount: u64) { ... }
transfer(user_id, account_id, amount); // ordre inversé = bug silencieux

// ✅ NEWTYPE
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UserId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountId(u64);

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Cents(u64);

fn transfer(from: AccountId, to: AccountId, amount: Cents) { ... }
```

### 3.2 Builder Pattern pour les Structs Complexes

```rust
// ❌ TROP DE PARAMÈTRES
fn create_user(name: &str, email: &str, role: Role,
               dept: &str, manager_id: Option<UserId>) -> User { ... }

// ✅ BUILDER (avec derive_builder ou manuel)
let user = UserBuilder::default()
    .name("Alice")
    .email("alice@example.com")
    .role(Role::Admin)
    .build()?;
```

### 3.3 Enums Exhaustives — Pas de _ Catch-All Prématuré

```rust
// ❌ MATCH INCOMPLET
match status {
    Status::Active => handle_active(),
    _ => {} // nouveaux variants silencieusement ignorés
}

// ✅ EXHAUSTIF — le compilateur protège des oublis
match status {
    Status::Active   => handle_active(),
    Status::Pending  => handle_pending(),
    Status::Archived => handle_archived(),
}
```

### 3.4 Validation à la Construction — Pas de Struct Invalide

```rust
// ❌ VALIDATION DISSÉMINÉE PARTOUT
pub struct Email(pub String); // rien ne garantit que c'est valide

// ✅ INVARIANTS GARANTIS
pub struct Email(String);

impl Email {
    pub fn new(raw: &str) -> Result<Self, AppError> {
        if !raw.contains('@') {
            return Err(AppError::ValidationFailed {
                field: "email".into(),
                reason: "missing @".into(),
            });
        }
        Ok(Self(raw.to_lowercase()))
    }

    pub fn as_str(&self) -> &str { &self.0 }
}
```

---

## 4. Naming Conventions

### 4.1 Variables & Fonctions

| Type | Convention | Exemple |
|------|------------|---------|
| Variables | snake_case | `user_name`, `is_active` |
| Constantes | SCREAMING_SNAKE | `MAX_RETRY_COUNT`, `API_BASE_URL` |
| Fonctions | snake_case, verbe-first | `fetch_users`, `validate_input`, `handle_request` |
| Booléens | is/has/can/should prefix | `is_loading`, `has_error`, `can_edit` |
| Lifetimes | courte, descriptive | `'a`, `'conn`, `'req` |

### 4.2 Types

| Type | Convention | Exemple |
|------|------------|---------|
| Structs | PascalCase | `UserProfile`, `ApiResponse` |
| Enums | PascalCase | `AppError`, `OrderStatus` |
| Traits | PascalCase | `UserRepository`, `Validator` |
| Type aliases | PascalCase | `UserId`, `Result<T>` |

### 4.3 Fichiers & Modules

| Type | Convention | Exemple |
|------|------------|---------|
| Modules | snake_case | `user_service.rs`, `format_date.rs` |
| Répertoires | snake_case | `handlers/`, `domain/` |
| `mod.rs` | Éviter | Préférer `handlers.rs` + `handlers/` |

---

## 5. Clean Code Principles

### 5.1 Single Responsibility

```rust
// ❌ FONCTION FOURRE-TOUT
async fn process_order(order: Order, db: &Db, mailer: &Mailer) {
    // valide, calcule prix, applique réductions,
    // sauvegarde en DB, envoie email, notifie Slack
}

// ✅ RESPONSABILITÉS SÉPARÉES
async fn process_order(order: Order, db: &Db, mailer: &Mailer)
    -> Result<ProcessedOrder, AppError>
{
    let validated = validate_order(&order)?;
    let priced    = calculate_price(&validated)?;
    let final_ord = apply_discounts(priced)?;

    db.save_order(&final_ord).await?;
    notify_order_created(&final_ord, mailer).await?;
    Ok(final_ord)
}
```

### 5.2 Early Returns

```rust
// ❌ NESTING HELL
fn process(user: Option<&User>) {
    if let Some(user) = user {
        if user.is_active {
            if user.has_permission {
                // logique enterrée à 3 niveaux
            }
        }
    }
}

// ✅ EARLY RETURNS
fn process(user: Option<&User>) -> Result<(), AppError> {
    let user = user.ok_or(AppError::UserNotFound { id: "?".into() })?;
    if !user.is_active    { return Err(AppError::UserInactive); }
    if !user.has_permission { return Err(AppError::Forbidden); }

    // logique au niveau 0
    Ok(())
}
```

### 5.3 Fonctions Courtes

- **Max 30-40 lignes** par fonction
- **Max 4 paramètres** (sinon struct de config)
- **Un seul niveau d'abstraction** par fonction

### 5.4 Pas de Magic Values

```rust
// ❌ MAGIC NUMBERS
if status == 1 { ... }
thread::sleep(Duration::from_millis(86_400_000));

// ✅ CONSTANTES NOMMÉES
const STATUS_ACTIVE: u8 = 1;
const ONE_DAY: Duration = Duration::from_secs(24 * 60 * 60);

if status == STATUS_ACTIVE { ... }
thread::sleep(ONE_DAY);
```

---

## 6. Traits & Abstraction

### 6.1 Trait pour les Dépendances Injectées

```rust
// ❌ COUPLAGE FORT — impossible à tester
struct UserService {
    db: PgPool, // couplé à Postgres
}

// ✅ ABSTRACTION PAR TRAIT
#[async_trait]
pub trait UserRepository: Send + Sync {
    async fn find_by_id(&self, id: UserId) -> Result<Option<User>, AppError>;
    async fn create(&self, input: CreateUserInput) -> Result<User, AppError>;
}

struct UserService<R: UserRepository> {
    repo: R,
}
```

### 6.2 Pas de Trait Object Partout

```rust
// ❌ dyn Trait inutile si un seul impl
fn process(repo: &dyn UserRepository) { ... }

// ✅ Générique si connu à la compilation
fn process<R: UserRepository>(repo: &R) { ... }

// ✅ dyn Trait justifié si dispatch dynamique réel
struct Container {
    handlers: Vec<Box<dyn EventHandler>>, // plusieurs implémentations runtime
}
```

### 6.3 Derive Judicieux

```rust
// ✅ Toujours dériver Debug sur les types non-sensibles
#[derive(Debug, Clone, PartialEq)]
pub struct Config { ... }

// ❌ Ne pas dériver Copy sur les types larges
#[derive(Copy, Clone)] // Copy = stack copy implicite
pub struct HugeStruct { data: [u8; 4096] } // INTERDIT
```

---

## 7. Async/Tokio

### 7.1 Pas de block_in_place Sans Raison

```rust
// ❌ BLOQUE LE RUNTIME
let result = tokio::task::block_in_place(|| heavy_sync_op());

// ✅ SPAWN_BLOCKING EXPLICITE
let result = tokio::task::spawn_blocking(|| heavy_sync_op()).await?;
```

### 7.2 Parallélisme Explicite

```rust
// ❌ SÉQUENTIEL INUTILE
let users    = fetch_users().await?;
let products = fetch_products().await?;
let orders   = fetch_orders().await?;

// ✅ PARALLÈLE
let (users, products, orders) = tokio::try_join!(
    fetch_users(),
    fetch_products(),
    fetch_orders()
)?;
```

### 7.3 Timeout Obligatoire sur les I/O Externes

```rust
// ❌ HANG POSSIBLE
let resp = http_client.get(url).send().await?;

// ✅ TIMEOUT EXPLICITE
let resp = tokio::time::timeout(
    Duration::from_secs(10),
    http_client.get(url).send()
).await
 .map_err(|_| AppError::Timeout { url: url.to_string() })??;
```

---

## 8. Sécurité

### 8.1 Règles Non-Négociables

| Règle | Interdit |
|-------|----------|
| Pas de secrets dans le code | `const API_KEY: &str = "sk_live_..."` |
| Pas de format! dans les requêtes SQL | `format!("SELECT * FROM users WHERE id = '{}'", id)` |
| Pas de HTML non sanitisé | `format!("<div>{}</div>", user_input)` |
| Pas de redirect sans validation | `redirect(url)` sans vérification d'origine |
| Pas de stack trace côté client | `json!({"error": format!("{:?}", e)})` |
| `unsafe` documenté et justifié | bloc `unsafe` sans commentaire d'invariants |

### 8.2 Validation Obligatoire

Toute donnée venant de l'extérieur DOIT être validée avant utilisation :

- Request body / JSON → struct typée + `serde` + validators (ex: `validator` crate)
- URL params, query strings → parsing typé via `serde` / `axum::extract`
- Variables d'environnement → `envy` ou parsing explicite avec valeur par défaut
- Réponse d'API externe → désérialisation stricte, pas de `serde_json::Value` nu

### 8.3 unsafe — Protocole Strict

```rust
// ❌ unsafe sans justification
unsafe { *ptr = 42; }

// ✅ unsafe documenté avec invariants
// SAFETY: `ptr` est non-null et aligné, garantis par le contrat de `alloc_buffer()`.
// La durée de vie est bornée par 'a liée à l'allocateur.
unsafe { *ptr = 42; }
```

---

## 9. Immutabilité & Collections

### 9.1 Éviter les Mutations Partagées

```rust
// ❌ MUTATION PARTAGÉE — data race en multi-thread
static mut COUNTER: u64 = 0;

// ✅ ATOMIQUE
static COUNTER: AtomicU64 = AtomicU64::new(0);

// ✅ MUTEX si structure complexe
lazy_static! {
    static ref CACHE: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
}
```

### 9.2 Itérateurs Plutôt que Boucles Impératives

```rust
// ❌ IMPÉRATIF — verbeux, muable
let mut result = Vec::new();
for item in &items {
    if item.is_active {
        result.push(item.name.clone());
    }
}

// ✅ FONCTIONNEL — lisible, immuable
let result: Vec<&str> = items.iter()
    .filter(|i| i.is_active)
    .map(|i| i.name.as_str())
    .collect();
```

---

## 10. Organisation des Modules

Structure recommandée par responsabilité :

```
src/
├── main.rs              // entrypoint uniquement
├── lib.rs               // re-exports publics
│
├── domain/              // L1 — types, erreurs, traits
│   ├── mod.rs
│   ├── errors.rs        // AppError
│   ├── types.rs         // newtypes (UserId, Cents…)
│   └── user.rs          // struct User, trait UserRepository
│
├── application/         // L2 — use cases, services
│   ├── mod.rs
│   └── user_service.rs  // logique métier
│
├── infrastructure/      // L3 — implémentations concrètes
│   ├── mod.rs
│   ├── db/
│   │   └── user_repo.rs // impl UserRepository pour PgPool
│   └── http/
│       └── client.rs
│
└── handlers/            // L4 — HTTP handlers, CLI
    ├── mod.rs
    └── user_handler.rs
```

---

## 11. Commentaires

### 11.1 WHY, Pas WHAT

```rust
// ❌ COMMENTAIRE INUTILE
// Incrémente le compteur
count += 1;

// ✅ EXPLIQUE LE POURQUOI
// Buffer de 10% pour absorber les pics de charge lors du redimensionnement
let buffer_size = (count as f64 * 1.1).ceil() as usize;
```

### 11.2 Doc Comments sur les APIs Publiques

```rust
/// Calcule le prix total TTC en centimes.
///
/// # Arguments
/// * `items`  - Articles du panier
/// * `region` - Code région pour les taxes (`"FR"`, `"BE"`)
///
/// # Errors
/// Retourne [`AppError::UnsupportedRegion`] si la région n'est pas gérée.
///
/// # Example
/// ```
/// let total = calculate_total_price(&cart, "FR")?;
/// assert!(total.0 > 0);
/// ```
pub fn calculate_total_price(items: &[CartItem], region: &str)
    -> Result<Cents, AppError> { ... }
```

---

## Checklist Validation

Avant de commit, vérifie :

- [ ] Pas de `.unwrap()` ou `.expect()` hors tests sans justification commentée
- [ ] Toutes les erreurs propagées avec `?` ou gérées explicitement
- [ ] Pas d'erreur silencieuse (`let _ = ...` sans log)
- [ ] Newtype sur les IDs et primitives sémantiques
- [ ] Match exhaustif sur les enums (pas de `_` prématuré)
- [ ] Fonctions < 40 lignes
- [ ] Pas de magic values
- [ ] Validation de toutes les entrées externes
- [ ] Pas de secret dans le code
- [ ] `unsafe` documenté avec ses invariants
- [ ] Timeout sur les appels I/O externes
- [ ] `clone()` justifié (pas pour esquiver le borrow checker)
- [ ] Noms explicites en snake_case (pas d'abréviations cryptiques)
- [ ] Doc comments sur les `pub` exposés
