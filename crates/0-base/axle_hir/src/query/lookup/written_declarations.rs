//! The declarations one file of the program holds, as its author wrote them.
//!
//! A program also carries what nobody wrote: a stdlib declaration placed at its
//! import, a destructor the compiler made, the instances of a generic. A question
//! about a *file* (its outline, its lints, what sits above its functions) asks
//! here, so no reader rebuilds the filter and forgets one of them.

use axle_diagnostics::SourceId;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;

use crate::program::{HirFunction, HirProgram, HirTypeDef};

impl HirProgram {
    /// The functions and methods written in `source`, constructors and
    /// destructors excepted. A generic yields one record per instance, all on the
    /// template's text.
    pub fn functions_written_in(&self, source: SourceId) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(move |f| {
            f.span.is_written_in(source) && !naming::is_synthetic_function(&f.name)
        })
    }

    /// The types written in `source`. An instance of a generic is a record made
    /// from its template, which already answers for it.
    pub fn types_written_in(
        &self,
        source: SourceId,
    ) -> impl Iterator<Item = (TypeId, &HirTypeDef)> {
        self.types
            .iter()
            .filter(|(_, def)| def.instantiated_from().is_none())
            .filter(move |(id, _)| {
                self.type_def_span(*id)
                    .is_some_and(|span| span.is_written_in(source))
            })
            .map(|(id, def)| (*id, def))
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::{Span, SyntheticReason};

    use super::*;

    fn function(name: &str, span: Span) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            span,
            ..HirFunction::default()
        }
    }

    #[test]
    fn test_functions_written_in_leaves_out_imports_siblings_and_made_ones() {
        let here = SourceId::new(1);
        let written = Span::with_source(here, 0, 2);
        let imported = Span::inherited_from(written, SyntheticReason::StdlibImport);
        let sibling = Span::with_source(SourceId::new(2), 0, 2);

        let mut program = HirProgram::default();
        program.push_function(function("mine", written));
        program.push_function(function("byteAt", imported));
        program.push_function(function("theirs", sibling));
        program.push_function(function(&naming::dtor_of("Box"), written));

        let names: Vec<&str> = program
            .functions_written_in(here)
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["mine"]);
    }
}
