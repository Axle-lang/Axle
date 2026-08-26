//! A synthesised node carries `RuntimeSynth`; `dummy()` stays in the tests.

/// Stand-in for the real `Span`.
pub enum Span {
    /// Bytes in a source file.
    Source(u32),
    /// A node the compiler invented, named by the function it belongs to.
    RuntimeSynth {
        /// The owning function.
        function: u32,
    },
}

impl Span {
    /// Tests only.
    pub fn dummy() -> Span {
        Span::Source(0)
    }
}

/// The span a compiler-invented node carries (CONV-024).
pub fn synthesised(function: u32) -> Span {
    Span::RuntimeSynth { function }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_synthesised_names_its_function() {
        assert!(matches!(synthesised(4), Span::RuntimeSynth { function: 4 }));
        assert!(matches!(Span::dummy(), Span::Source(0)));
    }
}
