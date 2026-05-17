//! Builtin / system / printf / spawn / await dispatcher diagnostics.

/// Builtin name has no entry in the system-call signature
/// table — codegen reached a builtin that sema accepted but
/// the codegen lowering doesn't know.
pub fn no_system_signature(name: impl std::fmt::Display) -> String {
    format!("no system signature for `{}`", name)
}

/// A stdlib system call (`now`, `cwd`, …) was expected to return
/// a typed scalar but the LLVM call site yielded no SSA value.
pub fn system_fn_returned_void(name: impl std::fmt::Display) -> String {
    format!("stdlib system fn `{}` returned void unexpectedly", name)
}

/// BuiltinId indexed past `BUILTIN_NAMES`.
pub fn builtin_id_out_of_range(id: impl std::fmt::Display) -> String {
    format!("BuiltinId({}) not in BUILTIN_NAMES", id)
}

/// `print` / `println` argument has a HIR type the printf
/// dispatcher doesn't recognise.
pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
}

/// `match` arm pattern variant the codegen hasn't implemented.
pub fn match_arm_pattern_unsupported(what: impl std::fmt::Display) -> String {
    format!("match arm pattern — {}", what)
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

/// `await(future, timeout)` — runtime has no
/// `axle_await_with_timeout`; reject rather than silently dropping.
pub fn await_timeout_unsupported() -> String {
    "await with timeout (no runtime support)".to_string()
}
