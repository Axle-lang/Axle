//! Receiver-type resolution by name ([`ReceiverSite::declared_type_of`]) — the mid-edit fallback of `receiver.|`
//! completion and of signature help's lexical `receiver.method(` path.
//!
//! The parser keeps no node for a half-written `receiver.`, so the receiver's
//! identifier is read from the rope and its declared type looked up by name.
//! A name alone is ambiguous across functions (`s` is a `Point` in one and a
//! `string` in another), so the lookup is scoped to the function around the
//! cursor first, and a name no scope settles resolves only when every
//! declaration of it agrees on one type.
//!
//! Entry: a program, the identifier and where the cursor is.
//! Exit: the declared type, or `None` when the name is unknown or ambiguous.

use axle_diagnostics::SourceId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirFunction, HirProgram};

use super::enclosing::ExtentTrust;
use crate::code_actions::local_scope::LocalScope;

/// Where a receiver was written: the document's source id (absent while no
/// analysis has landed), the byte offset of the cursor and how far the
/// analysis' function extents can be believed there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReceiverSite {
    pub source: Option<SourceId>,
    pub offset: u32,
    pub extents: ExtentTrust,
}

impl ReceiverSite {
    /// The declared type of `name`, read in the scope this site names.
    ///
    /// Order: the local or parameter of the function around the cursor; else
    /// the one type every user declaration of `name` (locals, parameters,
    /// globals) shares. Two declarations that disagree resolve to nothing
    /// rather than to whichever function happens to come first.
    pub(crate) fn declared_type_of(self, hir: &HirProgram, name: &str) -> Option<HirType> {
        let scoped = self.source.and_then(|source| {
            let function = self.extents.function_at(hir, source, self.offset)?;
            scoped_declared_type(function, name, source, self.offset)
        });
        if scoped.is_some() {
            return scoped;
        }
        let mut declared = hir
            .functions
            .iter()
            // A stdlib / synthesised function never declares a user's receiver;
            // skipping them stops a stdlib parameter (`s : string`, `data`, …)
            // from shadowing a same-named user local.
            .filter(|f| !f.is_native && !naming::is_internal(&f.name))
            .filter_map(|f| declared_type(f, name))
            .chain(
                hir.globals
                    .iter()
                    .filter(|g| g.name == name)
                    .map(|g| g.ty.clone()),
            );
        let first = declared.next()?;
        declared.all(|ty| ty == first).then_some(first)
    }
}

/// The type of the declaration of `name` a use at `offset` resolves to: the
/// innermost local still in scope there (the latest one declared, since an inner
/// declaration shadows an outer one and a closed block's local is not
/// admitted), else the parameter, else — when a recovered parse cut the
/// enclosing block short and no extent admits anything — the first local of
/// that name.
fn scoped_declared_type(
    function: &HirFunction,
    name: &str,
    source: SourceId,
    offset: u32,
) -> Option<HirType> {
    let scope = LocalScope::at(function, source, offset);
    function
        .locals
        .iter()
        .filter(|l| l.name == name && scope.admits(l))
        .max_by_key(|l| l.span.start())
        .map(|l| l.ty.clone())
        .or_else(|| {
            function
                .params
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.ty.clone())
        })
        .or_else(|| declared_type(function, name))
}

/// The type of the local (first) or parameter `function` declares as `name`.
fn declared_type(function: &HirFunction, name: &str) -> Option<HirType> {
    function
        .locals
        .iter()
        .find(|l| l.name == name)
        .map(|l| l.ty.clone())
        .or_else(|| {
            function
                .params
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.ty.clone())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    /// A closed block declares `s : i32`; the visible `s` is the `string` after it.
    const SHADOWED: &str = "fn f(c : bool) : i32 {\n    if c { let s : i32 = 1; }\n    let s : string = \"\";\n    let t : string = s;\n    return 0;\n}\n";

    fn receiver_type_after(source: &str, needle: &str) -> Option<HirType> {
        let report = analyze_once(source, "/tmp/scratch.axle");
        let analysis = report.analysis.as_ref().expect("analysis is populated");
        let receiver_end = source.find(needle).expect("needle present") + "s".len();
        let site = ReceiverSite {
            source: Some(report.source_id),
            offset: u32::try_from(receiver_end).expect("a short fixture"),
            extents: ExtentTrust::Exact,
        };
        site.declared_type_of(&analysis.hir, "s")
    }

    #[test]
    fn test_resolve_receiver_type_skips_the_local_of_a_closed_block() {
        let ty = receiver_type_after(SHADOWED, "s;\n    return");
        assert!(ty.is_some(), "the visible `s` resolves");
        assert_ne!(ty, Some(HirType::I32), "the closed block's `s` was chosen");
    }

    #[test]
    fn test_resolve_receiver_type_unknown_name_is_none() {
        let report = analyze_once(SHADOWED, "/tmp/scratch.axle");
        let analysis = report.analysis.as_ref().expect("analysis is populated");
        let site = ReceiverSite {
            source: Some(report.source_id),
            offset: 0,
            extents: ExtentTrust::Exact,
        };
        assert_eq!(site.declared_type_of(&analysis.hir, "absent"), None);
    }
}
