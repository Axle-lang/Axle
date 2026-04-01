# 13 — STRINGS (représentation interne & codegen)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le type `string` de Nexus : représentation mémoire, opérations, interpolation, conversion, et codegen LLVM.
> **Prérequis** : Codegen basique (06), Runtime (07)
> **Crate** : `crates/nexus_codegen/` (module `strings.rs`) + `crates/nexus_runtime/` (module `string.rs`)
> **Estimation** : 1-2 semaines

---

## SOMMAIRE

1. [Représentation mémoire](#1-représentation)
2. [Runtime : NexusString](#2-runtime)
3. [Opérations sur les strings](#3-opérations)
4. [String interpolation (codegen)](#4-interpolation)
5. [Conversion types → string](#5-conversions)
6. [Codegen LLVM](#6-codegen-llvm)
7. [Littéraux string](#7-littéraux)
8. [Tests requis](#8-tests)
9. [Critères de validation](#9-validation)

---

## 1. Représentation Mémoire

### Structure : Fat pointer (ptr + len + capacity)

```c
// Layout en mémoire
struct NexusString {
    uint8_t* data;     // Pointeur vers les bytes UTF-8
    int64_t  length;   // Nombre de bytes
    int64_t  capacity; // Capacité allouée
    bool     is_owned; // true = heap (doit être free), false = statique/stack
};
```

### En LLVM IR

```llvm
%NexusString = type { ptr, i64, i64, i1 }
; Champ 0 : data pointer
; Champ 1 : length (bytes)
; Champ 2 : capacity
; Champ 3 : is_owned
```

### Encoding : UTF-8

Toutes les strings Nexus sont en UTF-8. `length` est le nombre de **bytes**, pas de caractères. Pour le nombre de caractères Unicode, il faut une fonction `charCount()`.

### Deux catégories de strings

| Type | Allocation | is_owned | Exemple |
|------|-----------|----------|---------|
| Littéral | .rodata (statique) | false | `"hello"` |
| Dynamique | Heap (malloc) | true | Concaténation, interpolation |

---

## 2. Runtime : NexusString

```rust
// crates/nexus_runtime/src/string.rs

#[repr(C)]
pub struct NexusString {
    pub data: *mut u8,
    pub length: i64,
    pub capacity: i64,
    pub is_owned: bool,
}

/// Crée une string depuis un littéral statique (pas d'allocation)
#[no_mangle]
pub extern "C" fn nexus_string_from_literal(data: *const u8, len: i64) -> NexusString {
    NexusString {
        data: data as *mut u8,
        length: len,
        capacity: len,
        is_owned: false,
    }
}

/// Crée une string vide avec capacité
#[no_mangle]
pub extern "C" fn nexus_string_new(capacity: i64) -> NexusString {
    let cap = capacity.max(16) as usize;
    let data = unsafe {
        std::alloc::alloc(std::alloc::Layout::from_size_align(cap, 1).unwrap())
    };
    NexusString {
        data,
        length: 0,
        capacity: cap as i64,
        is_owned: true,
    }
}

/// Concatène deux strings → nouvelle string owned
#[no_mangle]
pub extern "C" fn nexus_string_concat(a: *const NexusString, b: *const NexusString) -> NexusString {
    unsafe {
        let a = &*a;
        let b = &*b;
        let new_len = a.length + b.length;
        let mut result = nexus_string_new(new_len);
        std::ptr::copy_nonoverlapping(a.data, result.data, a.length as usize);
        std::ptr::copy_nonoverlapping(b.data, result.data.add(a.length as usize), b.length as usize);
        result.length = new_len;
        result
    }
}

/// Libère une string owned
#[no_mangle]
pub extern "C" fn nexus_string_free(s: *mut NexusString) {
    unsafe {
        let s = &mut *s;
        if s.is_owned && !s.data.is_null() {
            std::alloc::dealloc(
                s.data,
                std::alloc::Layout::from_size_align(s.capacity as usize, 1).unwrap(),
            );
            s.data = std::ptr::null_mut();
        }
    }
}

/// Compare deux strings
#[no_mangle]
pub extern "C" fn nexus_string_eq(a: *const NexusString, b: *const NexusString) -> bool {
    unsafe {
        let a = &*a;
        let b = &*b;
        if a.length != b.length { return false; }
        std::slice::from_raw_parts(a.data, a.length as usize)
            == std::slice::from_raw_parts(b.data, b.length as usize)
    }
}

/// Longueur en bytes
#[no_mangle]
pub extern "C" fn nexus_string_length(s: *const NexusString) -> i64 {
    unsafe { (*s).length }
}

/// Substring
#[no_mangle]
pub extern "C" fn nexus_string_substring(s: *const NexusString, start: i64, end: i64) -> NexusString {
    unsafe {
        let s = &*s;
        let start = start.max(0).min(s.length) as usize;
        let end = end.max(0).min(s.length) as usize;
        let len = end.saturating_sub(start);
        let mut result = nexus_string_new(len as i64);
        std::ptr::copy_nonoverlapping(s.data.add(start), result.data, len);
        result.length = len as i64;
        result
    }
}

/// Index d'un caractère
#[no_mangle]
pub extern "C" fn nexus_string_index_of(s: *const NexusString, needle: *const NexusString) -> i64 {
    unsafe {
        let s = &*s;
        let n = &*needle;
        let haystack = std::slice::from_raw_parts(s.data, s.length as usize);
        let needle_bytes = std::slice::from_raw_parts(n.data, n.length as usize);
        haystack.windows(needle_bytes.len())
            .position(|w| w == needle_bytes)
            .map(|p| p as i64)
            .unwrap_or(-1)
    }
}

/// Split
#[no_mangle]
pub extern "C" fn nexus_string_split(
    s: *const NexusString, 
    delimiter: *const NexusString,
    out_array: *mut NexusString,
    max_parts: i64,
) -> i64 {
    // Retourne le nombre de parts écrites dans out_array
    // L'appelant doit pré-allouer out_array
    unsafe {
        let s_slice = std::slice::from_raw_parts((*s).data, (*s).length as usize);
        let d_slice = std::slice::from_raw_parts((*delimiter).data, (*delimiter).length as usize);
        let parts: Vec<&[u8]> = s_slice.split(|_| false) // TODO: proper split
            .collect();
        // ... write parts to out_array
        parts.len() as i64
    }
}

/// Conversion : i64 → string
#[no_mangle]
pub extern "C" fn nexus_i64_to_string(value: i64) -> NexusString {
    let s = value.to_string();
    let bytes = s.as_bytes();
    let mut result = nexus_string_new(bytes.len() as i64);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), result.data, bytes.len());
    }
    result.length = bytes.len() as i64;
    result
}

/// Conversion : f64 → string
#[no_mangle]
pub extern "C" fn nexus_f64_to_string(value: f64) -> NexusString {
    let s = format!("{}", value);
    let bytes = s.as_bytes();
    let mut result = nexus_string_new(bytes.len() as i64);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), result.data, bytes.len());
    }
    result.length = bytes.len() as i64;
    result
}

/// Conversion : bool → string
#[no_mangle]
pub extern "C" fn nexus_bool_to_string(value: bool) -> NexusString {
    let s = if value { "true" } else { "false" };
    nexus_string_from_literal(s.as_ptr(), s.len() as i64)
}
```

---

## 3. Opérations sur les Strings

### API Nexus exposée

```nexus
// Opérateur + : concaténation
var s = "hello" + " " + "world";

// Méthodes built-in (implémentées dans le runtime)
s.length() : i64                          // Nombre de bytes
s.charCount() : i64                       // Nombre de caractères Unicode
s.charAt(index: i64) : char              // Caractère à l'index
s.substring(start: i64, end: i64) : string
s.indexOf(needle: string) : i64          // -1 si pas trouvé
s.contains(needle: string) : bool
s.startsWith(prefix: string) : bool
s.endsWith(suffix: string) : bool
s.toUpperCase() : string
s.toLowerCase() : string
s.trim() : string
s.split(delimiter: string) : ArrayList<string>
s.replace(old: string, new: string) : string
s.repeat(count: i64) : string

// Comparaison
s1 == s2    // Comparaison de contenu (pas de référence)
s1 != s2
```

### Codegen des méthodes string

Le compilateur reconnaît les appels de méthodes sur le type `string` et les traduit en appels runtime :

```rust
fn codegen_string_method_call(
    &mut self,
    string_ptr: PointerValue,
    method_name: &str,
    args: &[BasicValueEnum],
) -> Result<BasicValueEnum, CodegenError> {
    match method_name {
        "length" => {
            self.builder.build_call(
                self.get_runtime_fn("nexus_string_length"),
                &[string_ptr.into()],
                "len",
            )
        }
        "substring" => {
            self.builder.build_call(
                self.get_runtime_fn("nexus_string_substring"),
                &[string_ptr.into(), args[0], args[1]],
                "substr",
            )
        }
        "indexOf" => {
            self.builder.build_call(
                self.get_runtime_fn("nexus_string_index_of"),
                &[string_ptr.into(), args[0]],
                "idx",
            )
        }
        "toUpperCase" => {
            self.builder.build_call(
                self.get_runtime_fn("nexus_string_to_upper"),
                &[string_ptr.into()],
                "upper",
            )
        }
        // ... etc
        _ => Err(CodegenError::NoSuchMethod("string", method_name)),
    }
}
```

---

## 4. String Interpolation (Codegen)

### Source

```nexus
var name = "Alice";
var age = 25;
var msg = "Hello ${name}, age ${age}!";
```

### AST (après parsing)

```
StringInterpolation([
    Literal("Hello "),
    Expression(Identifier("name")),
    Literal(", age "),
    Expression(Identifier("age")),
    Literal("!"),
])
```

### Codegen

La string interpolation est compilée en une série de concaténations :

```rust
fn codegen_string_interpolation(&mut self, parts: &[StringPart]) -> Result<BasicValueEnum, CodegenError> {
    // Stratégie : calculer la taille totale, allouer une fois, copier les morceaux

    // 1. Convertir chaque part en NexusString
    let mut string_parts: Vec<BasicValueEnum> = vec![];
    for part in parts {
        match part {
            StringPart::Literal(s) => {
                let str_val = self.codegen_string_literal(s)?;
                string_parts.push(str_val);
            }
            StringPart::Expression(expr) => {
                let val = self.codegen_expression(expr)?;
                let str_val = self.codegen_to_string(val, &expr.resolved_type)?;
                string_parts.push(str_val);
            }
        }
    }

    // 2. Concaténer en chaîne
    // Optimisation : utiliser un builder plutôt que des concat 2-à-2
    let builder_ptr = self.builder.build_call(
        self.get_runtime_fn("nexus_string_builder_new"),
        &[],
        "sb",
    )?.try_as_basic_value().left().unwrap();

    for part in &string_parts {
        self.builder.build_call(
            self.get_runtime_fn("nexus_string_builder_append"),
            &[builder_ptr.into(), (*part).into()],
            "",
        )?;
    }

    let result = self.builder.build_call(
        self.get_runtime_fn("nexus_string_builder_finish"),
        &[builder_ptr.into()],
        "interpolated",
    )?.try_as_basic_value().left().unwrap();

    Ok(result)
}
```

### StringBuilder Runtime

```rust
// crates/nexus_runtime/src/string_builder.rs

#[repr(C)]
pub struct NexusStringBuilder {
    parts: Vec<(*const u8, i64)>,  // (data_ptr, length) de chaque part
    total_len: i64,
}

#[no_mangle]
pub extern "C" fn nexus_string_builder_new() -> *mut NexusStringBuilder {
    Box::into_raw(Box::new(NexusStringBuilder {
        parts: Vec::new(),
        total_len: 0,
    }))
}

#[no_mangle]
pub extern "C" fn nexus_string_builder_append(sb: *mut NexusStringBuilder, s: *const NexusString) {
    unsafe {
        let sb = &mut *sb;
        let s = &*s;
        sb.parts.push((s.data as *const u8, s.length));
        sb.total_len += s.length;
    }
}

#[no_mangle]
pub extern "C" fn nexus_string_builder_finish(sb: *mut NexusStringBuilder) -> NexusString {
    unsafe {
        let sb = Box::from_raw(sb);
        let mut result = nexus_string_new(sb.total_len);
        let mut offset = 0usize;
        for (data, len) in &sb.parts {
            std::ptr::copy_nonoverlapping(*data, result.data.add(offset), *len as usize);
            offset += *len as usize;
        }
        result.length = sb.total_len;
        result
    }
}
```

---

## 5. Conversions Types → String

### toString() implicite dans l'interpolation

```rust
fn codegen_to_string(&mut self, value: BasicValueEnum, nexus_type: &Option<NexusType>) -> Result<BasicValueEnum, CodegenError> {
    let ty = nexus_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
    match ty {
        NexusType::StringType => Ok(value), // Déjà une string
        NexusType::I8 | NexusType::I16 | NexusType::I32 | NexusType::I64 => {
            // Extend to i64, puis appeler nexus_i64_to_string
            let i64_val = self.builder.build_int_s_extend(value.into_int_value(), self.i64_type, "ext")?;
            self.builder.build_call(self.get_runtime_fn("nexus_i64_to_string"), &[i64_val.into()], "str")
        }
        NexusType::U8 | NexusType::U16 | NexusType::U32 | NexusType::U64 => {
            let i64_val = self.builder.build_int_z_extend(value.into_int_value(), self.i64_type, "ext")?;
            self.builder.build_call(self.get_runtime_fn("nexus_u64_to_string"), &[i64_val.into()], "str")
        }
        NexusType::F32 | NexusType::F64 => {
            let f64_val = if matches!(ty, NexusType::F32) {
                self.builder.build_float_ext(value.into_float_value(), self.f64_type, "ext")?
            } else {
                value.into_float_value()
            };
            self.builder.build_call(self.get_runtime_fn("nexus_f64_to_string"), &[f64_val.into()], "str")
        }
        NexusType::Bool => {
            self.builder.build_call(self.get_runtime_fn("nexus_bool_to_string"), &[value], "str")
        }
        NexusType::Char => {
            self.builder.build_call(self.get_runtime_fn("nexus_char_to_string"), &[value], "str")
        }
        NexusType::Nullable(inner) => {
            // Si null → "null", sinon toString() du inner
            // TODO: branch on null check
            todo!()
        }
        _ => {
            // Pour les types custom, chercher une méthode toString()
            // Si pas de toString(), erreur de compilation
            Err(CodegenError::NoToString(ty.clone()))
        }
    }
}
```

---

## 6. Codegen LLVM

### Littéraux string dans .rodata

```rust
fn codegen_string_literal(&mut self, value: &str) -> Result<BasicValueEnum, CodegenError> {
    let bytes = value.as_bytes();
    
    // Créer une constante globale pour les bytes
    let global_name = self.next_string_id(); // .str.0, .str.1, ...
    let array_type = self.context.i8_type().array_type(bytes.len() as u32);
    let global = self.module.add_global(array_type, None, &global_name);
    global.set_initializer(&self.context.const_string(bytes, false));
    global.set_constant(true);
    global.set_linkage(inkwell::module::Linkage::Private);

    // Construire le NexusString struct {ptr, len, cap, is_owned=false}
    let string_type = self.nexus_string_llvm_type();
    let ptr = self.builder.build_pointer_cast(
        global.as_pointer_value(),
        self.context.ptr_type(inkwell::AddressSpace::default()),
        "str_ptr",
    )?;
    let len = self.i64_type.const_int(bytes.len() as u64, false);
    let is_owned = self.context.bool_type().const_int(0, false); // false = statique

    let string_val = string_type.const_named_struct(&[
        ptr.into(), len.into(), len.into(), is_owned.into(),
    ]);

    // Stocker sur le stack
    let alloca = self.builder.build_alloca(string_type, "str")?;
    self.builder.build_store(alloca, string_val)?;
    Ok(alloca.into())
}
```

### Opérateur + (concaténation)

```rust
fn codegen_string_concat(&mut self, left: BasicValueEnum, right: BasicValueEnum) -> Result<BasicValueEnum, CodegenError> {
    let result = self.builder.build_call(
        self.get_runtime_fn("nexus_string_concat"),
        &[left.into(), right.into()],
        "concat",
    )?.try_as_basic_value().left().unwrap();

    // La string résultante est owned → doit être freed
    // Ajouter au defer stack si nécessaire
    self.track_owned_string(result);

    Ok(result)
}
```

### Gestion mémoire des strings

Les strings owned (résultat de concaténation, interpolation, etc.) doivent être libérées.

**Règle** : les strings locales owned sont automatiquement freed en fin de scope (auto-defer).

```rust
fn track_owned_string(&mut self, string_ptr: BasicValueEnum) {
    // Ajouter un defer free implicite pour cette string
    self.defer_stack.add_defer(DeferredAction {
        kind: DeferKind::Call {
            function: self.get_runtime_fn("nexus_string_free"),
            args: vec![string_ptr],
        },
    });
}
```

---

## 7. Littéraux String

### Cas spéciaux

| Syntaxe | Signification |
|---------|--------------|
| `"hello"` | String simple (UTF-8) |
| `"hello ${x}"` | String interpolation |
| `"line1\nline2"` | Escapes : \n \t \r \\ \" \0 |
| `"unicode \u{1F600}"` | Escape Unicode |

### print() builtin

```rust
fn codegen_print(&mut self, arg: BasicValueEnum) -> Result<(), CodegenError> {
    // arg est un NexusString*
    let data_ptr = self.builder.build_struct_gep(
        self.nexus_string_llvm_type(), arg.into_pointer_value(), 0, "data"
    )?;
    let data = self.builder.build_load(self.ptr_type, data_ptr, "data_val")?;
    
    let length_ptr = self.builder.build_struct_gep(
        self.nexus_string_llvm_type(), arg.into_pointer_value(), 1, "len"
    )?;
    let length = self.builder.build_load(self.i64_type, length_ptr, "len_val")?;

    // Appeler write(1, data, length) + write(1, "\n", 1)
    self.builder.build_call(
        self.get_runtime_fn("nexus_print"),
        &[data.into(), length.into()],
        "",
    )?;
    Ok(())
}
```

---

## 8. Tests Requis

```nexus
// Littéral et longueur
var s = "hello";
assert(s.length() == 5);

// Concaténation
var a = "hello" + " " + "world";
assert(a == "hello world");

// Interpolation
var name = "Alice";
var msg = "Hi ${name}!";
assert(msg == "Hi Alice!");

// Interpolation avec expressions
var x = 42;
var y = "value: ${x + 1}";
assert(y == "value: 43");

// Méthodes
assert("hello".toUpperCase() == "HELLO");
assert("  hello  ".trim() == "hello");
assert("hello".contains("ell") == true);
assert("hello".indexOf("ll") == 2);
assert("hello".substring(1, 4) == "ell");
assert("hello".startsWith("hel") == true);

// Comparaison
assert("abc" == "abc");
assert("abc" != "def");

// Escape sequences
var nl = "line1\nline2";
assert(nl.length() == 11);

// String de nombres
var n = 42;
var s = "${n}";
assert(s == "42");
```

---

## 9. Critères de Validation

- [ ] Littéraux string alloués en .rodata (pas de heap pour les constantes)
- [ ] Concaténation `+` produit une nouvelle string owned
- [ ] Interpolation `"${expr}"` fonctionne avec tous les types primitifs
- [ ] Les strings owned sont automatiquement freed en fin de scope
- [ ] `==` compare le contenu, pas les pointeurs
- [ ] Toutes les méthodes string implémentées (length, substring, indexOf, etc.)
- [ ] print() affiche correctement les strings avec newline
- [ ] Escape sequences (\n, \t, \\, \") fonctionnent
- [ ] Pas de memory leaks sur les strings (valgrind clean)
- [ ] Performance : concaténation de 10,000 strings en < 100ms
