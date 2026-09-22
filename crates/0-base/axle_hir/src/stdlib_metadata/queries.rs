//! The name lookups over a decoded `stdlib_meta.bin`.
//!
//! Pipeline role: the read side of the blob. Sema holds a name a user wrote —
//! in a `use` leaf, a type annotation, a call — and asks this what the
//! standard library declares under it. Entry: a decoded [`StdlibMetadata`].
//! Exit: the export, the module that declares it, or a plain yes/no.
//!
//! Separate from [`super`], which owns the shape and the codec: what a blob
//! *is* and how it survives a round-trip is one responsibility, and what a
//! name resolves to inside one is another.
//!
//! # The namespaces are asked here, never spelled at a call site
//!
//! A module declares under four namespaces — function, class, type, trait —
//! and a caller asking "does the library know this name" wants all four.
//! Spelling that disjunction at the call site is what made a struct export
//! read as a name collision: the list there named classes, traits, enums and
//! functions, and a struct had just become a fifth thing the blob could hold,
//! so the answer stayed "no" with nothing to say so. The questions callers
//! actually ask — [`StdlibMetadata::declares_anywhere`],
//! [`StdlibMetadata::declares_type_anywhere`],
//! [`StdlibMetadata::declares_value_type`] — are therefore methods here, and
//! a new namespace is added in one place.

use std::collections::HashMap;

use super::{
    exports_named, HirClassExport, HirConstExport, HirFunctionExport, HirTraitExport,
    HirTypeExport, HirTypeExportKind, StdlibKind, StdlibMetadata,
};
use crate::naming;

