//! [`Module`] — the translation unit a compilation fills, and the symbols it
//! holds.
//!
//! Where [`FnBuilder`](crate::ir::FnBuilder) is the carrier for one function's
//! instructions, this is the carrier for everything that outlives them: the
//! functions and globals the linker will see, the flags the target reads, and
//! the two forms the module leaves in — bitcode, and the text a reader checks.
//!
//! Every accessor below is one a real caller asked for. LLVM's own module
//! carries far more — re-parent a global, walk the use lists — each able to
//! invalidate state a builder or a cache holds; wrapping keeps them out of
//! reach, and erasing a function is offered only behind its use check.

use inkwell::attributes::AttributeLoc;
use inkwell::context::Context as LlvmContext;
use inkwell::module::{FlagBehavior, Linkage as LlvmLinkage, Module as LlvmModule};
use inkwell::values::BasicValue;

use crate::annotate::attributes::{enum_kind_id, AttrKind};
use crate::builder::sealed::Wraps;
use crate::builder::{FnRepr, Function, Global, Repr, Value};

/// How far a symbol's name reaches, and what the linker may do with it.
///
/// The five LLVM linkages this back end emits, out of the dozen LLVM names.
/// The two folding ones are here because the native-IR folds stamp them, and a
/// reader that collapsed them into `External` would answer that a body meant to
/// be discarded is one the linker must keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linkage {
    /// Visible to the linker: a definition another object may call, or a
    /// declaration resolved elsewhere.
    External,
    /// Visible only inside this module, and named in the symbol table — which
    /// is what lets a symbol be internal and still readable in a dump.
    Internal,
    /// Internal, and with no name in the symbol table at all.
    Private,
    /// A body present only for the optimiser to inline; the real definition is
    /// in a linked archive, and nothing is emitted for this copy.
    AvailableExternally,
    /// A definition that *is* emitted, merges with an identical one from
    /// another unit, and is dropped when nothing references it.
    LinkOnceOdr,
    /// Something else LLVM read back — a blob folded in carrying a linkage this
    /// back end never stamps. Named rather than collapsed, so a test asserting
    /// on one of the five above cannot pass on a sixth.
    Other,
}

impl Linkage {
    /// The LLVM spelling. `Other` has none: it exists only as a read-back
    /// answer, and a caller cannot ask for it.
    fn llvm(self) -> LlvmLinkage {
        match self {
            Linkage::External | Linkage::Other => LlvmLinkage::External,
            Linkage::Internal => LlvmLinkage::Internal,
            Linkage::Private => LlvmLinkage::Private,
            Linkage::AvailableExternally => LlvmLinkage::AvailableExternally,
            Linkage::LinkOnceOdr => LlvmLinkage::LinkOnceODR,
        }
    }

    fn of(linkage: LlvmLinkage) -> Self {
        match linkage {
            LlvmLinkage::External => Linkage::External,
            LlvmLinkage::Internal => Linkage::Internal,
            LlvmLinkage::Private => Linkage::Private,
            LlvmLinkage::AvailableExternally => Linkage::AvailableExternally,
            LlvmLinkage::LinkOnceODR => Linkage::LinkOnceOdr,
            LlvmLinkage::Appending
            | LlvmLinkage::Common
            | LlvmLinkage::DLLExport
            | LlvmLinkage::DLLImport
            | LlvmLinkage::ExternalWeak
            | LlvmLinkage::Ghost
            | LlvmLinkage::LinkerPrivate
            | LlvmLinkage::LinkerPrivateWeak
            | LlvmLinkage::LinkOnceAny
            | LlvmLinkage::LinkOnceODRAutoHide
            | LlvmLinkage::WeakAny
            | LlvmLinkage::WeakODR => Linkage::Other,
        }
    }
}

/// One translation unit.
#[derive(Debug)]
pub struct Module<'ctx> {
    llvm: LlvmModule<'ctx>,
}

impl<'ctx> Module<'ctx> {
    /// A fresh, empty module named `name`, living in `ctx`.
    pub(crate) fn open(ctx: &'ctx LlvmContext, name: &str) -> Self {
        Self {
            llvm: ctx.create_module(name),
        }
    }

    /// Adopt a module the kernel itself produced — IR parsed back in.
    pub(crate) fn adopt(module: LlvmModule<'ctx>) -> Self {
        Self { llvm: module }
    }

