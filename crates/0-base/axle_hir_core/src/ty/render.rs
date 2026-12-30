//! What `print` / `println` (and their `eprint` twins) show for one argument,
//! decided once from its [`HirType`].
//!
//! Sema refuses an argument [`HirType::print_rendering`] answers `None` for
//! (E0775), and codegen chooses its wrapper from the [`PrintRendering`] it
//! answers, so the set of printable types is written in one place. The one
//! question the verdict leaves to codegen is how a `T | null` is represented,
//! which only the codegen type mapper can tell for a program-defined `T`.

use super::HirType;

/// How one `print` argument is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintRendering {
    /// `true` or `false`.
    Bool,
    /// A signed integer narrower than 64 bits, in decimal.
    SignedNarrow,
    /// An `i64`, in decimal.
    I64,
    /// A `u64`, in decimal, never with a sign.
    U64,
    /// An unsigned integer narrower than 64 bits, in decimal.
    UnsignedNarrow,
    /// An `f32`, shown at `f64` precision.
    F32,
    /// An `f64`.
    F64,
    /// A `char`, as the character itself.
    Char,
    /// A `string`, as its text.
    String,
    /// An object reached through a reference, as its address.
    Address,
    /// `T | null`: the payload's rendering, or `null`.
    Nullable(Box<PrintRendering>),
    /// Accepted before the type is known: a template parameter, decided per
    /// instance, or an `Error` subtree already reported. No program that
    /// reaches codegen carries one.
    Deferred,
}

impl HirType {
    /// How `print` shows a value of this type, or `None` when it cannot.
    ///
    /// A class instance always travels behind a reference (`HeapOwned`), so a
    /// bare `User` is a struct or enum value, which has no rendering.
    pub fn print_rendering(&self) -> Option<PrintRendering> {
        match self {
            HirType::Bool => Some(PrintRendering::Bool),
            // A window narrows values, not how the integer prints.
            HirType::Bounded { base, .. } => base.print_rendering(),
            HirType::I8 | HirType::I16 | HirType::I32 => Some(PrintRendering::SignedNarrow),
            HirType::I64 => Some(PrintRendering::I64),
            HirType::U64 => Some(PrintRendering::U64),
            HirType::U8 | HirType::U16 | HirType::U32 => Some(PrintRendering::UnsignedNarrow),
            HirType::F32 => Some(PrintRendering::F32),
            HirType::F64 => Some(PrintRendering::F64),
            HirType::Char => Some(PrintRendering::Char),
            HirType::String => Some(PrintRendering::String),
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_) => Some(PrintRendering::Address),
            HirType::TypeParam(_) | HirType::Error => Some(PrintRendering::Deferred),
            HirType::Nullable(inner) => inner
                .print_rendering()
                .map(|payload| PrintRendering::Nullable(Box::new(payload))),
            HirType::Unit
            | HirType::ArenaRef(..)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PrintRendering;
    use crate::ids::TypeId;
    use crate::ty::HirType;

    /// The two refusals that are easy to get wrong: a nullable inherits its
    /// payload's verdict, and a bare program-defined type is a value, not an
    /// object to print the address of.
    #[test]
    fn test_print_rendering_refuses_a_value_type_and_a_nullable_of_one() {
        let value_type = HirType::User(TypeId::new(1));
        assert_eq!(value_type.print_rendering(), None);
        let nullable_value = HirType::Nullable(Box::new(value_type));
        assert_eq!(nullable_value.print_rendering(), None);
    }

    /// An object prints as its address; the same program-defined type behind a
    /// reference is printable where the bare value is not.
    #[test]
    fn test_print_rendering_shows_an_object_behind_a_reference_as_its_address() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        assert_eq!(object.print_rendering(), Some(PrintRendering::Address));
    }

    /// A nullable keeps its payload's rendering, so codegen prints the payload
    /// the same way whether or not it may be absent.
    #[test]
    fn test_print_rendering_nullable_wraps_the_payload_rendering() {
        let nullable = HirType::Nullable(Box::new(HirType::U32));
        let payload = Box::new(PrintRendering::UnsignedNarrow);
        assert_eq!(
            nullable.print_rendering(),
            Some(PrintRendering::Nullable(payload))
        );
    }

    /// `u64` is not folded into `i64`: the two print differently above
    /// `i64::MAX`.
    #[test]
    fn test_print_rendering_keeps_u64_apart_from_i64() {
        assert_ne!(
            HirType::U64.print_rendering(),
            HirType::I64.print_rendering()
        );
    }
}
