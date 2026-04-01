# 06 — CODEGEN LLVM IR (nexus_codegen)

> **Destinataire** : Agent Claude Code
> **Objectif** : Traduire l'AST annoté en LLVM IR via inkwell, puis compiler en binaire natif.
> **Prérequis** : Safety analysis (05) complétée
> **Crate** : `crates/nexus_codegen/`
> **Dépendances** : `inkwell`, `nexus_ast`
> **Estimation** : 4-6 semaines

---

## SOMMAIRE

1. [Architecture du codegen](#1-architecture-du-codegen)
2. [Mapping types Nexus → LLVM](#2-mapping-types-nexus--llvm)
3. [Codegen des fonctions](#3-codegen-des-fonctions)
4. [Codegen des expressions](#4-codegen-des-expressions)
5. [Codegen des statements](#5-codegen-des-statements)
6. [Codegen mémoire (malloc, free, defer)](#6-codegen-mémoire)
7. [Codegen strings](#7-codegen-strings)
8. [Codegen classes et vtable](#8-codegen-classes-et-vtable)
9. [Compilation et linking](#9-compilation-et-linking)
10. [Critères de validation](#10-critères-de-validation)

---

## 1. Architecture du Codegen

### Structure principale

```rust
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::builder::Builder;
use inkwell::values::*;
use inkwell::types::*;

pub struct Codegen<'ctx> {
    context: &'ctx Context,
    module: Module<'ctx>,
    builder: Builder<'ctx>,

    // Tables de lookup
    variables: HashMap<String, PointerValue<'ctx>>,    // Variable → alloca
    functions: HashMap<String, FunctionValue<'ctx>>,    // Nom → LLVM function
    types: HashMap<String, StructType<'ctx>>,           // Type Nexus → LLVM struct
    string_constants: HashMap<String, GlobalValue<'ctx>>,

    // Contexte courant
    current_function: Option<FunctionValue<'ctx>>,
    defer_stack: Vec<Vec<DeferAction<'ctx>>>,           // Stack de defers par scope
}

struct DeferAction<'ctx> {
    kind: DeferKind,
    value: BasicValueEnum<'ctx>,
}

enum DeferKind {
    Free,                    // defer free(ptr)
    FunctionCall(String),    // defer someFunction()
    Destructor,              // defer obj.~destructor()
}

impl<'ctx> Codegen<'ctx> {
    pub fn new(context: &'ctx Context, module_name: &str) -> Self {
        let module = context.create_module(module_name);
        let builder = context.create_builder();
        Self {
            context, module, builder,
            variables: HashMap::new(),
            functions: HashMap::new(),
            types: HashMap::new(),
            string_constants: HashMap::new(),
            current_function: None,
            defer_stack: Vec::new(),
        }
    }

    pub fn compile(mut self, program: &Program) -> Module<'ctx> {
        // 1. Déclarer les fonctions externes (malloc, free, print, etc.)
        self.declare_runtime_functions();

        // 2. Déclarer tous les types (structs, classes)
        for decl in &program.declarations {
            if let DeclarationKind::Struct(s) = &decl.kind {
                self.declare_struct_type(s);
            }
            if let DeclarationKind::Class(c) = &decl.kind {
                self.declare_class_type(c);
            }
        }

        // 3. Déclarer toutes les fonctions (signatures)
        for decl in &program.declarations {
            if let DeclarationKind::Function(f) = &decl.kind {
                self.declare_function(f);
            }
        }

        // 4. Générer le corps de chaque fonction
        for decl in &program.declarations {
            if let DeclarationKind::Function(f) = &decl.kind {
                self.codegen_function(f);
            }
        }

        self.module
    }
}
```

---

## 2. Mapping Types Nexus → LLVM

```rust
fn nexus_type_to_llvm(&self, ty: &NexusType) -> BasicTypeEnum<'ctx> {
    match ty {
        NexusType::I8  => self.context.i8_type().into(),
        NexusType::I16 => self.context.i16_type().into(),
        NexusType::I32 => self.context.i32_type().into(),
        NexusType::I64 => self.context.i64_type().into(),
        NexusType::U8  => self.context.i8_type().into(),   // LLVM ne distingue pas signé/non-signé
        NexusType::U16 => self.context.i16_type().into(),
        NexusType::U32 => self.context.i32_type().into(),
        NexusType::U64 => self.context.i64_type().into(),
        NexusType::F32 => self.context.f32_type().into(),
        NexusType::F64 => self.context.f64_type().into(),
        NexusType::Bool => self.context.bool_type().into(),
        NexusType::Char => self.context.i32_type().into(),  // Unicode codepoint = i32

        NexusType::StringType => {
            // String = { ptr<i8>, i64 length }
            self.context.struct_type(&[
                self.context.ptr_type(AddressSpace::default()).into(),
                self.context.i64_type().into(),
            ], false).into()
        }

        NexusType::Pointer(_) => {
            self.context.ptr_type(AddressSpace::default()).into()  // Opaque pointer (LLVM 15+)
        }

        NexusType::Array { element_type, size: Some(n) } => {
            let elem = self.nexus_type_to_llvm(element_type);
            elem.array_type(*n as u32).into()
        }

        NexusType::Nullable(inner) => {
            // Nullable = { bool has_value, T value }
            // Ou pour les pointeurs : juste le pointeur (null = pas de valeur)
            if matches!(inner.as_ref(), NexusType::Pointer(_)) {
                self.context.ptr_type(AddressSpace::default()).into()
            } else {
                let inner_llvm = self.nexus_type_to_llvm(inner);
                self.context.struct_type(&[
                    self.context.bool_type().into(),
                    inner_llvm,
                ], false).into()
            }
        }

        NexusType::Named { name, .. } => {
            self.types.get(name)
                .expect(&format!("Unknown type: {}", name))
                .clone()
                .into()
        }

        NexusType::Future(inner) => {
            // Future<T> est un handle opaque (implémenté dans le runtime)
            self.context.ptr_type(AddressSpace::default()).into()
        }

        NexusType::Void => unreachable!("Void n'est pas un BasicType"),
        _ => panic!("Unsupported type for LLVM codegen: {:?}", ty),
    }
}

fn nexus_type_to_fn_type(&self, ret: &NexusType, params: &[NexusType]) -> FunctionType<'ctx> {
    let param_types: Vec<BasicMetadataTypeEnum> = params.iter()
        .map(|p| self.nexus_type_to_llvm(p).into())
        .collect();

    if *ret == NexusType::Void {
        self.context.void_type().fn_type(&param_types, false)
    } else {
        self.nexus_type_to_llvm(ret).fn_type(&param_types, false)
    }
}
```

---

## 3. Codegen des Fonctions

```rust
fn declare_function(&mut self, func: &FunctionDecl) {
    let fn_type = self.nexus_type_to_fn_type(&func.return_type, 
        &func.params.iter().map(|p| p.param_type.clone()).collect::<Vec<_>>());
    let function = self.module.add_function(&func.name, fn_type, None);
    self.functions.insert(func.name.clone(), function);
}

fn codegen_function(&mut self, func: &FunctionDecl) {
    let function = *self.functions.get(&func.name).unwrap();
    self.current_function = Some(function);

    // Créer le bloc d'entrée
    let entry = self.context.append_basic_block(function, "entry");
    self.builder.position_at_end(entry);

    // Nouveau scope de variables
    let saved_vars = self.variables.clone();
    self.defer_stack.push(Vec::new());

    // Allouer les paramètres sur la stack et les nommer
    for (i, param) in func.params.iter().enumerate() {
        let param_value = function.get_nth_param(i as u32).unwrap();
        let alloca = self.create_entry_block_alloca(&param.name, &param.param_type);
        self.builder.build_store(alloca, param_value).unwrap();
        self.variables.insert(param.name.clone(), alloca);
    }

    // Générer le body
    self.codegen_block(&func.body);

    // Si la fonction est void et le dernier bloc n'a pas de terminateur → ajouter ret void
    if func.return_type == NexusType::Void {
        let current_block = self.builder.get_insert_block().unwrap();
        if current_block.get_terminator().is_none() {
            // Exécuter les defers avant le return
            self.emit_defers();
            self.builder.build_return(None).unwrap();
        }
    }

    // Restaurer
    self.defer_stack.pop();
    self.variables = saved_vars;
    self.current_function = None;
}

/// Crée une alloca dans le bloc d'entrée (convention LLVM pour les variables locales)
fn create_entry_block_alloca(&self, name: &str, ty: &NexusType) -> PointerValue<'ctx> {
    let function = self.current_function.unwrap();
    let entry = function.get_first_basic_block().unwrap();

    let builder = self.context.create_builder();
    match entry.get_first_instruction() {
        Some(first_instr) => builder.position_before(&first_instr),
        None => builder.position_at_end(entry),
    }

    let llvm_type = self.nexus_type_to_llvm(ty);
    builder.build_alloca(llvm_type, name).unwrap()
}
```

---

## 4. Codegen des Expressions

```rust
fn codegen_expression(&mut self, expr: &Expression) -> BasicValueEnum<'ctx> {
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => {
            self.context.i32_type().const_int(*v as u64, true).into()
        }
        ExpressionKind::FloatLiteral(v) => {
            self.context.f64_type().const_float(*v).into()
        }
        ExpressionKind::BoolLiteral(v) => {
            self.context.bool_type().const_int(*v as u64, false).into()
        }

        ExpressionKind::Identifier(name) => {
            let ptr = self.variables.get(name).expect("Undefined variable in codegen");
            self.builder.build_load(self.nexus_type_to_llvm(&expr.resolved_type.as_ref().unwrap()), *ptr, name).unwrap()
        }

        ExpressionKind::Binary { left, op, right } => {
            let lhs = self.codegen_expression(left);
            let rhs = self.codegen_expression(right);
            self.codegen_binary_op(lhs, op, rhs, &expr.resolved_type.as_ref().unwrap())
        }

        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                let function = *self.functions.get(name).expect("Undefined function");
                let arg_values: Vec<BasicMetadataValueEnum> = args.iter()
                    .map(|a| self.codegen_expression(a).into())
                    .collect();
                self.builder.build_call(function, &arg_values, "call")
                    .unwrap()
                    .try_as_basic_value()
                    .left()
                    .unwrap_or_else(|| self.context.i32_type().const_zero().into())
            } else {
                todo!("Indirect function calls")
            }
        }

        ExpressionKind::Malloc { target_type, count } => {
            let count_val = self.codegen_expression(count);
            let elem_size = self.size_of_type(target_type);
            let total_size = self.builder.build_int_mul(
                count_val.into_int_value(),
                elem_size,
                "total_size"
            ).unwrap();
            let malloc_fn = self.module.get_function("malloc").unwrap();
            self.builder.build_call(malloc_fn, &[total_size.into()], "malloc_result")
                .unwrap()
                .try_as_basic_value()
                .left()
                .unwrap()
        }

        ExpressionKind::AddressOf(inner) => {
            // &x → retourne le pointeur vers x (son alloca)
            if let ExpressionKind::Identifier(name) = &inner.kind {
                let ptr = self.variables.get(name).unwrap();
                (*ptr).into()
            } else {
                panic!("Cannot take address of non-lvalue")
            }
        }

        ExpressionKind::Dereference(inner) => {
            let ptr = self.codegen_expression(inner);
            let inner_type = match &expr.resolved_type {
                Some(t) => self.nexus_type_to_llvm(t),
                None => panic!("Dereference without resolved type"),
            };
            self.builder.build_load(inner_type, ptr.into_pointer_value(), "deref").unwrap()
        }

        ExpressionKind::Spawn(inner) => {
            // spawn expr → appel au runtime thread pool
            // 1. Créer une closure (function pointer + captured vars)
            // 2. Appeler nexus_runtime_spawn(closure)
            // 3. Retourner un Future handle
            let inner_fn = self.codegen_spawn_closure(inner);
            let spawn_fn = self.module.get_function("__nexus_spawn").unwrap();
            self.builder.build_call(spawn_fn, &[inner_fn.into()], "future")
                .unwrap()
                .try_as_basic_value()
                .left()
                .unwrap()
        }

        _ => todo!("Codegen for {:?}", expr.kind),
    }
}

fn codegen_binary_op(&self, lhs: BasicValueEnum<'ctx>, op: &BinaryOp, rhs: BasicValueEnum<'ctx>, result_type: &NexusType) -> BasicValueEnum<'ctx> {
    if is_integer_type(result_type) {
        let l = lhs.into_int_value();
        let r = rhs.into_int_value();
        let result = match op {
            BinaryOp::Add => self.builder.build_int_add(l, r, "add"),
            BinaryOp::Sub => self.builder.build_int_sub(l, r, "sub"),
            BinaryOp::Mul => self.builder.build_int_mul(l, r, "mul"),
            BinaryOp::Div => self.builder.build_int_signed_div(l, r, "div"),
            BinaryOp::Mod => self.builder.build_int_signed_rem(l, r, "mod"),
            BinaryOp::Eq  => return self.builder.build_int_compare(IntPredicate::EQ, l, r, "eq").unwrap().into(),
            BinaryOp::NotEq => return self.builder.build_int_compare(IntPredicate::NE, l, r, "ne").unwrap().into(),
            BinaryOp::Less => return self.builder.build_int_compare(IntPredicate::SLT, l, r, "lt").unwrap().into(),
            BinaryOp::LessEq => return self.builder.build_int_compare(IntPredicate::SLE, l, r, "le").unwrap().into(),
            BinaryOp::Greater => return self.builder.build_int_compare(IntPredicate::SGT, l, r, "gt").unwrap().into(),
            BinaryOp::GreaterEq => return self.builder.build_int_compare(IntPredicate::SGE, l, r, "ge").unwrap().into(),
            BinaryOp::BitAnd => self.builder.build_and(l, r, "and"),
            BinaryOp::BitOr => self.builder.build_or(l, r, "or"),
            BinaryOp::BitXor => self.builder.build_xor(l, r, "xor"),
            BinaryOp::ShiftLeft => self.builder.build_left_shift(l, r, "shl"),
            BinaryOp::ShiftRight => self.builder.build_right_shift(l, r, true, "shr"),
            _ => panic!("Unsupported integer op: {:?}", op),
        };
        result.unwrap().into()
    } else if is_float_type(result_type) {
        let l = lhs.into_float_value();
        let r = rhs.into_float_value();
        let result = match op {
            BinaryOp::Add => self.builder.build_float_add(l, r, "fadd"),
            BinaryOp::Sub => self.builder.build_float_sub(l, r, "fsub"),
            BinaryOp::Mul => self.builder.build_float_mul(l, r, "fmul"),
            BinaryOp::Div => self.builder.build_float_div(l, r, "fdiv"),
            BinaryOp::Mod => self.builder.build_float_rem(l, r, "fmod"),
            _ => panic!("Unsupported float op: {:?}", op),
        };
        result.unwrap().into()
    } else {
        panic!("Unsupported type for binary op")
    }
}
```

---

## 5. Codegen des Statements

```rust
fn codegen_statement(&mut self, stmt: &Statement) {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            let alloca = self.create_entry_block_alloca(&v.name, 
                v.var_type.as_ref().unwrap_or(&NexusType::Inferred));
            if let Some(init) = &v.initializer {
                let value = self.codegen_expression(init);
                self.builder.build_store(alloca, value).unwrap();
            }
            self.variables.insert(v.name.clone(), alloca);
        }

        StatementKind::Return(expr) => {
            self.emit_defers(); // Exécuter tous les defers avant return
            match expr {
                Some(e) => {
                    let value = self.codegen_expression(e);
                    self.builder.build_return(Some(&value)).unwrap();
                }
                None => {
                    self.builder.build_return(None).unwrap();
                }
            }
        }

        StatementKind::If { condition, then_block, else_block, .. } => {
            let cond = self.codegen_expression(condition).into_int_value();
            let function = self.current_function.unwrap();

            let then_bb = self.context.append_basic_block(function, "then");
            let else_bb = self.context.append_basic_block(function, "else");
            let merge_bb = self.context.append_basic_block(function, "merge");

            self.builder.build_conditional_branch(cond, then_bb, else_bb).unwrap();

            // Then
            self.builder.position_at_end(then_bb);
            self.codegen_block(then_block);
            if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
                self.builder.build_unconditional_branch(merge_bb).unwrap();
            }

            // Else
            self.builder.position_at_end(else_bb);
            if let Some(else_blk) = else_block {
                self.codegen_block(else_blk);
            }
            if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
                self.builder.build_unconditional_branch(merge_bb).unwrap();
            }

            self.builder.position_at_end(merge_bb);
        }

        StatementKind::Defer(inner) => {
            // Enregistrer l'action defer — sera exécutée à la sortie du scope
            // On évalue les arguments maintenant mais on exécute plus tard
            // Pour defer free(ptr) : on capture la valeur du pointeur maintenant
            if let StatementKind::Expression(expr) = &inner.kind {
                if let ExpressionKind::FunctionCall { callee, args, .. } = &expr.kind {
                    if let ExpressionKind::Identifier(name) = &callee.kind {
                        if name == "free" && args.len() == 1 {
                            let ptr_val = self.codegen_expression(&args[0]);
                            self.defer_stack.last_mut().unwrap().push(DeferAction {
                                kind: DeferKind::Free,
                                value: ptr_val,
                            });
                            return;
                        }
                    }
                }
            }
            // Defer générique : TODO
        }

        StatementKind::Free(expr) => {
            let ptr = self.codegen_expression(expr);
            let free_fn = self.module.get_function("free").unwrap();
            self.builder.build_call(free_fn, &[ptr.into()], "").unwrap();
        }

        _ => todo!("Codegen for statement: {:?}", stmt.kind),
    }
}

/// Émet tous les defers du scope courant en ordre LIFO
fn emit_defers(&mut self) {
    if let Some(defers) = self.defer_stack.last() {
        for action in defers.iter().rev() { // LIFO
            match &action.kind {
                DeferKind::Free => {
                    let free_fn = self.module.get_function("free").unwrap();
                    self.builder.build_call(free_fn, &[action.value.into()], "").unwrap();
                }
                DeferKind::Destructor => {
                    // TODO: appeler le destructeur
                }
                DeferKind::FunctionCall(name) => {
                    let func = self.module.get_function(name).unwrap();
                    self.builder.build_call(func, &[], "").unwrap();
                }
            }
        }
    }
}
```

---

## 6. Codegen Mémoire

### Fonctions runtime déclarées

```rust
fn declare_runtime_functions(&mut self) {
    let ptr_type = self.context.ptr_type(AddressSpace::default());
    let i64_type = self.context.i64_type();
    let void_type = self.context.void_type();

    // malloc
    let malloc_type = ptr_type.fn_type(&[i64_type.into()], false);
    self.module.add_function("malloc", malloc_type, Some(Linkage::External));

    // free
    let free_type = void_type.fn_type(&[ptr_type.into()], false);
    self.module.add_function("free", free_type, Some(Linkage::External));

    // memcpy
    let memcpy_type = ptr_type.fn_type(&[ptr_type.into(), ptr_type.into(), i64_type.into()], false);
    self.module.add_function("memcpy", memcpy_type, Some(Linkage::External));

    // memset
    let memset_type = ptr_type.fn_type(&[ptr_type.into(), self.context.i32_type().into(), i64_type.into()], false);
    self.module.add_function("memset", memset_type, Some(Linkage::External));

    // print (runtime Nexus)
    let print_type = void_type.fn_type(&[ptr_type.into()], false);
    self.module.add_function("__nexus_print", print_type, Some(Linkage::External));

    // spawn (runtime Nexus)
    let spawn_type = ptr_type.fn_type(&[ptr_type.into()], false);
    self.module.add_function("__nexus_spawn", spawn_type, Some(Linkage::External));
}
```

---

## 7. Codegen Strings

### Représentation

```
String = { ptr data, i64 length }
```

### String literals

```rust
fn codegen_string_literal(&mut self, s: &str) -> BasicValueEnum<'ctx> {
    // Créer une constante globale
    if let Some(global) = self.string_constants.get(s) {
        return global.as_pointer_value().into();
    }

    let bytes = s.as_bytes();
    let array_type = self.context.i8_type().array_type(bytes.len() as u32 + 1); // +1 pour \0
    let global = self.module.add_global(array_type, None, &format!(".str.{}", self.string_constants.len()));
    global.set_initializer(&self.context.const_string(bytes, true));
    global.set_constant(true);

    self.string_constants.insert(s.to_string(), global);

    // Retourner un struct { ptr, len }
    let string_struct = self.context.struct_type(&[
        self.context.ptr_type(AddressSpace::default()).into(),
        self.context.i64_type().into(),
    ], false);

    let ptr = global.as_pointer_value();
    let len = self.context.i64_type().const_int(bytes.len() as u64, false);

    string_struct.const_named_struct(&[ptr.into(), len.into()]).into()
}
```

---

## 8. Codegen Classes et VTable

### Layout mémoire d'un objet

```
Objet en mémoire :
┌──────────────┐
│ vtable_ptr   │  → pointe vers la VTable de la classe
├──────────────┤
│ field_1      │
│ field_2      │
│ ...          │
└──────────────┘

VTable :
┌──────────────┐
│ destructor   │  → pointeur vers ~destructor()
│ method_1     │  → pointeur vers method_1()
│ method_2     │  → pointeur vers method_2()
└──────────────┘
```

```rust
fn declare_class_type(&mut self, class: &ClassDecl) {
    // 1. Créer le type struct LLVM pour l'objet
    let mut field_types: Vec<BasicTypeEnum> = Vec::new();

    // Premier champ : vtable pointer
    field_types.push(self.context.ptr_type(AddressSpace::default()).into());

    // Champs de la classe
    for member in &class.members {
        if let ClassMember::Field(f) = member {
            field_types.push(self.nexus_type_to_llvm(&f.field_type));
        }
    }

    let struct_type = self.context.opaque_struct_type(&class.name);
    struct_type.set_body(&field_types, false);
    self.types.insert(class.name.clone(), struct_type);
}
```

---

## 9. Compilation et Linking

### Depuis LLVM Module vers binaire

```rust
pub fn compile_to_binary(module: &Module, output_path: &str, optimize: bool) -> Result<(), String> {
    // 1. Vérifier le module
    module.verify().map_err(|e| e.to_string())?;

    // 2. Optimisations
    if optimize {
        let pass_manager = PassManager::create(());
        pass_manager.add_instruction_combining_pass();
        pass_manager.add_reassociate_pass();
        pass_manager.add_gvn_pass();
        pass_manager.add_cfg_simplification_pass();
        pass_manager.add_basic_alias_analysis_pass();
        pass_manager.add_promote_memory_to_register_pass();
        pass_manager.run_on(&module);
    }

    // 3. Émettre le fichier objet
    let target_triple = TargetMachine::get_default_triple();
    let target = Target::from_triple(&target_triple).map_err(|e| e.to_string())?;
    let target_machine = target
        .create_target_machine(
            &target_triple,
            "generic",
            "",
            OptimizationLevel::Default,
            RelocMode::Default,
            CodeModel::Default,
        )
        .ok_or("Cannot create target machine")?;

    let object_path = format!("{}.o", output_path);
    target_machine.write_to_file(&module, FileType::Object, Path::new(&object_path))
        .map_err(|e| e.to_string())?;

    // 4. Linker
    let status = std::process::Command::new("cc")
        .args(&[&object_path, "-o", output_path, "-lm", "-lpthread"])
        .status()
        .map_err(|e| e.to_string())?;

    // 5. Cleanup
    std::fs::remove_file(&object_path).ok();

    if status.success() {
        Ok(())
    } else {
        Err("Linking failed".into())
    }
}
```

---

## 10. Critères de Validation

### Cette phase est terminée quand :

- [ ] `nexus build hello.nx -o hello && ./hello` affiche "Hello, Nexus!"
- [ ] Variables i32, i64, f64, bool, string fonctionnent
- [ ] Fonctions avec paramètres et retour fonctionnent
- [ ] if/else génère le bon branching
- [ ] for/while génère les boucles correctes
- [ ] malloc/free génèrent les bons appels
- [ ] defer free() s'exécute en fin de scope (LIFO)
- [ ] Les optimisations LLVM sont appliquées avec --optimize
- [ ] Le binaire est standalone (pas de dépendance Nexus runtime pour le MVP)

### Prochaine étape → `07-CONCURRENCY.md`