    /// The module behind the handle, for the kernel's own emission.
    pub(crate) fn llvm(&self) -> &LlvmModule<'ctx> {
        &self.llvm
    }

    /// The function named `name`, or `None` when this module names none.
    #[must_use]
    pub fn function(&self, name: &str) -> Option<Function<'ctx>> {
        self.llvm.get_function(name).map(Function::wrap)
    }

    /// Declare `name` with signature `ty` at `linkage`, unconditionally.
    ///
    /// Two calls with one name give a module two symbols LLVM renames apart,
    /// which is what a synthesised thunk wants and never what an intrinsic
    /// does — [`get_or_declare_fn`](super::get_or_declare_fn) is that
    /// one, and it refuses a second spelling of one signature rather than
    /// declaring it twice.
    pub fn declare_function(
        &self,
        name: &str,
        ty: FnRepr<'ctx>,
        linkage: Option<Linkage>,
    ) -> Function<'ctx> {
        Function::wrap(
            self.llvm
                .add_function(name, ty.llvm(), linkage.map(Linkage::llvm)),
        )
    }

    /// Every function this module declares or defines, in module order.
    pub fn functions(&self) -> impl Iterator<Item = Function<'ctx>> + '_ {
        self.llvm.get_functions().map(Function::wrap)
    }

    /// Give every function this module **defines** the string attribute
    /// `key = value`, leaving one that already carries `key` as it is.
    ///
    /// For an attribute that must hold on every body whatever built it — a
    /// synthesised helper, or a body folded in from a blob compiled elsewhere —
    /// where stamping at each declaration site reaches only the functions that
    /// went through one. A declaration is skipped: the attribute describes a
    /// body, and its definition is another module's.
    pub fn stamp_string_attribute_on_definitions(&self, key: &str, value: &str) {
        for f in self.llvm.get_functions() {
            if f.count_basic_blocks() == 0
                || f.get_string_attribute(AttributeLoc::Function, key)
                    .is_some()
            {
                continue;
            }
            let attr = self.llvm.get_context().create_string_attribute(key, value);
            f.add_attribute(AttributeLoc::Function, attr);
        }
    }

    /// Give every function this module **defines** the zero-payload enum
    /// attribute `kind`, leaving one that already carries it as it is.
    ///
    /// The enum twin of [`Module::stamp_string_attribute_on_definitions`], with
    /// the same contract: a definition is stamped so an attribute that must hold
    /// on every body — a synthesised helper, or one folded in from a blob built
    /// elsewhere — is reached without every declaration site remembering; a
    /// bodyless declaration is skipped because the attribute describes a body
    /// its definition owns elsewhere. Idempotent, so a second stamp over the
    /// same module adds nothing.
    ///
    /// `kind` must name a **function**-position attribute: it is attached at
    /// [`AttributeLoc::Function`], which LLVM rejects for a param- or
    /// return-only kind.
    pub fn stamp_enum_attribute_on_definitions(&self, kind: AttrKind) {
        let kind_id = enum_kind_id(kind);
        for f in self.llvm.get_functions() {
            if f.count_basic_blocks() == 0
                || f.get_enum_attribute(AttributeLoc::Function, kind_id)
                    .is_some()
            {
                continue;
            }
            // Built here rather than through `attributes::kind::enum_attr`, which
            // takes a `&Context`: this module holds the `ContextRef` view, and that
            // is the type `create_enum_attribute` is reached through.
            let attr = self.llvm.get_context().create_enum_attribute(kind_id, 0);
            f.add_attribute(AttributeLoc::Function, attr);
        }
    }

    /// The first function in module order, or `None` for a module with none.
    #[must_use]
    pub fn first_function(&self) -> Option<Function<'ctx>> {
        self.llvm.get_first_function().map(Function::wrap)
    }

    /// The global named `name`, or `None` when this module holds none.
    #[must_use]
    pub fn global(&self, name: &str) -> Option<Global<'ctx>> {
        self.llvm.get_global(name).map(Global::wrap)
    }

    /// Add a global of `ty` named `name`, with no initialiser — a declaration
    /// until the caller installs one.
    pub fn declare_global(&self, name: &str, ty: impl Into<Repr<'ctx>>) -> Global<'ctx> {
        let ty = ty.into();
        Global::wrap(self.llvm.add_global(ty.llvm(), None, name))
    }

    /// Every global this module holds, in module order.
    pub fn globals(&self) -> impl Iterator<Item = Global<'ctx>> + '_ {
        self.llvm.get_globals().map(Global::wrap)
    }

    /// The target triple this module is pinned to.
    ///
    /// Read where a later stage has to build a machine for the module it was
    /// handed and nothing else says which target that is — the object emit,
    /// which may run over a module some other step produced.
    #[must_use]
    pub fn triple(&self) -> String {
        self.llvm
            .get_triple()
            .as_str()
            .to_string_lossy()
            .into_owned()
    }

    /// The data layout this module was pinned to, in LLVM's own spelling.
    ///
    /// What a layout oracle is built from: the sizes and alignments every
    /// address computation in the module already used are the ones this string
    /// describes, so asking anything else would answer about a different target.
    #[must_use]
    pub fn data_layout(&self) -> String {
        self.llvm
            .get_data_layout()
            .as_str()
            .to_string_lossy()
            .into_owned()
    }

    /// `true` when the module declares nothing at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.llvm.get_first_function().is_none() && self.llvm.get_first_global().is_none()
    }

    /// Record `value` under the module flag `name`, unless one is already
    /// recorded.
    ///
    /// LLVM requires module flags to be unique, so a second write of one name
    /// is something `verify()` rejects rather than something it overwrites.
    /// Skipping is what makes the stamp idempotent across the sites that reach
    /// for it.
    pub fn set_flag_once(&self, name: &str, value: impl Into<Value<'ctx>>) {
        if self.llvm.get_flag(name).is_some() {
            return;
        }
        let value = value.into().llvm();
        self.llvm
            .add_basic_value_flag(name, FlagBehavior::Warning, value.as_basic_value_enum());
    }

    /// `true` when the module flag `name` is recorded.
    #[must_use]
    pub fn has_flag(&self, name: &str) -> bool {
        self.llvm.get_flag(name).is_some()
    }

    /// The module contents as bitcode.
    #[must_use]
    pub fn bitcode(&self) -> Vec<u8> {
        self.llvm.write_bitcode_to_memory().as_slice().to_vec()
    }

    /// The module contents as the textual IR a reader checks.
    #[must_use]
    pub fn ir_text(&self) -> String {
        self.llvm.print_to_string().to_string()
    }

    /// `Err` with LLVM's own complaint when the module is not well-formed IR.
    ///
    /// The check that catches invalid-but-linkable shapes — an empty phi, a
    /// block with no terminator — which no later stage reports against the
    /// site that built them.
    pub fn verify(&self) -> Result<(), String> {
        self.llvm
            .verify()
            .map_err(|e| e.to_string_lossy().into_owned())
    }
}

