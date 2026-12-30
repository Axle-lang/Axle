//! The indices built over a finished program: by type, by source span, by the
//! byte extent of a function, and by what tears a class down; and what one file
//! declares.

pub mod destructors;
pub mod function_extent;
pub mod indices;
pub mod span_index;
pub mod written_declarations;
