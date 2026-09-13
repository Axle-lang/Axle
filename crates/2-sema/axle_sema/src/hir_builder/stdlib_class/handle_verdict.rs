//! What a synthesised stdlib class's instances are.
//!
//! Entry: a class export and the module that declares it. Exit: a
//! [`StdlibClassShape`] — throwable, native `i64` handle (a registry index
//! the Rust side owns), native-but-fieldless, or a body-bearing heap class —
//! the one fact `synthesize` reads to choose between the handle circuit and
//! the struct-alloc path. The verdict and the method table read the metadata
//! the same way, by the k-th occurrence of a qualified name, so an overload
//! set cannot be classified from one entry and dispatched from another.
//!
//! The verdict is settled from the export and the metadata **alone** — never
//! from a lowered field, a registered method or a synthesised parent. That is
//! what this module owes its caller: the shape decides how a *reference* to
//! the class is typed, and a field typed as its own class asks that during
//! `lower_fields`, before any of those exist.

use std::collections::HashMap;

use axle_hir::naming::qualified_method_key;
use axle_hir::stdlib_metadata::HirClassExport;

use crate::hir_builder::ctx::LowerCtx;

/// What a stdlib class's instances are.
///
/// Two questions, and they are not the same one: whether the class has a
/// **native** instance surface decides where its constructor comes from, and
/// whether it is a **handle** decides how a reference to it is typed. Reading
/// one for the other links a call to a `__ctor` no `stdlib.bc` defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StdlibClassShape {
    /// A throwable. It is a heap payload the catch path stores by reference,
    /// and never a handle whatever else it declares.
    Exception,
    /// Instances are `i64` registry handles: a native instance surface, and a
    /// field to hold the handle.
    NativeHandle,
    /// A native instance surface with no field to hold a handle — `Async`,
    /// whose whole surface is `extern "C" fn sleep(self, …)`. It stays off the
    /// `i64` circuit, so a reference to it is an ordinary class reference,
    /// while its constructor is still the native `_new` stub: there is no
    /// compiled `__ctor` for it to link.
    NativeFieldless,
    /// A body-bearing heap class: its ctor and methods are compiled into
    /// `stdlib.bc`, and `new C()` takes the standard struct-alloc path
    /// (`lower_alloc` + `invoke_ctor`).
    RegularHeap,
}

impl StdlibClassShape {
    /// Read the shape off the export.
    ///
    /// The throwable verdict covers the whole `extends` chain, not the
    /// export's own flag alone. A subclass whose blob carried the flag only
    /// on the root would otherwise be laid out as `HirTypeDef::Exception` —
    /// which the catch path stores by reference — *and* put on the `i64`
    /// handle circuit, which types a reference to it as a registry index. Two
    /// answers to "what is an instance of this", with nothing between them to
    /// report. The chain is read off the metadata rather than off a
    /// synthesised parent, because this verdict is needed before any parent
    /// exists.
    pub(super) fn of(
        ctx: &LowerCtx,
        module_path: &str,
        class_name: &str,
        class_export: &HirClassExport,
    ) -> Self {
        if class_export.is_exception || inherits_throwable(ctx, class_export) {
            return Self::Exception;
        }
        if !declares_native_instance_method(ctx, module_path, class_name, class_export) {
            return Self::RegularHeap;
        }
        match class_export.fields.is_empty() {
            true => Self::NativeFieldless,
            false => Self::NativeHandle,
        }
    }

    /// Whether instances ride the `i64` handle circuit.
    pub(super) fn is_handle(self) -> bool {
        matches!(self, Self::NativeHandle)
    }

    /// Whether the constructor is the native `_new` stub rather than a
    /// compiled `__ctor` — true of both native shapes, handle or not.
    pub(super) fn is_native(self) -> bool {
        matches!(self, Self::NativeHandle | Self::NativeFieldless)
    }
}

/// `true` when any ancestor the export names is a throwable.
///
/// `HirClassExport::extends` is the flattened ancestor chain, so one pass
/// over it answers for the whole hierarchy. A name the metadata does not hold
/// is not a throwable — the same answer synthesis reaches for it.
fn inherits_throwable(ctx: &LowerCtx, class_export: &HirClassExport) -> bool {
    class_export.extends.iter().any(|parent| {
        ctx.stdlib_meta
            .find_class_any_module(parent)
            .is_some_and(|(_, c)| c.is_exception)
    })
}

/// `true` when the class declares at least one `extern "C" fn m(self, …)` —
/// the evidence that its instances are native `i64` handles rather than
/// Axle structs.
///
/// A native **instance** declaration *is* the handle receiver ABI: the
/// paired Rust shim takes the `handle : i64` as its first parameter, and
/// `axle_stdlib`'s FFI coherence check fails the build when it does not.
/// A class carrying such a method therefore cannot have struct instances
/// — every call would hand the shim a struct pointer where the registry
/// expects a handle.
///
/// The two rejected discriminators:
///
/// - *"has no compiled body method"* — a pure-Axle façade delegating to a
///   sibling `extern "C" fn …Raw` (an enum-typed `setMethod(m : HttpMethod)`
///   over `setMethodRaw(m : i32)`) is a body method, so it would flip a
///   handle class onto the struct-alloc path and let `new C()` hand
///   codegen an uninitialised handle field. Reading the *native* surface
///   instead is stable under adding a façade. `static fn` bodies are the
///   same trap already realised: `Process` pairs eight native instance
///   methods with two `static fn` delegates.
/// - *the field shape* — a regular class may itself carry a lone
///   `handle : i64` (`FileInputStream` holds its libc `FILE*` there)
///   while every method is a compiled Axle body.
///
/// A `static extern "C" fn` is not evidence either: it takes no receiver
/// (`HttpClient::getAsync`), so it says nothing about how an instance
/// crosses the FFI.
fn declares_native_instance_method(
    ctx: &LowerCtx,
    module_path: &str,
    class_name: &str,
    export: &HirClassExport,
) -> bool {
    // The class's `methods` list names each overload once, in declaration
    // order, and the module's function list carries one entry per overload
    // under the same qualified key, so the k-th declared occurrence of a
    // name is the k-th entry — the reading `register_methods` builds the
    // method table from. A first-match lookup answers for every overload of
    // a name from its first entry, and an `extern "C" fn` instance method
    // declared behind an Axle body of the same name would go unseen.
    let mut seen: HashMap<String, usize> = HashMap::new();
    export.methods.iter().any(|m| {
        let key = qualified_method_key(class_name, m);
        let nth = seen.get(&key).copied().unwrap_or(0);
        let native_instance = ctx
            .stdlib_meta
            .lookup_function_nth(module_path, &key, nth)
            .is_some_and(|f| f.is_native && !f.is_static);
        seen.insert(key, nth + 1);
        native_instance
    })
}