impl<'ctx> Function<'ctx> {
    /// The LLVM calling convention this function is declared with.
    ///
    /// A number rather than a type: the conventions a back end selects are the
    /// target ABI's, and naming them here would be naming a set that grows with
    /// every platform LLVM adds. What matters is that a call site's and its
    /// callee's agree, and a number compares.
    #[must_use]
    pub fn call_convention(self) -> u32 {
        self.llvm().get_call_conventions()
    }

    /// The object-file section this function is placed in, or `None` when it
    /// carries none and the linker's default applies.
    #[must_use]
    pub fn section(self) -> Option<String> {
        self.llvm()
            .get_section()
            .map(|s| s.to_string_lossy().into_owned())
    }

    /// Place this function in its own named section.
    ///
    /// What lets a linker garbage-collect or fold one function rather than a
    /// whole `.text`: the granularity of `--gc-sections` and `--icf` is a
    /// section, so a function that shares one with its neighbours is kept
    /// whenever any of them is.
    pub fn set_section(self, name: &str) {
        self.llvm().set_section(Some(name));
    }

    /// Remove this function from its module when nothing refers to it; answer
    /// whether it was removed.
    ///
    /// The use check is the whole of the door, and why this door carries an
    /// `unsafe` exemption: LLVM's deletion is undefined while an operand still
    /// names the function, so the check lives here once rather than beside an
    /// `unsafe` at every caller.
    ///
    /// A caller deleting a *set* of functions materialises it first: a deletion
    /// invalidates the live list [`Module::functions`] iterates.
    #[allow(unsafe_code)]
    pub fn erase_if_unused(self) -> bool {
        if !self.is_unused() {
            return false;
        }
        // SAFETY: nothing in the module names this function — the guard above
        // is exactly LLVM's precondition — so removing it can dangle no
        // operand.
        unsafe { self.llvm().delete() };
        true
    }

