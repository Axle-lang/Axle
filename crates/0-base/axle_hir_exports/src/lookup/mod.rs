//! The searches a compilation runs over the blob: by qualified name, by module
//! path, and for the first declaration of a name.

mod module_paths;
mod queries;

pub use module_paths::StdlibKind;
