# Analyse Détaillée : Architecture Actuelle d'Axle Sema & Codegen

## 📊 Vue d'ensemble

Le système sémantique et de codegen actuel d'Axle compte **~12,000 lignes** de code réparties en deux crates étroitement couplées :
- **axle_sema** : 3,610 lignes (4 passes de semantic analysis)
- **axle_codegen** : 8,310 lignes (compilation LLVM IR)

---

## 🔴 Problèmes Architecturaux Identifiés

### 1. **Couplage Span-Based (CRITIQUE)**

#### Le Problème
```
TypedProgram produit un HashMap<NodeKey, AxleType>
    ↓
Clés = span.start (byte offset) — FRAGILE !
    ↓
Plusieurs expressions peuvent partager un span identique
    ↓
Collision de types → Bugs silencieux
```

**Exemples de collisions réelles :**
```rust
// type_infer.rs lines 42-45: tentative de mitigation
if should_record {
    self.type_map.insert(NodeKey::new(expr.span.start), ty.clone());
}
```

Le code tente de filtrer (literals, identifiers, appels de fonction), MAIS :
- Les binary ops ont le même span.start que leur opérande gauche
- Les ternary ops écrasent les types des branches
- Les assignments ne sont jamais enregistrées
- Les accès aux fields échouent silencieusement

#### Cascade d'Erreurs
```
Codegen::lookup_expr_type(span.start) → None
    ↓
Fallback silencieux à AxleType::Inferred
    ↓
Génération de code incorrect (mauvais types LLVM)
    ↓
Crash ou comportement indéfini à runtime
```

---

### 2. **Contexte Fragmenté dans Analyzer**

#### État Global Dispersé
```rust
pub struct Analyzer {
    pub(crate) symbol_table: SymbolTable,       // OK
    pub(crate) type_map: HashMap<...>,          // PROBLÈME
    pub(crate) errors: Vec<SemanticError>,      // OK
    pub(crate) current_function_return_type: Option<AxleType>,  // KLUDGE
}
```

**Problèmes :**
- `current_function_return_type` est une simple `Option` — pas de pile !
- Les closures imbriquées écrasent le contexte
- Pas de suivi de la fonction actuelle au-delà du type return
- Les scopes ne savent pas qu'ils appartiennent à une fonction
- Les break/continue ne savent pas pour quelle boucle

---

### 3. **Gestion des Erreurs Bancale**

#### Pattern : Mélange d'Accumulation et d'Early Return
```rust
// type_check.rs line 70
if let Err(e) = self.infer_expr_type(expr) {
    self.errors.extend(e);  // Accumule ET continue ?!
}
Ok(())  // Toujours retourne Ok()
```

**Résultat :**
- Les erreurs sont parfois retournées, parfois accumulées
- Pas de sémantique cohérente
- Les passes ultérieures traitent des états invalides
- Les erreurs en cascade ne sont pas supprimées

---

### 4. **Symbol Table Peu Structurée**

#### Problèmes de Lookup
```rust
// symbol_table.rs lines 123-135
pub fn lookup(&self, name: &str) -> Option<Symbol> {
    let mut scope_idx = Some(self.current_scope_idx);
    while let Some(idx) = scope_idx {
        if let Some(symbol) = self.scopes[idx].symbols.get(name) {
            return Some(symbol.clone());
        }
        scope_idx = self.scopes[idx].parent;
    }
    None
}
```

**Défauts :**
- `lookup_in_current_scope` vs `lookup` — fonctions différentes pour des besoins similaires
- Les champs ne sont pas indexés par type (struct/class)
- `mark_initialized` parcourt les scopes — très inefficace
- Pas de notion de "visibility" (public/private)
- Les imports ne sont pas résolus syntaxiquement

---

### 5. **Inférence de Type Trop Permissive**

#### AxleType::Inferred Utilisé Partout
```rust
// type_infer.rs line 60
ExpressionKind::NullLiteral => Ok(AxleType::Nullable(Box::new(AxleType::Inferred)))
```

