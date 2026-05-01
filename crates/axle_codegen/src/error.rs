//! Code generation error types.

use axle_diagnostics::Span;

/// Errors that can occur during LLVM code generation.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CodegenError {
    /// Unknown type encountered during code generation.
    #[error("Unknown type: '{type_name}'")]
    UnknownType { type_name: String, span: Span },

    /// Undefined variable reference during code generation.
    #[error("Undefined variable: '{variable_name}'")]
    UndefinedVariable { variable_name: String, span: Span },

    /// Undefined function call during code generation.
    #[error("Undefined function: '{function_name}'")]
    UndefinedFunction { function_name: String, span: Span },

    /// Type mismatch in code generation.
    #[error("Type mismatch: expected '{expected}', found '{found}'")]
    TypeMismatch {
        expected: String,
        found: String,
        span: Span,
    },

    /// Invalid memory operation.
    #[error("Invalid memory operation: {message}")]
    InvalidMemoryOperation { message: String, span: Span },

    /// LLVM IR generation failed.
    #[error("LLVM error: {message}")]
    LlvmError { message: String },

    /// Type mapping failed.
    #[error("Type mapping error: {message}")]
    TypeMappingError { message: String, span: Option<Span> },

    /// Emit module error (unified error for all emission failures).
    #[error("Emit error: {message}")]
    EmitError { message: String },

    /// Invalid dereference operation.
    #[error("Invalid dereference: {message}")]
    InvalidDereference { message: String, span: Span },

    /// Function call returned void but value was expected in expression context.
    #[error("Function call returned void but value expected")]
    VoidValueExpected { span: Span },

    /// Feature not yet supported in this compiler version.
    #[error("Unsupported feature: {feature}")]
    Unsupported { feature: String },

    /// Internal codegen error.
    #[error("Internal codegen error: {message}")]
    Internal { message: String },

    /// A required Axle runtime/stdlib staticlib (`axle_stdlib.lib`,
    /// `axle_runtime.lib`, or their `lib*.a` Unix counterparts) was
    /// not found in any of the searched locations. Surfaced as a
    /// dedicated variant — and detected before the LLVM module is
    /// produced — so the user never sees a misleading
    /// `LLVM error: …` prefix for a missing-file problem.
    #[error(
        "{lib_name} not found.\n\
             Searched (in order):\n\
             {searched}\n\
             Drop {lib_name} next to axle.exe, or set AXLE_LIB_DIR to its folder."
    )]
    RuntimeLibNotFound { lib_name: String, searched: String },
}

impl CodegenError {
    /// Get the error span if available.
    pub fn span(&self) -> Option<Span> {
        match self {
            CodegenError::UnknownType { span, .. }
            | CodegenError::UndefinedVariable { span, .. }
            | CodegenError::UndefinedFunction { span, .. }
            | CodegenError::TypeMismatch { span, .. }
            | CodegenError::InvalidMemoryOperation { span, .. }
            | CodegenError::InvalidDereference { span, .. }
            | CodegenError::VoidValueExpected { span } => Some(*span),
            CodegenError::TypeMappingError { span, .. } => *span,
            CodegenError::LlvmError { .. }
            | CodegenError::EmitError { .. }
            | CodegenError::Unsupported { .. }
            | CodegenError::Internal { .. }
            | CodegenError::RuntimeLibNotFound { .. } => None,
        }
    }

    /// Get an optional hint for fixing the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            CodegenError::UndefinedVariable { variable_name, .. } => Some(format!(
                "Make sure '{}' is declared before use",
                variable_name
            )),
            CodegenError::UndefinedFunction { function_name, .. } => Some(format!(
                "Define function '{}' or import it from a module",
                function_name
            )),
            CodegenError::InvalidMemoryOperation { message, .. } => Some(format!(
                "Memory safety issue: {}. Use proper allocation/deallocation patterns",
                message
            )),
            _ => None,
        }
    }
}