impl StdlibMetadata {
    /// Locate a function by its fully-qualified name. Returns
    /// `None` if either the module or the function is missing.
    pub fn lookup_function(&self, module: &str, name: &str) -> Option<&HirFunctionExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.functions.iter().find(|f| f.name == name)
    }

    /// Locate the `n`-th (0-based) export whose fully-qualified name is
    /// `name`. A generic stdlib class exports one body per overload under
    /// the same `Class.method` key (`ArrayList.sort` × N), in declaration
    /// order; `register_methods` walks the class's `methods` list in the
    /// same order and needs the k-th body for the k-th occurrence rather
    /// than always the first. For a unique name, `n == 0` is exactly
    /// [`Self::lookup_function`] — non-overloaded classes are unaffected.
    pub fn lookup_function_nth(
        &self,
        module: &str,
        name: &str,
        n: usize,
    ) -> Option<&HirFunctionExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.functions.iter().filter(|f| f.name == name).nth(n)
    }

    /// Locate a user type by module + name.
    pub fn lookup_type(&self, module: &str, name: &str) -> Option<&HirTypeExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.types.iter().find(|t| t.name == name)
    }

    /// Locate a class by module + name.
    pub fn lookup_class(&self, module: &str, name: &str) -> Option<&HirClassExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.classes.iter().find(|c| c.name == name)
    }

    /// Locate a trait by module + name. Used by user-compilation
    /// sema to validate `class X implements Y` against the stdlib
    /// declaration and to type-check arguments of functions taking
    /// a trait receiver.
    pub fn lookup_trait(&self, module: &str, name: &str) -> Option<&HirTraitExport> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        m.hir.traits.iter().find(|i| i.name == name)
    }

    /// Walk every module looking for a trait matching `name`.
    /// Same shadowing rule as [`Self::find_class_any_module`] —
    /// first match wins. Linear scan; traits are far rarer than
    /// classes so the per-module index built for classes isn't
    /// worth replicating here.
    pub fn find_trait_any_module(&self, name: &str) -> Option<(&str, &HirTraitExport)> {
        for m in &self.modules {
            if let Some(i) = m.hir.traits.iter().find(|i| i.name == name) {
                return Some((m.path.as_str(), i));
            }
        }
        None
    }

    /// Walk every module looking for an `enum` type export matching
    /// `name`. Same first-match shadowing as the class/trait
    /// lookups; enums are rare, so a linear scan suffices.
    pub fn find_enum_any_module(&self, name: &str) -> Option<(&str, &HirTypeExport)> {
        for m in &self.modules {
            if let Some(t) = m
                .hir
                .types
                .iter()
                .find(|t| t.name == name && matches!(t.kind, HirTypeExportKind::Enum { .. }))
            {
                return Some((m.path.as_str(), t));
            }
        }
        None
    }

    /// The module exporting `name` as a `struct`, and its export.
    ///
    /// Separate from [`find_enum_any_module`](Self::find_enum_any_module)
    /// rather than one "value type" lookup, because the consumer differs: a
    /// struct is synthesised with a field layout and per-field defaults, an
    /// enum with a variant table, and a caller holding the wrong one would
    /// read a `kind` it cannot use. First-wins by module order, as the enum
    /// lookup is — stdlib type names are unique.
    pub fn find_struct_any_module(&self, name: &str) -> Option<(&str, &HirTypeExport)> {
        for m in &self.modules {
            if let Some(t) = m
                .hir
                .types
                .iter()
                .find(|t| t.name == name && matches!(t.kind, HirTypeExportKind::Struct { .. }))
            {
                return Some((m.path.as_str(), t));
            }
        }
        None
    }

    /// Does any module export `name` as a **value type** — an `enum` or a
    /// `struct`?
    ///
    /// The question a type annotation asks: both are named the same way in a
    /// signature (`opts : RequestOptions`, `mode : FileOpenMode`) and both are
    /// synthesised on demand, so a site that resolves one resolves the other.
    /// Which of the two it is is the synthesiser's question, not the
    /// annotation's.
    pub fn declares_value_type(&self, name: &str) -> bool {
        self.find_enum_any_module(name).is_some() || self.find_struct_any_module(name).is_some()
    }

    /// Number of modules that declare an `enum` type named `name`. A count
    /// `> 1` means a bare cross-module reference (`Mode::X`) is **ambiguous**:
    /// [`find_enum_any_module`](Self::find_enum_any_module) resolves it
    /// first-wins by module iteration order, which would silently pick one
    /// enum's discriminants over the other. Callers use this to reject the
    /// ambiguity rather than miscompile. Latent today (stdlib enum names are
    /// unique), so this returns `1` for every real reference.
    pub fn enum_module_count(&self, name: &str) -> usize {
        self.modules
            .iter()
            .filter(|m| {
                m.hir
                    .types
                    .iter()
                    .any(|t| t.name == name && matches!(t.kind, HirTypeExportKind::Enum { .. }))
            })
            .count()
    }

    /// The module exporting `name` as a module-level `pub const`, and its
    /// export.
    ///
    /// First-wins by module order, as the type lookups are. A constant is not
    /// a type, so it gets its own lookup rather than joining
    /// [`Self::declares_value_type`]: what a caller does with it is register a
    /// global, not synthesise a type definition.
    pub fn find_const_any_module(&self, name: &str) -> Option<(&str, &HirConstExport)> {
        for m in &self.modules {
            if let Some(c) = m.hir.consts.iter().find(|c| c.name == name) {
                return Some((m.path.as_str(), c));
            }
        }
        None
    }

    /// Does any module export `name` as a **type** — a class, a trait, an
    /// enum or a struct?
    ///
    /// The three type namespaces, and deliberately not functions: this is the
    /// question a caller asks when it holds a name written in a *type*
    /// position and needs to know whether the name can be materialised at
    /// all. A function of that name answers nothing there.
    pub fn declares_type_anywhere(&self, name: &str) -> bool {
        self.find_class_any_module(name).is_some()
            || self.find_trait_any_module(name).is_some()
            || self.declares_value_type(name)
    }

    /// Does **any** module export `name`, in any of the four namespaces?
    ///
    /// The module-blind form of [`Self::module_exports`], for the callers that
    /// have a bare name and no path to check it against — an import binding
    /// asking whether the name it is about to insert is one the directive
    /// itself asked the compiler to synthesise, rather than a second
    /// declaration colliding with a first.
    ///
    /// One query rather than a disjunction spelled at each call site: the four
    /// namespaces are this type's business, and a caller that listed three of
    /// them would go on answering "no" for the fourth with nothing to say so.
    /// That is exactly how a struct export read as a collision — the list at
    /// the call site named classes, traits, enums and functions, and structs
    /// had just become a fifth thing the blob could hold.
    pub fn declares_anywhere(&self, name: &str) -> bool {
        self.modules.iter().any(|m| exports_named(m, name))
    }

    /// Does the module at `path` export `name` — as a function, a class, a
    /// type, or a trait?
    ///
    /// The four namespaces are asked together — see [`exports_named`].
    pub fn module_exports(&self, path: &str, name: &str) -> bool {
        self.modules
            .iter()
            .find(|m| m.path == path)
            .is_some_and(|m| exports_named(m, name))
    }

    /// The module a `use <written>::<name>;` reaches, or `None` when nothing
    /// under `written` exports `name`.
    ///
    /// Two spellings resolve, and the second is what makes a short path a
    /// feature rather than an accident: the module named **exactly**, and any
    /// module **below** it. `use std::libc::malloc;` names the group `std/libc`
    /// and finds the symbol in `std/libc/mem`; `use std::io::malloc;` names a
    /// group that holds no such symbol and finds nothing — which is the whole
    /// point of asking. Exact wins over below, so a symbol declared in an
    /// umbrella module is never shadowed by a same-named one in a child.
    pub fn resolve_import(&self, written: &str, name: &str) -> Option<&str> {
        let canonical = self.canonical_module_path(written);
        let below = format!("{canonical}/");
        let mut child = None;
        for m in &self.modules {
            let under = m.path == canonical || m.path.starts_with(&below);
            if !under || !exports_named(m, name) {
                continue;
            }
            // The module named exactly answers outright; a child is held in
            // case nothing better turns up, so the first one found wins only
            // among children.
            if m.path == canonical {
                return Some(&m.path);
            }
            child = child.or(Some(m.path.as_str()));
        }
        child
    }

    /// What `module` declares `name` as — exactly that module, no walk.
    ///
    /// The question an import answers and a library-wide search cannot.
    /// `std/io` declares `trait InputStream` and `std/net` a `class` of the
    /// same name; asked of the library, the first module wins and the path the
    /// author wrote is thrown away. Asked of the module their `use` resolved
    /// to, there is one answer.
    ///
    /// Order within a module is `class`, `trait`, `type` — a single module
    /// declaring one name twice is a stdlib build error, not a case to
    /// arbitrate here.
    pub fn declared_kind_in(&self, module: &str, name: &str) -> Option<StdlibKind> {
        let m = self.modules.iter().find(|m| m.path == module)?;
        if m.hir.classes.iter().any(|c| c.name == name) {
            return Some(StdlibKind::Class);
        }
        if m.hir.traits.iter().any(|t| t.name == name) {
            return Some(StdlibKind::Trait);
        }
        if m.hir.types.iter().any(|t| t.name == name) {
            return Some(StdlibKind::Type);
        }
        if m.hir.consts.iter().any(|c| c.name == name) {
            return Some(StdlibKind::Const);
        }
        None
    }

    /// Does anything under `written` export `name` as a **class member** —
    /// `Math::floorToInt` is filed under the key `Math.floorToInt`?
    ///
    /// Asked separately from [`Self::resolve_import`] because the two failures
    /// deserve different words. A member imported as if it were a free function
    /// is not a wrong path: the author found the right module, and the fix is
    /// `Math::floorToInt(...)` at the call site, which is what the existing
    /// E0002 says. Reporting "this module exports no such name" instead would
    /// send them looking for a module that is already correct.
    pub fn resolves_as_member(&self, written: &str, name: &str) -> bool {
        let canonical = self.canonical_module_path(written);
        let below = format!("{canonical}/");
        let suffix = format!("{}{}", naming::LLVM_SEP, name);
        self.modules
            .iter()
            .filter(|m| m.path == canonical || m.path.starts_with(&below))
            .any(|m| m.hir.functions.iter().any(|f| f.name.ends_with(&suffix)))
    }

    /// The first module that exports `name`, whatever its path — the suggestion
    /// an unresolved import is answered with. `None` when the symbol exists
    /// nowhere in the library, which is a different message to write: a
    /// misspelling rather than a misplaced path.
    pub fn symbol_home(&self, name: &str) -> Option<&str> {
        self.modules
            .iter()
            .find(|m| exports_named(m, name))
            .map(|m| m.path.as_str())
    }

    /// `true` if `name` is auto-visible in every user file without an
    /// explicit `use` (entry in `[types]` or `[builtin_classes]`).
    pub fn is_prelude_auto_visible(&self, name: &str) -> bool {
        self.prelude.types.contains_key(name) || self.prelude.builtin_classes.contains_key(name)
    }

    /// Walk every module looking for a class matching `name`, and
    /// return the first match plus the module path. Used by sema
    /// for unqualified type references after an `import { Foo }` —
    /// import doesn't carry the module of each symbol, and we'd
    /// rather not reject the import vs a user type with the same
    /// name at parse time.
    pub fn find_class_any_module(&self, name: &str) -> Option<(&str, &HirClassExport)> {
        let idx = self.class_index.get_or_init(|| {
            let mut map =
                HashMap::with_capacity(self.modules.iter().map(|m| m.hir.classes.len()).sum());
            // Walk in module order so the *first* class with a
            // given name wins (shadowing: earlier modules take
            // precedence).
            for (mi, m) in self.modules.iter().enumerate() {
                for (ci, c) in m.hir.classes.iter().enumerate() {
                    map.entry(c.name.clone()).or_insert((mi, ci));
                }
            }
            map
        });
        let (mi, ci) = *idx.get(name)?;
        let m = self.modules.get(mi)?;
        let c = m.hir.classes.get(ci)?;
        Some((m.path.as_str(), c))
    }

    /// Every exported exception whose ancestry names `class_name`.
    ///
    /// [`HirClassExport::extends`] is transitive, so a grandchild answers here
    /// too. Declaration order, not the class index's: the caller mints a
    /// `TypeId` per answer and a hash order would renumber a program's types
    /// between builds.
    pub fn exception_subclasses<'a>(
        &'a self,
        class_name: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        self.modules
            .iter()
            .flat_map(|m| m.hir.classes.iter())
            .filter(move |c| c.is_exception && c.extends.iter().any(|a| a == class_name))
            .map(|c| c.name.as_str())
    }
}
