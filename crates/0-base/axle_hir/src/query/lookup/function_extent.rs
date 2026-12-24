//! The byte extent of a user function, and the function around an offset.
//!
//! A free function's own span covers only its header, so its extent runs to the
//! end of its body block. A method carries the span of its whole class, so two
//! methods of one class tie on any extent taken from the function span: the
//! method's body block is what tells them apart.
//!
//! Entry: a program, a source and a byte offset. Exit: a function declared in
//! that source, never a synthesised constructor or destructor.

use axle_diagnostics::SourceId;
use axle_hir_core::naming;

use crate::program::{HirFunction, HirProgram};

/// A function's declaration-plus-body byte range, `start..=end`: the end is
/// inclusive so a cursor right after the closing brace is still in the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunctionExtent {
    /// First byte of the extent.
    pub start: u32,
    /// Last byte of the extent, inclusive.
    pub end: u32,
}

impl FunctionExtent {
    /// Whether `offset` lies in `start..=end`.
    pub fn contains(self, offset: u32) -> bool {
        self.start <= offset && offset <= self.end
    }

    /// Distance from `start` to the inclusive `end` (one less than the bytes
    /// covered), used to pick the innermost of nested extents.
    pub fn width(self) -> u32 {
        self.end.saturating_sub(self.start)
    }
}

impl HirFunction {
    /// This function's extent in `source`, or `None` when it is declared
    /// elsewhere.
    ///
    /// A span that strictly contains the body and is wider than it is a class's
    /// (a method's): the body block is the extent. Any other span is a header,
    /// widened to the end of the body when the body is in `source`.
    pub fn extent(&self, source: SourceId) -> Option<FunctionExtent> {
        let own = self.span;
        if !own.is_written_in(source) {
            return None;
        }
        let body = self.body.span;
        if body.source() != source {
            return Some(FunctionExtent {
                start: own.start(),
                end: own.end(),
            });
        }
        let wraps_body =
            own.start() <= body.start() && body.end() <= own.end() && own.len() > body.len();
        match wraps_body {
            true => Some(FunctionExtent {
                start: body.start(),
                end: body.end(),
            }),
            false => Some(FunctionExtent {
                start: own.start(),
                end: own.end().max(body.end()),
            }),
        }
    }
}

impl HirProgram {
    /// The user function declared in `source` whose extent contains `offset`;
    /// the narrowest one when extents nest, the first declared on a tie. `None`
    /// when `offset` lies between functions.
    pub fn user_function_at(&self, source: SourceId, offset: u32) -> Option<&HirFunction> {
        self.functions
            .iter()
            .filter(|function| !naming::is_synthetic_function(&function.name))
            .filter_map(|function| Some((function, function.extent(source)?)))
            .filter(|(_, extent)| extent.contains(offset))
            .min_by_key(|(_, extent)| extent.width())
            .map(|(function, _)| function)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::stmt::HirBlock;

    const SOURCE: SourceId = SourceId(1);
    const OTHER_SOURCE: SourceId = SourceId(2);
    const CLASS_START: u32 = 0;
    const CLASS_END: u32 = 100;
    const FIRST_BODY: (u32, u32) = (10, 30);
    const SECOND_BODY: (u32, u32) = (40, 60);
    const SYNTHETIC_NAME: &str = "Point::__ctor";

    fn span(start: u32, end: u32) -> Span {
        Span::with_source(SOURCE, start, end)
    }

    fn method(name: &str, body: (u32, u32)) -> HirFunction {
        HirFunction {
            name: name.into(),
            span: span(CLASS_START, CLASS_END),
            body: HirBlock::new(Vec::new(), span(body.0, body.1)),
            ..Default::default()
        }
    }

    fn class_of_two_methods() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(method("Point.first", FIRST_BODY));
        program.push_function(method("Point.second", SECOND_BODY));
        program
    }

    #[test]
    fn test_extent_of_a_method_is_its_body_not_its_class() {
        let function = method("Point.first", FIRST_BODY);
        assert_eq!(
            function.extent(SOURCE),
            Some(FunctionExtent {
                start: FIRST_BODY.0,
                end: FIRST_BODY.1
            })
        );
    }

    #[test]
    fn test_extent_of_a_free_function_runs_header_to_body_end() {
        let function = HirFunction {
            name: "main".into(),
            span: span(0, 10),
            body: HirBlock::new(Vec::new(), span(12, 40)),
            ..Default::default()
        };
        assert_eq!(
            function.extent(SOURCE),
            Some(FunctionExtent { start: 0, end: 40 })
        );
    }

    #[test]
    fn test_extent_in_another_source_is_none() {
        assert_eq!(method("Point.first", FIRST_BODY).extent(OTHER_SOURCE), None);
    }

    #[test]
    fn test_user_function_at_tells_two_methods_of_one_class_apart() {
        let program = class_of_two_methods();
        let in_second = program
            .user_function_at(SOURCE, 50)
            .map(|f| f.name.as_str());
        let in_first = program
            .user_function_at(SOURCE, 20)
            .map(|f| f.name.as_str());
        assert_eq!(in_second, Some("Point.second"));
        assert_eq!(in_first, Some("Point.first"));
    }

    #[test]
    fn test_user_function_at_between_methods_is_none() {
        let program = class_of_two_methods();
        assert!(program.user_function_at(SOURCE, 35).is_none());
        assert!(program.user_function_at(OTHER_SOURCE, 20).is_none());
    }

    #[test]
    fn test_user_function_at_skips_a_synthesised_function() {
        let mut program = HirProgram::new();
        program.push_function(method(SYNTHETIC_NAME, FIRST_BODY));
        assert!(program.user_function_at(SOURCE, 20).is_none());
    }
}
