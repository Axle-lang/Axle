//! A synthesised node given a span that points nowhere.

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

/// The diagnostic this produces underlines the wrong bytes.
pub fn synthesised() -> Span {
    Span::dummy()
}