/// Helper to create a `CodegenError::LlvmError` without inline `.to_string()`.
///
/// Reduces boilerplate in `.map_err(|_| llvm_err("message"))` patterns.
pub fn llvm_err(message: impl Into<String>) -> CodegenError {
    CodegenError::LlvmError {
        message: message.into(),
    }
}

/// Helper to create a `CodegenError::EmitError` without inline `.to_string()`.
///
/// Reduces boilerplate in `.map_err(|_| emit_err("message"))` patterns.
pub fn emit_err(message: impl Into<String>) -> CodegenError {
    CodegenError::EmitError {
        message: message.into(),
    }
}

/// Helper to create a `CodegenError::Internal` without inline struct syntax.
///
/// Reduces boilerplate in `.map_err(|_| internal_err("message"))` patterns.
pub fn internal_err(message: impl Into<String>) -> CodegenError {
    CodegenError::Internal {
        message: message.into(),
    }
}

/// Helper to create a `CodegenError::Unsupported` without inline struct
/// syntax. Mirrors [`internal_err`] / [`llvm_err`] / [`emit_err`] — the
/// codegen uses this to signal features the HIR accepts but the
/// backend has not yet lowered (e.g. `try/catch`, lambda capture,
/// `Range<T>`).
pub fn unsupported(feature: impl Into<String>) -> CodegenError {
    CodegenError::Unsupported {
        feature: feature.into(),
    }
}

impl From<inkwell::builder::BuilderError> for CodegenError {
    fn from(e: inkwell::builder::BuilderError) -> Self {
        CodegenError::LlvmError {
            message: e.to_string(),
        }
    }
}

/// Error message templates and builders for repeated diagnostics.
///
/// Production-grade codegen errors should never be "a string written
/// in place twice". Every message that appears more than once, and
/// every structured phrase that weaves a HIR id / symbol name into a
/// fixed template, lives here so renaming the spelling is a single
/// edit and grep stays useful. Prefer `msg::struct_layout_missing(id)`
/// to inline `format!("struct layout for TypeId({}) missing", ty.0)`.
pub mod msg {
    use axle_hir::{FunctionId, MethodId, TypeId};

    /// `struct layout for TypeId(N) missing` — emitted wherever the
    /// codegen needs a user type's struct layout but
    /// `type_mapper.user_type(id)` returned `None` (sema should have
    /// populated it earlier). Appears in allocation / mem /
    /// assignment / decl_types.
    pub fn struct_layout_missing(id: TypeId) -> String {
        format!("struct layout for TypeId({}) missing", id.0)
    }

    /// `unresolved user type TypeId(N)` — similar to [`struct_layout_missing`]
    /// but with the "unresolved" wording the type mapper uses when it
    /// is asked to map a reference to an unknown user type.
    pub fn unresolved_user_type(id: TypeId) -> String {
        format!("unresolved user type TypeId({})", id.0)
    }

    /// `opaque struct for TypeId(N) not registered` — emitted by
    /// `decl_types` when the set-body pass can't find the
    /// pre-declared opaque struct for a class/struct.
    pub fn opaque_struct_missing(kind: &str, id: TypeId) -> String {
        format!("opaque struct for {} TypeId({}) missing", kind, id.0)
    }

    /// `{ctx}: Local(N) not bound` — the LocalId lookup in
    /// `ProgramCodegen::locals` missed. `ctx` names the path that tried
    /// the lookup (`"lvalue"`, `"addr_of"`, `"load"`) so diagnostics
    /// stay distinguishable in the IR dump.
    pub fn local_not_bound(ctx: &str, id: u32) -> String {
        format!("{}: Local({}) not bound", ctx, id)
    }

    /// `{ctx}: Param(N) not bound` — same shape as
    /// [`local_not_bound`] but for `ProgramCodegen::params`.
    pub fn param_not_bound(ctx: &str, id: u32) -> String {
        format!("{}: Param({}) not bound", ctx, id)
    }

