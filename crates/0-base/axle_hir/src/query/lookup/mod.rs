//! The indices built over a finished program: by type, by source span, and
//! by the byte extent of a function; and what one file declares.

pub mod function_extent;
pub mod indices;
pub mod span_index;
pub mod written_declarations;
