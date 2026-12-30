//! The crate-qualified link symbol of every dependency-crate function.
//!
//! Two crates of a workspace may each declare `fn add`; under their bare names
//! the two would be one symbol at link time.
//!
//! Entry: every function the program links under its own name is already in
//! `program.functions`, the synthesised destructors included. A destructor
//! minted after this stamp would keep its bare name and fuse two crates'
//! homonymous classes onto one teardown.
//!
//! Exit: each function of a dependency crate carries a `link_symbol` no other
//! crate can spell. The entry crate (`main` among its functions), a native
//! binding and a function with an explicit `@link(symbol = …)` keep theirs.

use std::collections::HashMap;

use axle_common::abi::crate_symbol;
use axle_hir_core::ids::CrateId;

use axle_hir::program::HirProgram;

/// The crates of a workspace build, as symbol mangling needs to know them.
#[derive(Debug)]
pub struct CrateSymbols {
    /// Package name by crate: the prefix that crate's symbols are mangled under.
    pub names: HashMap<CrateId, String>,
    /// The entry crate, whose symbols stay as written.
    pub entry: CrateId,
}

impl CrateSymbols {
    /// Stamp the mangled symbol on every function that owes one.
    pub(crate) fn stamp(&self, program: &mut HirProgram) {
        for function in &mut program.functions {
            if function.crate_id == self.entry
                || function.is_native
                || function.link_symbol.is_some()
            {
                continue;
            }
            if let Some(package) = self.names.get(&function.crate_id) {
                function.link_symbol = Some(crate_symbol::mangle(package, &function.name));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirFunction;

    use super::*;

    const ENTRY: CrateId = CrateId::ROOT;
    const DEPENDENCY: CrateId = CrateId::new(1);
    const PACKAGE: &str = "geometry";
    /// A crate the workspace table holds no package name for.
    const UNNAMED: CrateId = CrateId::new(2);

    fn workspace() -> CrateSymbols {
        CrateSymbols {
            names: HashMap::from([
                (ENTRY, "app".to_string()),
                (DEPENDENCY, PACKAGE.to_string()),
            ]),
            entry: ENTRY,
        }
    }

    fn stamped(function: HirFunction) -> Option<String> {
        let mut program = HirProgram::new();
        program.push_function(function);
        workspace().stamp(&mut program);
        program.functions[0].link_symbol.clone()
    }

    #[test]
    fn test_stamp_dependency_function_is_mangled_under_its_package() {
        let symbol = stamped(HirFunction {
            name: "add".into(),
            crate_id: DEPENDENCY,
            ..Default::default()
        });
        assert_eq!(symbol, Some(crate_symbol::mangle(PACKAGE, "add")));
    }

    #[test]
    fn test_stamp_entry_crate_function_keeps_its_name() {
        let symbol = stamped(HirFunction {
            name: "main".into(),
            crate_id: ENTRY,
            ..Default::default()
        });
        assert_eq!(symbol, None);
    }

    #[test]
    fn test_stamp_native_binding_is_left_alone() {
        let symbol = stamped(HirFunction {
            name: "puts".into(),
            crate_id: DEPENDENCY,
            is_native: true,
            ..Default::default()
        });
        assert_eq!(symbol, None);
    }

    #[test]
    fn test_stamp_explicit_link_symbol_is_kept() {
        const EXPLICIT: &str = "geometry_add_v2";
        let symbol = stamped(HirFunction {
            name: "add".into(),
            crate_id: DEPENDENCY,
            link_symbol: Some(EXPLICIT.to_string()),
            ..Default::default()
        });
        assert_eq!(symbol.as_deref(), Some(EXPLICIT));
    }

    #[test]
    fn test_stamp_function_of_unnamed_crate_is_left_alone() {
        let symbol = stamped(HirFunction {
            name: "add".into(),
            crate_id: UNNAMED,
            ..Default::default()
        });
        assert_eq!(symbol, None);
    }
}
