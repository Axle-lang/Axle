//! Dense ranks for the program's exception classes.
//!
//! Entry: a [`HirProgram`] whose types are built. Exit: [`HirProgram::errors`]
//! numbers every exception class the program declares, which is the domain an
//! escaping set is indexed on ([`axle_hir_core::verdict::ErrorMask`]).
//!
//! The order is **most-derived first**, and it is part of the fact rather than
//! an implementation detail: a `try` tests its clauses in the order the source
//! wrote them, so the rank a class gets decides where a `switch` puts it.

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::ErrorRanks;

use axle_hir::program::{HirProgram, HirTypeDef};

/// Number every exception class, deepest first, then by id.
pub(crate) fn run(program: &mut HirProgram) {
    let mut classes: Vec<(usize, TypeId)> = program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, HirTypeDef::Exception { .. }))
        .map(|(id, _)| (program.base_chain(*id).count(), *id))
        // The stdlib's arrive in a set; the sort below is what keeps the
        // numbering off a set's iteration order.
        .chain(
            program
                .stdlib_exception_classes
                .iter()
                .map(|id| (program.base_chain(*id).count(), *id)),
        )
        .collect();
    classes.sort_by(|a, b| b.0.cmp(&a.0).then(a.1 .0.cmp(&b.1 .0)));
    classes.dedup();
    program.errors = ErrorRanks::of(classes.into_iter().map(|(_, id)| id));
}

#[cfg(test)]
mod tests {
    use axle_hir::program::{HirProgram, HirTypeDef};

    use crate::tests::analyze_code;

    /// A three-level chain over the stdlib root, with a `main` so the fixture is
    /// a whole program.
    const EXCEPTIONS: &str =
        "exception Base extends RuntimeException { constructor(m : string) { super(m); } }\n\
         exception Middle extends Base { constructor(m : string) { super(m); } }\n\
         exception Leaf extends Middle { constructor(m : string) { super(m); } }\n\
         fn main() : i32 { return 0; }\n";

    #[test]
    fn ranks_are_assigned_most_derived_first() {
        let program = analyze_code(
            "exception Base extends RuntimeException { constructor(m : string) { super(m); } }\n\
             exception Middle extends Base { constructor(m : string) { super(m); } }\n\
             exception Leaf extends Middle { constructor(m : string) { super(m); } }\n\
             fn main() : i32 { return 0; }\n",
        )
        .expect("the fixture compiles");
        let rank = |name: &str| {
            program
                .types
                .iter()
                .find(|(_, def)| matches!(def, HirTypeDef::Exception { name: n, .. } if n == name))
                .and_then(|(id, _)| program.errors.rank_of(*id))
                .unwrap_or_else(|| panic!("`{name}` is an exception class of this program"))
        };
        assert!(
            rank("Leaf") < rank("Middle"),
            "the deepest class takes the lower rank"
        );
        assert!(rank("Middle") < rank("Base"), "and its ancestor follows it");
    }

    /// Every rank below `len` names a class and back — the density a `switch` on
    /// the tag needs, where a hole is a tag no arm answers.
    #[test]
    fn test_error_numbering_ranks_are_dense_over_the_declared_classes() {
        let program = analyze_code(EXCEPTIONS).expect("the fixture compiles");
        let n = program.errors.len();
        assert!(
            n >= 2,
            "the fixture declares exceptions above the runtime root"
        );
        for rank in 0..n as u32 {
            let class = program
                .errors
                .class_at(rank)
                .expect("every rank below `len` names a class");
            assert_eq!(
                program.errors.rank_of(class),
                Some(rank),
                "rank {rank} round-trips through `class_at`"
            );
        }
        for (id, def) in &program.types {
            if matches!(def, HirTypeDef::Exception { .. }) {
                assert!(
                    program.errors.rank_of(*id).is_some(),
                    "every declared exception class is numbered"
                );
            }
        }
    }

    /// A stdlib exception class is numbered like a user one — the root a chain
    /// hangs off is part of the ranks, not a name codegen special-cases.
    #[test]
    fn test_error_numbering_numbers_a_stdlib_exception_class() {
        let program = analyze_code(EXCEPTIONS).expect("the fixture compiles");
        let runtime = program
            .types
            .iter()
            .find_map(|(id, def)| match def {
                HirTypeDef::Exception { name, .. } if name == "RuntimeException" => Some(*id),
                _ => None,
            })
            .expect("`RuntimeException` is registered by the stdlib");
        assert!(
            program.stdlib_exception_classes.contains(&runtime),
            "it is a stdlib-synthesised throwable"
        );
        assert!(
            program.errors.rank_of(runtime).is_some(),
            "and it receives a rank"
        );
    }

    /// Two compilations of one source rank its classes identically — the order
    /// follows the hierarchy, not a `HashMap`'s iteration order.
    #[test]
    fn test_error_numbering_is_stable_across_compilations() {
        let ranks = |program: &HirProgram| {
            let mut named: Vec<(String, u32)> = program
                .types
                .iter()
                .filter_map(|(id, def)| match def {
                    HirTypeDef::Exception { name, .. } => {
                        program.errors.rank_of(*id).map(|rank| (name.clone(), rank))
                    }
                    _ => None,
                })
                .collect();
            named.sort();
            named
        };
        let first = analyze_code(EXCEPTIONS).expect("the fixture compiles");
        let second = analyze_code(EXCEPTIONS).expect("the fixture compiles");
        assert_eq!(
            ranks(&first),
            ranks(&second),
            "the same source numbers its exception classes the same way twice"
        );
    }
}
