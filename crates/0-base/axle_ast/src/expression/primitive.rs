//! The primitive type names that stand in expression position.
//!
//! `i8::from(x)`, `u8::MAX` and `char::from(n)` name the **target** type before a
//! member. The head of such a path is a type, not a value, so it is its own node
//! rather than an identifier that sema would have to recognise by spelling.
//!
//! Entry: written by the parser only where a primitive type token is followed by
//! `.`. Exit: sema reads the name through the member that follows it and refuses
//! the bare type as a value.

/// A primitive type that heads a member path: the numeric types and `char`.
///
/// `bool` and `string` are not here: they carry no conversion surface, and a
/// path headed by one stays a parse error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveTypeName {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Char,
}

impl PrimitiveTypeName {
    /// The type as the source spells it, for formatting and diagnostics.
    pub fn spelling(self) -> &'static str {
        match self {
            PrimitiveTypeName::I8 => "i8",
            PrimitiveTypeName::I16 => "i16",
            PrimitiveTypeName::I32 => "i32",
            PrimitiveTypeName::I64 => "i64",
            PrimitiveTypeName::U8 => "u8",
            PrimitiveTypeName::U16 => "u16",
            PrimitiveTypeName::U32 => "u32",
            PrimitiveTypeName::U64 => "u64",
            PrimitiveTypeName::F32 => "f32",
            PrimitiveTypeName::F64 => "f64",
            PrimitiveTypeName::Char => "char",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spelling_names_each_primitive_as_the_source_writes_it() {
        assert_eq!(PrimitiveTypeName::I8.spelling(), "i8");
        assert_eq!(PrimitiveTypeName::U64.spelling(), "u64");
        assert_eq!(PrimitiveTypeName::Char.spelling(), "char");
    }
}