**Cascade :**
```
null → Nullable(Inferred)
    ↓
Assignable à TOUT
    ↓
Codegen génère i8* indifféremment
    ↓
Erreurs de type découvertes seulement à runtime
```

**Pires offenseurs :**
- Identifiers mal trouvés → Inferred
- Method calls non résolues → Inferred
- Array access sur types inconnus → Inferred
- Field access → Inferred

---

### 6. **Séparation Faible entre Passes**

#### État Partagé = Couplage Implicite
```rust
// analyzer.rs lines 118-134
pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
    self.collect_declarations(program)?;    // Pass 1
    self.check_types(program)?;             // Pass 2 — Attend Pass 1
    self.infer_types(program)?;             // Pass 3 — Attend Pass 1+2
    self.check_exceptions(program)?;        // Pass 4 — Stub vide
    
    if self.errors.is_empty() {
        Ok(TypedProgram { program: program.clone(), type_map: ... })
    } else {
        Err(std::mem::take(&mut self.errors))
    }
}
```

**Problèmes :**
- Les passes dépendent implicitement les unes des autres
- Pas de "checkpoints" clairs
- Impossible de rejouer une passe après correction
- Les erreurs d'une passe empoisonnent la suivante

---

### 7. **Codegen Mal Intégré à Sema**

#### Mismatch de Responsabilités
```rust
// codegen.rs lines 52-64
pub struct Codegen<'ctx> {
    pub(crate) type_mapper: TypeMapper<'ctx>,
    pub(crate) scope: ScopeStack<'ctx>,
    pub(crate) functions: HashMap<String, FunctionValue<'ctx>>,
    pub(crate) runtime_fns: HashMap<String, FunctionValue<'ctx>>,
    pub(crate) string_constants: HashMap<String, GlobalValue<'ctx>>,
    pub(crate) type_map: HashMap<NodeKey, AxleType>,  // DUPLICATE !
    pub(crate) current_function: Option<FunctionValue<'ctx>>,
    pub(crate) loop_context: Vec<LoopContext<'ctx>>,
    pub(crate) defer_stack: Vec<Vec<DeferAction<'ctx>>>,
    pub(crate) lambda_counter: usize,
}
```

**Duplication :**
- Scope management (axle_sema.SymbolTable vs axle_codegen.ScopeStack)
- Type tracking (axle_sema.type_map vs axle_codegen.type_map)
- Error handling (deux systèmes complètement différents)

---

### 8. **Span Handling Fragile Partout**

#### Problèmes de Source Location
```rust
// Partout dans type_infer.rs, type_check.rs
expr.span          // Peut être 0:0 (dummy span)
stmt.span.start    // Peut être hors limites
v.span             // Peut ne pas correspondre au vrai emplacement

// Pire : les erreurs utilisent ce span qui est parfois incorrect
SemanticError::new(..., stmt.span)
```

**Résultat :**
- Messages d'erreur pointant au mauvais endroit
- Impossible de tracker les dépendances AST
- Débugage difficile

---

## 📋 Détail du Workflow Actuel