    /// `FunctionId(N) not registered` — `ProgramCodegen::functions`
    /// lookup missed. Emitted by `resolve_function`.
    pub fn function_not_registered(id: FunctionId) -> String {
        format!("FunctionId({}) not registered", id.0)
    }

    /// `class TypeId(N) not found` — the class referenced by a
    /// method dispatch isn't present in `HirProgram::types`.
    pub fn class_type_not_found(id: TypeId) -> String {
        format!("class TypeId({}) not found", id.0)
    }

    /// `TypeId(N) is not a class` — the resolved user type entry
    /// isn't a `HirTypeDef::Class` even though a method call
    /// required one.
    pub fn type_id_not_class(id: TypeId) -> String {
        format!("TypeId({}) is not a class", id.0)
    }

    /// `MethodId(M) out of range on class TypeId(C)` — the method
    /// index the caller asked for is past the class's methods vec.
    pub fn method_out_of_range(method: MethodId, class: TypeId) -> String {
        format!(
            "MethodId({}) out of range on class TypeId({})",
            method.0, class.0
        )
    }

    // ── Unique dynamic internal-error templates (one call site each,
    //    kept here so every error string lives in one place). ─────

    /// `no binding for {role} …` — `AbiResolver::resolve_internal`
    /// asked for a role the stdlib metadata doesn't carry.
    pub fn no_abi_binding(role: impl std::fmt::Debug) -> String {
        format!(
            "no binding for {:?} in StdlibMetadata::internal_functions \
             — initialise ProgramCodegen with StdlibMetadata::with_defaults()",
            role
        )
    }

    /// Index lvalue whose receiver isn't a pointer / array.
    pub fn index_lvalue_non_indexable(other: impl std::fmt::Debug) -> String {
        format!("Index lvalue over non-indexable type: {:?}", other)
    }

    /// Index receiver that isn't a pointer / array at all — shared
    /// by the read and write paths through [`super::super::hir_codegen::mem::compute_index_gep`].
    pub fn index_receiver_not_indexable(other: impl std::fmt::Debug) -> String {
        format!("Index receiver is not a pointer or array: {:?}", other)
    }

    /// Stdlib-handle-class lookup returned a non-class `HirTypeDef`.
    pub fn stdlib_handle_not_class(id: TypeId) -> String {
        format!("stdlib handle TypeId({}) is not a class", id.0)
    }

    /// Stdlib handle class's method list is missing the synthetic
    /// `_new` ctor that `stdlib_class::register_synthetic_ctor`
    /// should have appended.
    pub fn stdlib_class_no_new_ctor(class_name: &str) -> String {
        format!(
            "stdlib class `{}` has no `_new` ctor registered on its method list",
            class_name
        )
    }

    /// `throw` operand evaluated to a non-pointer LLVM value.
    pub fn throw_operand_not_pointer(ty: impl std::fmt::Debug) -> String {
        format!(
            "throw operand is not a pointer — got {:?}; sema should have rejected this",
            ty
        )
    }

    /// `free` operand evaluated to a non-pointer LLVM value.
    pub fn free_operand_not_pointer(ty: impl std::fmt::Debug) -> String {
        format!(
            "free operand is not a pointer — got {:?}; sema should have rejected this",
            ty
        )
    }

    /// `super(...)`'s synthesised `self` ParamId missing from
    /// `cg.state.params`.
    pub fn super_self_not_bound(id: impl std::fmt::Display) -> String {
        format!("super(...): self ParamId({}) not bound", id)
    }

    /// `HirCallTarget` variant the codegen doesn't lower yet
    /// (Lambda / Import).
    pub fn call_target_not_implemented(discrim: impl std::fmt::Debug) -> String {
        format!(
            "hir_codegen: call target not yet implemented: {:?}",
            discrim
        )
    }

    // Audit W4.1: factories for the inline `format!` strings the
    // audit's §4.10 inventory called out. Each lives here rather
    // than at the diagnostic site so a future grep
    // `error::msg::*` finds every emitted message in one place.

