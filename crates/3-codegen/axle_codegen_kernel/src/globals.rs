//! Module-global definition — the raw inkwell plumbing for declaring
//! LLVM globals, kept out of the back-end's lowerers.
//!
//! Mechanism only: the kernel assembles the global a caller asks for
//! and stamps the linkage / storage class. *Which* globals a back-end
//! needs, and what invariants their contents obey, is the back-end's
//! decision — this module names no Axle concept.

use inkwell::module::Linkage;
use inkwell::types::AnyType;
use inkwell::values::{GlobalValue, UnnamedAddress};
use inkwell::{AddressSpace, ThreadLocalMode};

use crate::builder::sealed::Wraps;
use crate::builder::{Global, IrError, IrResult, Repr, Value};
use crate::ir_module::Module;

/// How a module-scope global relates to the rest of the binary it is linked
/// into. The distinction only exists once a back-end emits several modules into
/// one executable; with one module per binary all three collapse to
/// [`GlobalScope::Module`].
///
/// State is where the choice bites: a global the whole program reads and writes
/// (an allocator cursor, a hash key) must exist once per binary, or the site
/// that writes one slot and the site that reads the other agree on the symbol
/// and disagree on the storage. Read-only data stays `Module` — a duplicate
/// costs bytes the linker can fold and nothing observes which copy it got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GlobalScope {
    /// Private to this module: `internal` linkage, one slot per module. The
    /// default, because one module per binary is the shape every path but a
    /// split binary build takes.
    #[default]
    Module,
    /// This module holds the binary's single definition: `external` linkage,
    /// and the caller installs the initializer.
    BinaryOwner,
    /// The definition lives in another module of the same binary: `external`
    /// linkage and **no** initializer, so the symbol stays a declaration the
    /// linker resolves against the owner.
    BinaryImport,
}

impl GlobalScope {
    /// Whether a global at this scope carries its storage, and so whether the
    /// caller installs an initializer. `false` for
    /// [`GlobalScope::BinaryImport`], where one would turn the declaration into
    /// a second definition.
    pub fn defines_storage(self) -> bool {
        !matches!(self, GlobalScope::BinaryImport)
    }

    pub(crate) fn linkage(self) -> Linkage {
        match self {
            GlobalScope::Module => Linkage::Internal,
            GlobalScope::BinaryOwner | GlobalScope::BinaryImport => Linkage::External,
        }
    }

    /// The thread-local model to stamp, for a global that has one.
    ///
    /// `None` leaves LLVM's choice, already the cheapest for an `internal`
    /// global. The binary-wide scopes name local-exec, because an `external`
    /// thread-local otherwise gets a `__tls_get_addr` call per reference — and
    /// it is sound, since the definition is linked into the executable itself,
    /// never into a shared object loaded later.
    fn tls_model(self) -> Option<ThreadLocalMode> {
        match self {
            GlobalScope::Module => None,
            GlobalScope::BinaryOwner | GlobalScope::BinaryImport => {
                Some(ThreadLocalMode::LocalExecTLSModel)
            }
        }
    }
}

/// Get-or-define a `thread_local` global named `name` of type `ty` at `scope`.
///
/// `thread_local` gives each thread its own storage; [`GlobalScope`] decides
/// whether the slot is private to this module or shared across every module of
/// the binary.
///
/// The caller is responsible for installing an initializer — inkwell
/// leaves a global without one as an external declaration.
///
/// Idempotent, exactly like the sibling
/// [`get_or_create_global`](crate::module::get_or_create_global):
/// a second call for the same `name` returns the global the first created.
/// A plain `add_global` would instead create a *second* global and let LLVM
/// rename it `name.1` — after which the site that reads the first and the
/// site that writes the second address two different thread-local slots,
/// with valid IR and no diagnostic. That is the whole failure this function
/// exists to close, so the get-or-define is not an optimisation.
///
/// At [`GlobalScope::Module`], several modules linked into one binary each get
/// a *distinct* global — the point of `internal` linkage, and rarely what a
/// shared runtime wants. A global holding state the binary shares takes
/// [`GlobalScope::BinaryOwner`] in one module and [`GlobalScope::BinaryImport`]
/// in the rest.
///
/// # Errors
/// [`IrError::Shape`] when `name` already names a global of a different
/// value type, or one without thread-local storage — both are drifts
/// between two sites' idea of the same symbol, and handing back the
/// existing global would silently give the caller a slot it cannot use as
/// it intends (a wrong-typed load, or a slot shared across threads).
pub fn get_or_define_tls_global<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: impl Into<Repr<'ctx>>,
    scope: GlobalScope,
) -> IrResult<Global<'ctx>> {
    let ty = ty.into();
    if let Some(existing) = module.global(name) {
        let existing = existing.llvm();
        if existing.get_value_type() != ty.llvm().as_any_type_enum() {
            return Err(IrError::shape(
                "get_or_define_tls_global: global already created with a different type (drift)",
            ));
        }
        if !existing.is_thread_local() {
            return Err(IrError::shape(
                "get_or_define_tls_global: global already created without thread_local storage (drift)",
            ));
        }
        return Ok(Global::wrap(existing));
    }
    if module.function(name).is_some() {
        return Err(IrError::shape(
            "get_or_define_tls_global: name already held by a function (the global would be renamed)",
        ));
    }
    let g = module
        .llvm()
        .add_global(ty.llvm(), Some(AddressSpace::default()), name);
    g.set_linkage(scope.linkage());
    g.set_thread_local(true);
    if let Some(model) = scope.tls_model() {
        g.set_thread_local_mode(Some(model));
    }
    Ok(Global::wrap(g))
}

/// Define a global whose identity is its **contents**, so the linker may fold
/// every definition holding the same bytes into one.
///
/// Three attributes, and the fold needs all three — which is why they are set
/// together rather than offered separately:
///
/// * `constant` — the contents never change, so a load can be hoisted and the
///   global carries no aliasing question;
/// * `Private` linkage — tighter than `internal`: the symbol-table entry goes
///   away entirely;
/// * `unnamed_addr` — the *address* carries no meaning, which is the one that
///   licenses the fold. Without it, two equal globals must keep two addresses
///   because a program could compare them.
///
/// The initializer is taken here rather than left to the caller, for the same
/// reason the three attributes are set together: a global declared through this
/// door and initialised elsewhere is one whose `constant` claim nothing has yet
/// made true. Setting a subset is reported nowhere — the binary is simply
/// larger, or wrong.
pub fn define_content_addressed<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    init: Value<'ctx>,
) -> Global<'ctx> {
    let global = module.declare_global(name, init.repr());
    global.set_initializer(init);
    mark_content_addressed(global.llvm());
    global
}

/// The three attributes, for a global some other door already built —
/// `FnBuilder::global_string_ptr` builds its own and marks it here.
pub(crate) fn mark_content_addressed(global: GlobalValue<'_>) {
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    global.set_unnamed_address(UnnamedAddress::Global);
}
