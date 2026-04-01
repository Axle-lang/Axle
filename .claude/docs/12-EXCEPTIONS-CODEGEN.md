# 12 — SYSTÈME D'EXCEPTIONS (détail codegen)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter les exceptions checked de Nexus dans le codegen LLVM : throw, try/catch, propagation, stack unwinding, try-resources.
> **Prérequis** : Codegen basique (06), AST (02), Sema (04)
> **Crate** : `crates/nexus_codegen/` (module `exceptions.rs`)
> **Estimation** : 2-3 semaines

---

## SOMMAIRE

1. [Modèle d'exceptions Nexus](#1-modèle)
2. [Stratégie d'implémentation](#2-stratégie)
3. [Représentation LLVM des exceptions](#3-représentation-llvm)
4. [Codegen throw](#4-codegen-throw)
5. [Codegen try/catch](#5-codegen-trycatch)
6. [Propagation automatique](#6-propagation)
7. [Interaction defer + exceptions](#7-defer-exceptions)
8. [Try-resources](#8-try-resources)
9. [Exception hierarchy](#9-hierarchy)
10. [Tests requis](#10-tests)
11. [Critères de validation](#11-validation)

---

## 1. Modèle d'Exceptions Nexus

### Rappel des règles du langage

```nexus
// 1. Les fonctions DÉCLARENT les exceptions qu'elles peuvent lancer
function readFile(path: string) : string throws IOException { ... }

// 2. L'appelant DOIT soit catch, soit propager (throws)
function process() : void throws IOException {
    var content = readFile("data.txt");  // OK : on propage
}

function main() : void {
    try {
        var content = readFile("data.txt");
    } catch (IOException e) {
        print("Error: ${e.message}");
    }
}

// 3. Le compilateur REFUSE la compilation si une exception n'est ni catchée ni déclarée
function bad() : void {
    readFile("data.txt");  // ❌ ERREUR COMPILE : IOException non gérée
}
```

### Différence avec les autres langages

| Aspect | Nexus | Java | Rust | Go |
|--------|-------|------|------|----|
| Checked | ✅ Oui | ✅ Oui | N/A (Result) | N/A (error) |
| Syntaxe | throw/try/catch | throw/try/catch | ? / match | if err != nil |
| Compile-time | ✅ Vérifié | ✅ Vérifié | ✅ Vérifié | ❌ Non |
| Overhead | Faible (zero-cost happy path) | Moyen (stack trace) | Zero (Result) | Faible |

---

## 2. Stratégie d'Implémentation

### Deux approches possibles

**Approche A : Return-based (recommandée pour v1.0)**
- Chaque fonction qui `throws` retourne en réalité un tagged union : `{ok: T, err: ExceptionPtr}`
- Le `throw` écrit dans la partie err et fait un return
- Le `try/catch` teste le tag après l'appel
- **Avantage** : simple, zero-cost sur le happy path, pas de dépendance aux mécanismes d'unwinding C++
- **Inconvénient** : chaque appel à une fonction throws a un test de branche

**Approche B : LLVM landingpad (C++ style unwinding)**
- Utilise `invoke` + `landingpad` LLVM
- Le `throw` appelle `__cxa_throw` (libunwind)
- Plus complexe, dépend de libgcc/libunwind
- Meilleur pour les exceptions rares (zero-cost si pas d'exception)

**Décision : Approche A (return-based) pour v1.0.** C'est plus simple, plus portable, et Claude Code peut l'implémenter proprement. On pourra migrer vers landingpad en v2.0 si besoin.

---

## 3. Représentation LLVM des Exceptions

### Structure de retour pour les fonctions throws

Une fonction `function foo() : i32 throws IOException` retourne en LLVM :

```llvm
; Résultat = struct { i1 is_error, i32 value, ptr exception }
%FooResult = type { i1, i32, ptr }

define %FooResult @foo() {
    ; Happy path : retourne {false, value, null}
    ; Error path : retourne {true, undef, exception_ptr}
}
```

### Structure d'une exception

```llvm
; Exception = struct { i32 type_id, ptr message, ptr data }
%Exception = type { i32, ptr, ptr }

; Chaque type d'exception a un ID unique (attribué par le compilateur)
; IOException → type_id = 1
; DivisionByZeroException → type_id = 2
; etc.
```

### Représentation Rust dans le codegen

```rust
// crates/nexus_codegen/src/exceptions.rs

/// Identifiant unique pour chaque type d'exception dans le programme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExceptionTypeId(pub u32);

/// Registre de tous les types d'exception déclarés.
pub struct ExceptionRegistry {
    types: HashMap<String, ExceptionTypeId>,
    next_id: u32,
}

impl ExceptionRegistry {
    pub fn new() -> Self {
        let mut reg = Self { types: HashMap::new(), next_id: 1 };
        // Exceptions builtins
        reg.register("Exception");           // Base
        reg.register("IOException");
        reg.register("IndexOutOfBoundsException");
        reg.register("NullPointerException");
        reg.register("DivisionByZeroException");
        reg.register("ChannelClosedException");
        reg.register("CastException");
        reg.register("AssertionException");
        reg
    }

    pub fn register(&mut self, name: &str) -> ExceptionTypeId {
        let id = ExceptionTypeId(self.next_id);
        self.next_id += 1;
        self.types.insert(name.to_string(), id);
        id
    }

    pub fn get_id(&self, name: &str) -> Option<ExceptionTypeId> {
        self.types.get(name).copied()
    }
}
```

---

## 4. Codegen throw

### Source Nexus

```nexus
function divide(a: i32, b: i32) : f64 throws DivisionByZeroException {
    if (b == 0) {
        throw DivisionByZeroException { message: "Division by zero" };
    }
    return a as f64 / b as f64;
}
```

### LLVM IR généré

```llvm
; Type de retour : { is_error, f64_value, exception_ptr }
%DivideResult = type { i1, double, ptr }

define %DivideResult @divide(i32 %a, i32 %b) {
entry:
    %is_zero = icmp eq i32 %b, 0
    br i1 %is_zero, label %throw_block, label %happy_path

throw_block:
    ; Allouer l'exception sur le heap
    %exc_ptr = call ptr @nexus_alloc_exception(i32 2, ptr @.str.divbyzero)
    ; 2 = type_id de DivisionByZeroException
    ; Retourner avec is_error = true
    %err_result = insertvalue %DivideResult undef, i1 true, 0
    %err_result2 = insertvalue %DivideResult %err_result, ptr %exc_ptr, 2
    ret %DivideResult %err_result2

happy_path:
    %a_f64 = sitofp i32 %a to double
    %b_f64 = sitofp i32 %b to double
    %result = fdiv double %a_f64, %b_f64
    ; Retourner avec is_error = false
    %ok_result = insertvalue %DivideResult undef, i1 false, 0
    %ok_result2 = insertvalue %DivideResult %ok_result, double %result, 1
    ret %DivideResult %ok_result2
}

@.str.divbyzero = private constant [17 x i8] c"Division by zero\00"
```

### Runtime helper

```rust
// crates/nexus_runtime/src/exceptions.rs

#[repr(C)]
pub struct NexusException {
    pub type_id: u32,
    pub message: *const u8,
    pub message_len: u64,
    // Plus tard : stack trace, custom fields
}

#[no_mangle]
pub extern "C" fn nexus_alloc_exception(type_id: u32, message: *const u8, msg_len: u64) -> *mut NexusException {
    let exc = Box::new(NexusException { type_id, message, message_len: msg_len });
    Box::into_raw(exc)
}

#[no_mangle]
pub extern "C" fn nexus_free_exception(exc: *mut NexusException) {
    if !exc.is_null() {
        unsafe { let _ = Box::from_raw(exc); }
    }
}
```

### Codegen Rust (inkwell)

```rust
fn codegen_throw(&mut self, exception_expr: &Expression) -> Result<(), CodegenError> {
    // 1. Évaluer les champs de l'exception (message, etc.)
    let message_val = self.codegen_expression(&exception_fields.message)?;

    // 2. Allouer l'exception
    let type_id = self.exception_registry.get_id(&exception_type_name)
        .ok_or(CodegenError::UnknownException(exception_type_name.clone()))?;

    let exc_ptr = self.builder.build_call(
        self.get_runtime_fn("nexus_alloc_exception"),
        &[
            self.i32_type.const_int(type_id.0 as u64, false).into(),
            message_val.into(),
        ],
        "exc_ptr",
    )?.try_as_basic_value().left().unwrap();

    // 3. Construire le résultat erreur
    let result_type = self.get_function_result_type();
    let err_result = self.build_error_result(result_type, exc_ptr)?;

    // 4. Exécuter les defers avant de retourner
    self.codegen_pending_defers()?;

    // 5. Retourner
    self.builder.build_return(Some(&err_result))?;

    Ok(())
}
```

---

## 5. Codegen try/catch

### Source Nexus

```nexus
try {
    var content = readFile("data.txt");
    print(content);
} catch (IOException e) {
    print("IO error: ${e.message}");
} catch (Exception e) {
    print("Unknown error");
}
```

### LLVM IR généré (pseudo)

```llvm
try_block:
    ; Appeler readFile
    %result = call %ReadFileResult @readFile(ptr @.str.path)
    
    ; Extraire le flag is_error
    %is_error = extractvalue %ReadFileResult %result, 0
    br i1 %is_error, label %catch_dispatch, label %try_continue

try_continue:
    ; Happy path : extraire la valeur
    %content = extractvalue %ReadFileResult %result, 1
    call void @print(ptr %content)
    br label %try_end

catch_dispatch:
    ; Extraire le pointeur d'exception
    %exc_ptr = extractvalue %ReadFileResult %result, 2
    %exc_type_id = call i32 @nexus_get_exception_type(ptr %exc_ptr)
    
    ; Switch sur le type
    switch i32 %exc_type_id, label %catch_exception [
        i32 1, label %catch_ioexception    ; IOException = type_id 1
    ]

catch_ioexception:
    ; Bind e = exception
    ; Accéder à e.message
    %msg = call ptr @nexus_get_exception_message(ptr %exc_ptr)
    ; ... print("IO error: ...")
    call void @nexus_free_exception(ptr %exc_ptr)
    br label %try_end

catch_exception:
    ; Catch-all pour Exception
    call void @nexus_free_exception(ptr %exc_ptr)
    br label %try_end

try_end:
    ; Continue le programme
```

### Codegen Rust

```rust
fn codegen_try_catch(&mut self, try_block: &Block, catches: &[CatchClause]) -> Result<(), CodegenError> {
    let function = self.current_function();
    
    let try_continue_bb = self.context.append_basic_block(function, "try.continue");
    let catch_dispatch_bb = self.context.append_basic_block(function, "catch.dispatch");
    let try_end_bb = self.context.append_basic_block(function, "try.end");

    // Codegen le try block
    // Pour chaque appel à une fonction throws dans le try block,
    // on insère un check is_error → branch to catch_dispatch
    self.push_exception_handler(catch_dispatch_bb);
    self.codegen_block(try_block)?;
    self.pop_exception_handler();
    self.builder.build_unconditional_branch(try_end_bb)?;

    // Catch dispatch
    self.builder.position_at_end(catch_dispatch_bb);
    let exc_ptr = self.current_exception_ptr(); // Sauvegardé lors du check is_error
    let type_id = self.builder.build_call(
        self.get_runtime_fn("nexus_get_exception_type"),
        &[exc_ptr.into()],
        "exc_type_id",
    )?.try_as_basic_value().left().unwrap();

    // Créer les basic blocks pour chaque catch
    let mut catch_bbs = vec![];
    let mut default_bb = try_end_bb; // Si pas de catch-all

    for (i, catch) in catches.iter().enumerate() {
        let bb = self.context.append_basic_block(function, &format!("catch.{}", i));
        catch_bbs.push(bb);

        let catch_type_id = self.exception_registry.get_id(&catch.exception_type);
        if catch.exception_type == "Exception" {
            default_bb = bb; // Catch-all
        }
    }

    // Build switch
    let switch_inst = self.builder.build_switch(
        type_id.into_int_value(),
        default_bb,
        &[],
    )?;
    for (i, catch) in catches.iter().enumerate() {
        if let Some(id) = self.exception_registry.get_id(&catch.exception_type) {
            switch_inst.add_case(
                self.i32_type.const_int(id.0 as u64, false),
                catch_bbs[i],
            );
        }
    }

    // Codegen chaque catch block
    for (i, catch) in catches.iter().enumerate() {
        self.builder.position_at_end(catch_bbs[i]);
        
        // Bind la variable exception
        self.declare_local(&catch.variable_name, exc_ptr);
        
        // Codegen le body du catch
        self.codegen_block(&catch.body)?;
        
        // Free l'exception
        self.builder.build_call(
            self.get_runtime_fn("nexus_free_exception"),
            &[exc_ptr.into()],
            "",
        )?;
        
        self.builder.build_unconditional_branch(try_end_bb)?;
    }

    self.builder.position_at_end(try_end_bb);
    Ok(())
}
```

---

## 6. Propagation Automatique

Quand une fonction `throws` est appelée SANS try/catch, et que la fonction appelante aussi `throws`, on propage automatiquement.

### Source

```nexus
function process() : void throws IOException {
    var content = readFile("data.txt");  // readFile throws IOException
    // Pas de try/catch → propagation automatique
}
```

### Codegen

À chaque appel d'une fonction throws (en dehors d'un try), insérer un check :

```rust
fn codegen_call_with_propagation(&mut self, call_result: BasicValueEnum) -> Result<BasicValueEnum, CodegenError> {
    let is_error = self.builder.build_extract_value(
        call_result.into_struct_value(), 0, "is_error"
    )?.into_int_value();

    let propagate_bb = self.context.append_basic_block(self.current_function(), "propagate");
    let continue_bb = self.context.append_basic_block(self.current_function(), "continue");

    self.builder.build_conditional_branch(is_error, propagate_bb, continue_bb)?;

    // Propagate : exécuter les defers, puis retourner l'erreur
    self.builder.position_at_end(propagate_bb);
    self.codegen_pending_defers()?;
    
    let exc_ptr = self.builder.build_extract_value(
        call_result.into_struct_value(), 2, "exc_ptr"
    )?;
    let err_result = self.build_error_result(self.current_function_result_type(), exc_ptr)?;
    self.builder.build_return(Some(&err_result))?;

    // Continue : extraire la valeur
    self.builder.position_at_end(continue_bb);
    let value = self.builder.build_extract_value(
        call_result.into_struct_value(), 1, "value"
    )?;

    Ok(value)
}
```

**Point critique** : les defers doivent s'exécuter AVANT la propagation. Sinon on a des memory leaks.

---

## 7. Interaction Defer + Exceptions

### Règle fondamentale

> Les blocs `defer` s'exécutent TOUJOURS avant de quitter un scope, que ce soit par return normal, throw, ou propagation.

### Implémentation

Le codegen maintient une pile de defers par scope :

```rust
pub struct DeferStack {
    scopes: Vec<Vec<DeferredAction>>,
}

pub struct DeferredAction {
    /// Le code LLVM à exécuter (typiquement un appel à free())
    pub kind: DeferKind,
}

pub enum DeferKind {
    FreePtr { ptr: PointerValue<'ctx> },
    Call { function: FunctionValue<'ctx>, args: Vec<BasicValueEnum<'ctx>> },
    Block { statements: Vec<Statement> },
}

impl DeferStack {
    pub fn push_scope(&mut self) { self.scopes.push(vec![]); }
    
    pub fn pop_scope(&mut self) -> Vec<DeferredAction> {
        self.scopes.pop().unwrap_or_default()
    }

    pub fn add_defer(&mut self, action: DeferredAction) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(action);
        }
    }

    /// Génère le code pour TOUS les defers du scope courant (LIFO)
    pub fn codegen_current_scope_defers(&self, builder: &Builder) {
        if let Some(scope) = self.scopes.last() {
            for action in scope.iter().rev() { // LIFO !
                match &action.kind {
                    DeferKind::FreePtr { ptr } => {
                        builder.build_call(nexus_free, &[(*ptr).into()], "");
                    }
                    DeferKind::Call { function, args } => {
                        builder.build_call(*function, args, "");
                    }
                    _ => {}
                }
            }
        }
    }

    /// Génère le code pour TOUS les defers de TOUS les scopes (pour return/throw)
    pub fn codegen_all_defers(&self, builder: &Builder) {
        for scope in self.scopes.iter().rev() {
            for action in scope.iter().rev() {
                // ... même logique
            }
        }
    }
}
```

### Flux : throw dans un scope avec defers

```nexus
function process() : void throws IOException {
    var buf = malloc<u8>(1024);
    defer free(buf);
    
    var content = readFile("data.txt");  // Peut throw IOException
    // Si readFile throw → defer free(buf) s'exécute AVANT la propagation
}
```

```
1. readFile retourne {is_error: true, exc_ptr: ...}
2. Check is_error → true → branch to propagate
3. propagate block :
   a. Exécuter defer free(buf)
   b. Construire le résultat erreur
   c. return erreur
```

---

## 8. Try-Resources

### Source Nexus

```nexus
try (f: FileHandle = openFile("data.txt", "r"),
     out: FileHandle = openFile("output.txt", "w")) {
    var content = f.read();
    out.write(content);
}
// f.close() et out.close() sont appelés automatiquement
// même si une exception est lancée
```

### Codegen

Équivalent à :

```nexus
var f = openFile("data.txt", "r");
var out = openFile("output.txt", "w");
try {
    var content = f.read();
    out.write(content);
} catch (Exception e) {
    out.close();
    f.close();
    throw e;  // Re-throw
}
out.close();
f.close();
```

```rust
fn codegen_try_resources(&mut self, resources: &[ResourceDecl], body: &Block) -> Result<(), CodegenError> {
    // 1. Initialiser les ressources
    let mut resource_ptrs = vec![];
    for res in resources {
        let value = self.codegen_expression(&res.initializer)?;
        self.declare_local(&res.name, value);
        resource_ptrs.push((res.name.clone(), value));
    }

    // 2. Codegen le body dans un try implicite
    let cleanup_bb = self.context.append_basic_block(self.current_function(), "try_res.cleanup");
    let rethrow_bb = self.context.append_basic_block(self.current_function(), "try_res.rethrow");
    let end_bb = self.context.append_basic_block(self.current_function(), "try_res.end");

    self.push_exception_handler(rethrow_bb);
    self.codegen_block(body)?;
    self.pop_exception_handler();
    self.builder.build_unconditional_branch(cleanup_bb)?;

    // 3. Rethrow : fermer les ressources puis re-throw
    self.builder.position_at_end(rethrow_bb);
    for (name, ptr) in resource_ptrs.iter().rev() {
        self.codegen_method_call(ptr, "close", &[])?;
    }
    // Re-propagate l'exception
    let exc = self.current_exception_ptr();
    let err_result = self.build_error_result(self.current_function_result_type(), exc)?;
    self.builder.build_return(Some(&err_result))?;

    // 4. Cleanup normal : fermer les ressources
    self.builder.position_at_end(cleanup_bb);
    for (name, ptr) in resource_ptrs.iter().rev() {
        self.codegen_method_call(ptr, "close", &[])?;
    }
    self.builder.build_unconditional_branch(end_bb)?;

    self.builder.position_at_end(end_bb);
    Ok(())
}
```

---

## 9. Exception Hierarchy

### Exceptions builtins

```
Exception (base)
├── IOException
│   ├── FileNotFoundException
│   └── PermissionDeniedException
├── IndexOutOfBoundsException
├── NullPointerException
├── DivisionByZeroException
├── CastException
├── ChannelClosedException
├── AssertionException
├── FFIException
├── DatabaseException
├── JsonParseException
└── Base64Exception
```

### Matching dans catch

Le catch `catch (IOException e)` matche aussi `FileNotFoundException` (sous-type).

```rust
fn exception_matches(thrown_id: ExceptionTypeId, caught_type: &str) -> bool {
    if caught_type == "Exception" { return true; } // Catch-all
    // Vérifier la hiérarchie
    let caught_id = self.exception_registry.get_id(caught_type);
    let thrown_ancestors = self.exception_registry.get_ancestors(thrown_id);
    thrown_id == caught_id || thrown_ancestors.contains(&caught_id)
}
```

Dans le codegen switch, on doit lister TOUS les type_ids qui matchent un catch clause :

```llvm
; catch (IOException e) matche IOException (1), FileNotFoundException (10), PermissionDeniedException (11)
switch i32 %exc_type_id, label %catch_all [
    i32 1, label %catch_io
    i32 10, label %catch_io
    i32 11, label %catch_io
]
```

---

## 10. Tests Requis

### Throw et catch basique

```nexus
// test: exception lancée et catchée, output = "caught"
function fail() : void throws IOException {
    throw IOException { message: "test" };
}
function main() : void {
    try { fail(); } catch (IOException e) { print("caught"); }
}
```

### Propagation

```nexus
// test: exception propagée à travers 3 niveaux
function level3() : void throws IOException { throw IOException { message: "deep" }; }
function level2() : void throws IOException { level3(); }
function level1() : void throws IOException { level2(); }
function main() : void {
    try { level1(); } catch (IOException e) { print("caught: ${e.message}"); }
}
// EXPECTED: "caught: deep"
```

### Defer + exception

```nexus
// test: defer s'exécute même si exception
var log = "";
function risky() : void throws IOException {
    defer { log = log + "deferred "; }
    throw IOException { message: "fail" };
}
function main() : void {
    try { risky(); } catch (IOException e) { log = log + "caught"; }
    print(log);
}
// EXPECTED: "deferred caught"
```

### Try-resources

```nexus
// test: ressource fermée automatiquement
class FakeFile implements Closable {
    constructor() { print("opened"); }
    close() : void { print("closed"); }
}
function main() : void {
    try (f: FakeFile = FakeFile()) {
        print("using");
    }
}
// EXPECTED: "opened\nusing\nclosed"
```

### Exception hierarchy

```nexus
// test: FileNotFoundException catchée par catch (IOException e)
function openMissing() : void throws FileNotFoundException {
    throw FileNotFoundException { message: "not found" };
}
function main() : void {
    try { openMissing(); }
    catch (IOException e) { print("io: ${e.message}"); }
}
// EXPECTED: "io: not found"
```

### Compile-fail : exception non gérée

```nexus
// test: DOIT échouer à la compilation
function risky() : void throws IOException { }
function main() : void {
    risky();  // ❌ IOException non catchée et main ne throws pas
}
// EXPECTED_ERROR: Unhandled exception
```

---

## 11. Critères de Validation

- [ ] `throw` crée une exception et retourne un résultat erreur
- [ ] `try/catch` intercepte l'exception par type
- [ ] `catch (Exception e)` matche toutes les exceptions (catch-all)
- [ ] La hiérarchie d'exceptions fonctionne (FileNotFoundException catchée par IOException)
- [ ] La propagation automatique fonctionne (throws remonte sans try)
- [ ] Les `defer` s'exécutent AVANT la propagation d'exception
- [ ] `try-resources` ferme les ressources même si exception
- [ ] Le happy path n'a aucun overhead mesurable (juste un test de branche)
- [ ] Exception non gérée → erreur de compilation (pas un crash runtime)
- [ ] Pas de memory leaks sur les exceptions (free après catch)
- [ ] Tests : 10+ programmes avec exceptions qui compilent et s'exécutent

### Prochaine étape → Module suivant selon le planning