    /// `spawn` argument's runtime size couldn't be statically
    /// determined for the heap-alloc thunk path.
    pub fn runtime_alloc_size_unknown(ty: impl std::fmt::Debug) -> String {
        format!("cannot compute sizeof({:?}) for runtime alloc", ty)
    }

    /// Runtime allocator (`__axle_alloc`, `__axle_arena_alloc`, …)
    /// returned `void` instead of a pointer.
    pub fn runtime_alloc_void(symbol: impl std::fmt::Display) -> String {
        format!("runtime allocator `{}` returned void", symbol)
    }

    /// Builtin name has no entry in the system-call signature
    /// table — codegen reached a builtin that sema accepted but
    /// the codegen lowering doesn't know.
    pub fn no_system_signature(name: impl std::fmt::Display) -> String {
        format!("no system signature for `{}`", name)
    }

    /// `spawn` future return type is not yet handled by the
    /// thread-runtime widener.
    pub fn spawn_return_type_unsupported(fut_ty: impl std::fmt::Debug) -> String {
        format!("spawn return type not yet supported: {:?}", fut_ty)
    }

    /// `await` produced a result kind the narrower can't unpack.
    pub fn await_cannot_produce(other: impl std::fmt::Debug) -> String {
        format!("await cannot yet produce {:?}", other)
    }

    /// `StringId` overran the program's interned-string table —
    /// HIR / codegen out-of-sync.
    pub fn string_id_out_of_range(id: impl std::fmt::Display) -> String {
        format!("string id {} out of range", id)
    }

    /// String literal contained a NUL the LLVM `CString` wrapper
    /// can't carry.
    pub fn interior_nul_in_string(err: impl std::fmt::Display) -> String {
        format!("interior NUL in string literal: {}", err)
    }

    /// LLVM didn't return a parameter at the index the HIR call
    /// arity claimed — codegen / inkwell out-of-sync.
    pub fn param_index_missing(i: impl std::fmt::Display) -> String {
        format!("param index {} missing on LLVM function", i)
    }

    /// `match` arm pattern variant the codegen hasn't implemented.
    pub fn match_arm_pattern_unsupported(what: impl std::fmt::Display) -> String {
        format!("match arm pattern — {}", what)
    }

    /// LLVM target init failure during codegen bootstrap (rare —
    /// usually means the host LLVM build is broken).
    pub fn llvm_native_target_init(err: impl std::fmt::Display) -> String {
        format!("LLVM native target init failed: {}", err)
    }

    /// `super(...)` invoked in a class whose base class has no
    /// constructor.
    pub fn super_base_no_ctor(base_type_id: impl std::fmt::Display) -> String {
        format!(
            "super(...): base class TypeId({}) has no constructor",
            base_type_id
        )
    }