```
INPUT: Source Code
  ↓
[LEXER] → Tokens
  ↓
[PARSER] → AST (Program)
  ↓
┌─────────────────────────────────────────────┐
│ SEMANTIC ANALYSIS (axle_sema)               │
├─────────────────────────────────────────────┤
│                                             │
│ PASS 1: Declaration Collection              │
│ ├─ Visit all top-level decls                │
│ ├─ Register in global scope                 │
│ └─ type_map = {} (still empty)              │
│                                             │
│ PASS 2: Type Checking                       │
│ ├─ Type-check function bodies               │
│ ├─ Validate assignments                     │
│ ├─ Check loop/break/continue                │
│ └─ type_map = {span.start → type}           │
│                                             │
│ PASS 3: Type Inference                      │
│ ├─ Infer `auto` variables                   │
│ ├─ Populate type_map for expressions        │
│ └─ Handle method resolution (PARTIAL)       │
│                                             │
│ PASS 4: Exception Checking                  │
│ └─ STUB VIDE                                │
│                                             │
│ OUTPUT: TypedProgram {                      │
│   program: AST (unchanged),                 │
│   type_map: HashMap<NodeKey, AxleType>     │
│ }                                           │
└─────────────────────────────────────────────┘
  ↓
  ✓ Errors ? → Abort compilation
  ↓
┌─────────────────────────────────────────────┐
│ CODE GENERATION (axle_codegen)              │
├─────────────────────────────────────────────┤
│                                             │
│ PASS 0: Declare FFI imports                 │
│                                             │
│ PASS 1: Declare user-defined types          │
│ ├─ Create LLVM struct types                 │
│ └─ type_map copied into codegen             │
│                                             │
│ PASS 2: Declare function signatures         │
│                                             │
│ PASS 3: Generate function bodies            │
│ ├─ Lookup expr type: type_map.get(span)     │
│ ├─ Fallback: Inferred (silencieux!)         │
│ └─ Emit LLVM IR                             │
│                                             │
│ OUTPUT: LLVM Module                         │
└─────────────────────────────────────────────┘
  ↓
[LLVM Backend] → Binary/Object
```

---

## 🔍 Cas d'Erreur Courants Non Gérés

### Cas 1: Accès à Field Non Existant
```axle
struct Point { x : i32 }
let p : Point = ...
let z = p.z;  // MISSING FIELD

// Actuellement :
// - Parser accepte
// - Sema : "maybe valid, mark Inferred"
// - Codegen : "i32 ou pointeur indéfini ?"
// - Runtime : SEGFAULT
```

### Cas 2: Type d'Import Incorrect
```axle
import "non_existent_module";
fn foo() : i32 { return bar(); }  // bar vient du module ?

// Actuellement :
// - Module non chargé
// - Symbol 'bar' undefined → Inferred
// - Codegen cherche LLVM function 'bar'
// - Runtime : fonction non trouvée
```

### Cas 3: Binary Op Type Mismatch
```axle
let x : auto = "hello" + 5;

// Actuellement :
// - Sema détecte ✓
// - Accumule erreur
// - Retourne quand même TypedProgram avec type_map incohérent
// - Codegen génère code avec types mauvais
```

---

## 📈 Statistiques de Coupling

| Aspect | Problème | Gravité |
|--------|----------|---------|
| **Span-based keying** | Collisions, lookups échoués silencieusement | CRITIQUE |
| **State management** | Analyzer mélange contextes globaux/locaux | HAUTE |
| **Error handling** | Accumulation vs early-return incohérente | HAUTE |
| **Symbol resolution** | Pas d'ordre de résolution, pas de cache | MOYENNE |
| **Type inference** | Inferred omniprésent, permet trop | MOYENNE |
| **Pass separation** | Couplage implicite, dépendances cachées | MOYENNE |
| **Codegen integration** | Duplication de state, deux systèmes parallèles | MOYENNE |
| **Span handling** | Spans incorrects, source location imprévisible | BASSE |

---

## 🎯 Root Causes

1. **Évolution organique** : Le système a grandi incrementalement sans refactoring majeur
2. **Absence de type system intermédiaire** : Aucune IR symbolique entre AST et LLVM
3. **Span comme unique clé** : Repose sur un identifiant fragile plutôt que du contexte
4. **Pas de boundary clair** : Sema et Codegen partagent trop de responsabilités
5. **Error handling non-uniforme** : Chaque module gère les erreurs différemment

---

## ✅ Approche Recommandée pour Refactoring

Voir le document **ARCHITECTURE_PROPOSAL.md** pour une solution complète.

**Principes clés :**
1. Introduire une **IR Symbolique Intermédiaire (SMIR)** entre Sema et Codegen
2. Utiliser des **Node IDs** stables au lieu de spans pour les clés
3. Créer un **Context Manager** unifié pour les passes
4. Séparer clairement les passes de sema
5. Éliminer la duplication d'état entre sema et codegen
