//! The first line of a type declaration: marker, keyword, name, generics, supertypes.
//!
//! A `class`, `struct`, `enum` and `exception` head differ in which parts they
//! may carry, not in how the parts are spelled, so the spelling lives here once:
//! a separator written in two heads is a separator that drifts in one of them.
//!
//! Entry: the parts of a head, borrowed from the declaration. Exit: the head
//! as one line of text; a head is never wrapped, as a type never is.

use axle_ast::declaration::{ExternAbi, GenericParam};
use axle_ast::types::AxleType;

use crate::doc::Doc;
use crate::lower::decls::types::{extern_marker, generic_params, type_str};

/// The keyword that opens a type declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadKeyword {
    /// `class`.
    Class,
    /// `struct`.
    Struct,
    /// `enum`.
    Enum,
    /// `exception`.
    Exception,
}

impl HeadKeyword {
    /// The word as the grammar spells it.
    fn spelling(self) -> &'static str {
        match self {
            HeadKeyword::Class => "class",
            HeadKeyword::Struct => "struct",
            HeadKeyword::Enum => "enum",
            HeadKeyword::Exception => "exception",
        }
    }
}

/// The parts of a type declaration's first line.
///
/// The `extern "C"` marker is a part, not decoration: it says the layout
/// belongs to the other side of an ABI boundary, and a head printed without it
/// re-parses as a type the compiler is free to rearrange.
pub(crate) struct DeclHead<'a> {
    /// The ABI marker in front of the keyword, when one was written.
    pub marker: Option<ExternAbi>,
    /// The keyword.
    pub keyword: HeadKeyword,
    /// The declared name.
    pub name: &'a str,
    /// The `<T : Bound>` clause.
    pub generics: &'a [GenericParam],
    /// The `as T` an enum names its representation with.
    pub representation: Option<&'a AxleType>,
    /// The base an `extends` names.
    pub extends: Option<&'a AxleType>,
    /// The names after the `:`.
    pub implemented: &'a [String],
}

impl DeclHead<'_> {
    /// The head as one line.
    pub(crate) fn render(&self) -> Doc {
        let marker = self.marker.map(extern_marker).unwrap_or_default();
        let representation = self
            .representation
            .map(|ty| format!(" as {}", type_str(ty)))
            .unwrap_or_default();
        let extends = self
            .extends
            .map(|base| format!(" extends {}", type_str(base)))
            .unwrap_or_default();
        let implemented = match self.implemented.is_empty() {
            true => String::new(),
            false => format!(" : {}", self.implemented.join(", ")),
        };
        Doc::text(format!(
            "{marker}{} {}{}{representation}{extends}{implemented}",
            self.keyword.spelling(),
            self.name,
            generic_params(self.generics),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head<'a>(keyword: HeadKeyword, name: &'a str) -> DeclHead<'a> {
        DeclHead {
            marker: None,
            keyword,
            name,
            generics: &[],
            representation: None,
            extends: None,
            implemented: &[],
        }
    }

    fn rendered(head: &DeclHead) -> String {
        match head.render() {
            Doc::Text(t) => t,
            other => panic!("a head is one line of text, got {other:?}"),
        }
    }

    #[test]
    fn test_head_spells_marker_keyword_and_supertypes_in_grammar_order() {
        let base = AxleType::Named {
            name: "Base".to_string(),
            generic_args: vec![],
        };
        let traits = ["A".to_string(), "B".to_string()];
        let mut h = head(HeadKeyword::Class, "Widget");
        h.marker = Some(ExternAbi::C);
        h.extends = Some(&base);
        h.implemented = &traits;
        assert_eq!(
            rendered(&h),
            "extern \"C\" class Widget extends Base : A, B"
        );
    }

    #[test]
    fn test_head_enum_representation_precedes_its_traits() {
        let backing = AxleType::I32;
        let traits = ["Serialize".to_string()];
        let mut h = head(HeadKeyword::Enum, "Flags");
        h.representation = Some(&backing);
        h.implemented = &traits;
        assert_eq!(rendered(&h), "enum Flags as i32 : Serialize");
    }

    #[test]
    fn test_head_without_supertypes_is_keyword_and_name() {
        assert_eq!(rendered(&head(HeadKeyword::Struct, "P")), "struct P");
    }
}