    /// `print` / `println` argument has a HIR type the printf
    /// dispatcher doesn't recognise.
    pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
        format!("print: unsupported HIR type {:?}", ty)
    }

    /// `this` `ParamId` resolved at sema time but the codegen's
    /// per-function `params` map doesn't carry it. Indicates the
    /// HIR / codegen `current_this` invariants are out of sync.
    pub fn this_param_not_in_map(param_id: impl std::fmt::Display) -> String {
        format!("`this` param id {} not found in params map", param_id)
    }

    /// `?.` safe-field operator applied to a non-pointer field
    /// type. The runtime null guard requires a nullable pointer
    /// receiver; primitive fields go through the normal `.` op.
    pub fn safe_field_non_pointer(inner_llvm: impl std::fmt::Display) -> String {
        format!(
            "`?.` safe field access on non-pointer field type {} — wrap the \
             field in a reference (class / struct pointer) or use the \
             normal `.` operator with an explicit null check",
            inner_llvm
        )
    }

    /// `?.` safe-field receiver lowered to a non-pointer LLVM
    /// value — sema should have caught this before codegen.
    pub fn safe_field_receiver_not_pointer(llvm_ty: impl std::fmt::Debug) -> String {
        format!("safe_field expects a pointer receiver, got {:?}", llvm_ty)
    }

    /// Numeric coercion's source value isn't an int/float when
    /// the target is float — internal type-mapper bug.
    pub fn arith_coerce_non_numeric_for_float(llvm_ty: impl std::fmt::Debug) -> String {
        format!(
            "arith coerce: non-numeric LLVM operand for float target: {:?}",
            llvm_ty
        )
    }

    /// Callee returned `void` while the HIR result type was non-Unit.
    pub fn callee_void_but_non_unit(result_ty: impl std::fmt::Debug) -> String {
        format!(
            "callee returned void but HIR expected non-Unit result type {:?} \
             — sema should have rejected this call",
            result_ty
        )
    }

    /// BuiltinId indexed past `BUILTIN_NAMES`.
    pub fn builtin_id_out_of_range(id: impl std::fmt::Display) -> String {
        format!("BuiltinId({}) not in BUILTIN_NAMES", id)
    }

    /// The two branches of a ternary/if-expr produced different
    /// LLVM types — symptom of a permissive sema path.
    pub fn diamond_type_mismatch(
        then_ty: impl std::fmt::Debug,
        else_ty: impl std::fmt::Debug,
    ) -> String {
        format!(
            "diamond branches produced mismatched LLVM types: {:?} vs {:?}",
            then_ty, else_ty
        )
    }

    /// `IntLiteral` carries a non-integer `HirType`.
    pub fn int_literal_non_integer_type(ty: impl std::fmt::Debug) -> String {
        format!("IntLiteral with non-integer HirType: {:?}", ty)
    }

    /// `FloatLiteral` carries a non-float `HirType`.
    pub fn float_literal_non_float_type(ty: impl std::fmt::Debug) -> String {
        format!("FloatLiteral with non-float HirType: {:?}", ty)
    }

    /// Scoped path references a namespace that isn't an `enum` HIR
    /// type. Associated-constant lowering is a follow-up.
    pub fn scoped_path_not_enum(id: TypeId) -> String {
        format!(
            "ScopedPath namespace TypeId({}) is not an enum (only enum \
             variants are supported as scoped paths)",
            id.0
        )
    }

    /// Scoped path with a variant name that isn't in the enum's
    /// variants list — sema should have rejected this.
    pub fn scoped_path_unknown_variant(name: &str, id: TypeId) -> String {
        format!(
            "ScopedPath variant `{}` not found on enum TypeId({})",
            name, id.0
        )
    }

    // ── Internal invariant violations — phrasing shared across sites.

    pub const HIR_ERROR_REACHED_CODEGEN: &str =
        "HirExprKind::Error reached codegen — sema should have stopped compilation";
    pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
        "HirStmtKind::Error reached codegen — sema should have stopped compilation";
    pub const HIR_TYPE_ERROR_REACHED_CODEGEN: &str =
        "HirType::Error reached codegen — sema should have stopped compilation";
    pub const NO_ENCLOSING_FUNCTION: &str =
        "no enclosing function (builder has no insertion block)";
    pub const SELF_PARAM_MISSING: &str =
        "super(...) called outside a method/ctor — current_this missing";
    pub const ARGV_PARAM_MISSING: &str = "thunk missing argv parameter";

    // ── Unsupported feature templates.

    pub const UNSUPPORTED_TRY_RESOURCES: &str =
        "try-with-resources — RAII-style resource cleanup not yet lowered";
    pub const UNSUPPORTED_UNSET: &str = "unset statement (no defined runtime semantics)";
    pub const UNSUPPORTED_NESTED_TYPE: &str = "nested type declarations (class/struct in fn)";

    /// `for (x of expr)` / `for (x in expr)` where `expr` is not a
    /// `Range<T>` requires the iterator protocol (`expr.iter()`,
    /// `Iterator::next`, `Iterator::done`), which has not yet been
    /// lowered. The previous behaviour silently ran the body
    /// **exactly once** with the loop variable zero-initialised,
    /// producing binaries that "compiled" but didn't honour the
    /// source semantics. Wave 5 of the audit replaces this stub with
    /// real iterator-protocol lowering.
    pub const UNSUPPORTED_FOR_OVER_NON_RANGE: &str =
        "for-of/for-in over a non-Range iterable — iterator protocol \
         lowering is pending; only `for (x of lo..hi)` is currently supported";
    /// `parent as Child` needs a runtime type check — reading child
    /// fields through a parent pointer would land at offsets that
    /// don't exist in the parent layout. Refused until RTTI
    /// lowering (tag slot + typeinfo globals + throw
    /// ClassCastException) lands as a separate feature.
    pub const DOWNCAST_NEEDS_RTTI: &str = "downcast (parent → child) requires runtime type check; \
         RTTI lowering is not yet implemented";

    /// `Reinterpret` only makes sense between same-LLVM-category
    /// values (int↔int, float↔float, ptr↔ptr). Any other shape is a
    /// sema bug — the type checker should have routed to
    /// `IntToFloat` / `FloatToInt` / `Upcast` / `Downcast` instead.
    /// Refusing here surfaces the bug loudly instead of producing
    /// IR with mismatched value/type categories that the LLVM
    /// verifier rejects (or worse, silently UB).
    pub fn reinterpret_type_mismatch(
        got: inkwell::values::BasicValueEnum<'_>,
        expected: inkwell::types::BasicTypeEnum<'_>,
    ) -> String {
        format!(
            "Reinterpret cast across incompatible LLVM categories: \
             got {got:?}, expected {expected:?}. This is a sema bug — \
             reinterpret requires same-category operands. \
             Use IntToFloat / FloatToInt / Upcast / Downcast for \
             cross-category conversions."
        )
    }

    // ── `fill_heap_buffer` invariants — `aggregates::fill_heap_buffer`
    //    uses these for the three internal-bug paths (no enclosing
    //    function, detached BB, and the unsized-element case the
    //    `memset` fast path can hit if a future type lands without a
    //    statically-known size). Centralised here so a future rename
    //    of either helper only edits one site.

    pub const FILL_HEAP_BUFFER_NO_INSERT_BLOCK: &str = "fill_heap_buffer: no insert block";
    pub const FILL_HEAP_BUFFER_DETACHED_BLOCK: &str = "fill_heap_buffer: detached block";
    pub const FILL_HEAP_BUFFER_UNSIZED_ELEMENT: &str =
        "fill_heap_buffer: unsized element type for memset";

    /// Audit P5 maintenance M4: PassManager error messages live
    /// here so the diagnostic-site grep stays clean and the user
    /// sees a stable phrasing across LLVM versions.
    pub fn pass_manager_target_resolution_failed(detail: impl std::fmt::Display) -> String {
        format!("PassManager: failed to resolve target: {}", detail)
    }

    pub fn pass_manager_target_machine_failed() -> &'static str {
        "PassManager: failed to create TargetMachine"
    }

    pub fn pass_manager_pipeline_failed(detail: impl std::fmt::Display) -> String {
        format!("LLVM pass pipeline failed: {}", detail)
    }

    // ── Maintenance ultime — Catégorie A.1 ───────────────────────
    //
    // Phrases jusque-là construites en `format!(...)` au site d'appel
    // (`compiler.rs`, `binary/linker.rs`, `binary/object.rs`). Une
    // factory par site déjà identifié garde la grep monolithique
    // sur ce module, et permet de basculer en `Display` les
    // `{:?}` historiquement appliqués à des erreurs LLVM
    // user-facing.

    /// `Failed to emit binary: <detail>` — wrapper utilisateur quand
    /// `module_to_binary_with_cpu` retourne une erreur qui ne porte
    /// pas déjà son propre wrapper.
    pub fn failed_to_emit_binary(detail: impl std::fmt::Display) -> String {
        format!("Failed to emit binary: {}", detail)
    }

    /// `failed to create <path>: <err>` — directory creation IO error.
    pub fn failed_to_create_dir(
        path: impl std::fmt::Display,
        err: impl std::fmt::Display,
    ) -> String {
        format!("failed to create {}: {}", path, err)
    }

    /// `failed to write <path>: <err>` — file write IO error.
    pub fn failed_to_write_file(
        path: impl std::fmt::Display,
        err: impl std::fmt::Display,
    ) -> String {
        format!("failed to write {}: {}", path, err)
    }

    /// `failed to parse stdlib bitcode: <err>` — invalid `stdlib.bc`.
    pub fn failed_to_parse_stdlib_bitcode(err: impl std::fmt::Display) -> String {
        format!("failed to parse stdlib bitcode: {}", err)
    }

    /// `failed to parse <name>: <err>` — invalid bitcode buffer
    /// (other than the dedicated stdlib path).
    pub fn failed_to_parse_bitcode(
        name: impl std::fmt::Display,
        err: impl std::fmt::Display,
    ) -> String {
        format!("failed to parse {}: {}", name, err)
    }

    /// `llvm-link failed: <err>` — `Module::link_in_module` rejected
    /// the user / stdlib pair.
    pub fn llvm_link_failed(err: impl std::fmt::Display) -> String {
        format!("llvm-link failed: {}", err)
    }

    /// `llvm-link of <name> failed: <err>` — same shape, but for
    /// `merge_bitcodes` where each input has a name.
    pub fn llvm_link_of_failed(
        name: impl std::fmt::Display,
        err: impl std::fmt::Display,
    ) -> String {
        format!("llvm-link of {} failed: {}", name, err)
    }

    /// `Failed to run LLVM linker: <err>` — `Command::spawn` IO error.
    pub fn linker_spawn_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to run LLVM linker: {}", err)
    }

    /// `Linker failed: <stderr>` — non-zero exit from the lld
    /// subprocess.
    pub fn linker_exit_failed(stderr: impl std::fmt::Display) -> String {
        format!("Linker failed: {}", stderr)
    }

    /// `Failed to alias <link> → <target>: <err>` — symlink/copy of
    /// the unversioned `ld.lld` driver alias.
    pub fn linker_alias_failed(
        link: impl std::fmt::Display,
        target: impl std::fmt::Display,
        err: impl std::fmt::Display,
    ) -> String {
        format!("Failed to alias {} → {}: {}", link, target, err)
    }

    /// `Failed to parse LLVM IR: <err>` — `Context::create_module_from_ir`
    /// rejected the IR string in `ir_to_binary`.
    pub fn parse_llvm_ir_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to parse LLVM IR: {}", err)
    }

    /// `Failed to get target: <err>` — `Target::from_triple` for the
    /// triple stamped on the module.
    pub fn target_lookup_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to get target: {}", err)
    }

    /// `Failed to emit object file: <err>` — `TargetMachine::write_to_file`.
    pub fn emit_object_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to emit object file: {}", err)
    }

    /// `Failed to create temp directory: <err>` — base `temp_dir`
    /// creation in `binary::object::create_temp_dir`.
    pub fn temp_dir_create_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to create temp directory: {}", err)
    }

    /// `Failed to create unique temp directory: <err>` — per-process
    /// scratch subdir creation under the base temp dir.
    pub fn unique_temp_dir_create_failed(err: impl std::fmt::Display) -> String {
        format!("Failed to create unique temp directory: {}", err)
    }

    /// `if-expression <name>-branch produced a value but no exit block`
    /// — sema/codegen bug surfaced as Internal, used by both branches
    /// of an if/ternary diamond.
    pub fn diamond_branch_without_exit(branch_name: &str) -> String {
        format!(
            "if-expression {}-branch produced a value but no exit block",
            branch_name
        )
    }
}