    /// How far this symbol's name reaches.
    #[must_use]
    pub fn linkage(self) -> Linkage {
        Linkage::of(self.llvm().get_linkage())
    }

    /// Narrow — or widen — how far this symbol's name reaches.
    pub fn set_linkage(self, linkage: Linkage) {
        self.llvm().set_linkage(linkage.llvm());
    }
}

/// Where a thread-local global's storage is found.
///
/// The two models this back end emits, and not the four LLVM names: a module
/// that only ever asks for one of these two cannot be handed a third.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsModel {
    /// Resolved through `__tls_get_addr` — the general case, for a definition
    /// that may end up in a shared object loaded at run time.
    Dynamic,
    /// Resolved from the thread pointer directly, which is sound exactly when
    /// the definition is linked into the executable itself.
    LocalExec,
}

impl<'ctx> Global<'ctx> {
    /// The symbol name the linker will see.
    #[must_use]
    pub fn name(self) -> String {
        self.llvm().get_name().to_string_lossy().into_owned()
    }

    /// The object-file section this global is placed in, or `None` when it
    /// carries none and the linker's default applies.
    ///
    /// The reading a section-partitioning pass is checked against: putting a
    /// thread-local global in a `.data.*` section gives the linker a TLS flag
    /// it cannot reconcile, so "no section" is the answer that has to hold.
    #[must_use]
    pub fn section(self) -> Option<String> {
        self.llvm()
            .get_section()
            .map(|s| s.to_string_lossy().into_owned())
    }

    /// `true` when each thread gets its own storage for this global.
    #[must_use]
    pub fn is_thread_local(self) -> bool {
        self.llvm().is_thread_local()
    }

    /// How this global's storage is reached, or `None` when it is not
    /// thread-local.
    ///
    /// Every model LLVM has that is not local-exec reads as
    /// [`TlsModel::Dynamic`] here: what a caller asks is whether the access is
    /// a thread-pointer offset or a call, and the three dynamic spellings
    /// answer that question the same way.
    #[must_use]
    pub fn tls_model(self) -> Option<TlsModel> {
        use inkwell::ThreadLocalMode;
        match self.llvm().get_thread_local_mode() {
            None => None,
            Some(ThreadLocalMode::LocalExecTLSModel) => Some(TlsModel::LocalExec),
            Some(_) => Some(TlsModel::Dynamic),
        }
    }

    /// The constant this global holds, or `None` when it is a declaration the
    /// linker resolves elsewhere.
    #[must_use]
    pub fn initializer(self) -> Option<Value<'ctx>> {
        self.llvm().get_initializer().map(Value::wrap)
    }

    /// What this global's storage holds — not a pointer to it.
    ///
    /// `None` for a value type no representation names, which no global this
    /// back end defines has.
    #[must_use]
    pub fn value_type(self) -> Option<Repr<'ctx>> {
        use inkwell::types::BasicTypeEnum;
        BasicTypeEnum::try_from(self.llvm().get_value_type())
            .ok()
            .map(Repr::wrap)
    }

    /// How far this symbol's name reaches.
    #[must_use]
    pub fn linkage(self) -> Linkage {
        Linkage::of(self.llvm().get_linkage())
    }

    /// Narrow — or widen — how far this symbol's name reaches.
    pub fn set_linkage(self, linkage: Linkage) {
        self.llvm().set_linkage(linkage.llvm());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A linkage read back from LLVM that this back end never stamps is named `Other`,
    /// and the two folding linkages are not confused with it.
    #[test]
    fn test_linkage_of_names_the_unstamped_weak_linkages_as_other() {
        assert_eq!(Linkage::of(LlvmLinkage::WeakODR), Linkage::Other);
        assert_eq!(Linkage::of(LlvmLinkage::Common), Linkage::Other);
        assert_eq!(Linkage::of(LlvmLinkage::LinkOnceODR), Linkage::LinkOnceOdr);
    }
}
