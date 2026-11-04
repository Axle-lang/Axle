//! The exception classes the scan knows by name, and the set one body arms.

use std::collections::BTreeSet;

/// The classes a constructor helper fixes, by call name. A shim that names one
/// arms the slot with that class whatever its declaration says.
pub(super) const CONSTRUCTOR_CLASSES: &[(&str, &str)] = &[
    ("io_exception", "IOException"),
    ("parse_exception", "ParseException"),
    ("no_such_element", "NoSuchElementException"),
    ("index_out_of_bounds", "IndexOutOfBoundsException"),
    ("file_not_found", "FileNotFoundException"),
];

/// Runtime doors reached by call name, with the class they arm. These are
/// outside the crate the scan parses, so their class cannot be read from a
/// body — it is the contract of the door itself.
///
/// `from_bytes` is the byte→string bridge: an interior NUL would cut the
/// C-string view short, so it raises `IllegalArgumentException`. Its twin
/// `build` takes the same bytes without validating them and is therefore not a
/// door; a call whose argument is a slice of an `AxleString` is exempt as well,
/// because the type already witnesses that the bytes hold no NUL
/// ([`super::body`]).
pub(super) const RUNTIME_DOORS: &[(&str, &str)] = &[("from_bytes", "IllegalArgumentException")];

/// The class constants of `axle_common::lang::exception_name`, by the name a
/// body spells (`exception_name::ILLEGAL_ARGUMENT` → `IllegalArgumentException`).
pub(super) const CLASS_CONSTANTS: &[(&str, &str)] = &[
    ("IO_EXCEPTION", "IOException"),
    ("FILE_NOT_FOUND", "FileNotFoundException"),
    ("PARSE_EXCEPTION", "ParseException"),
    ("INDEX_OUT_OF_BOUNDS", "IndexOutOfBoundsException"),
    ("ILLEGAL_ARGUMENT", "IllegalArgumentException"),
    ("NULL_POINTER", "NullPointerException"),
    ("ARITHMETIC", "ArithmeticException"),
    ("NO_SUCH_ELEMENT", "NoSuchElementException"),
    ("UNSUPPORTED_OPERATION", "UnsupportedOperationException"),
    ("ILLEGAL_STATE", "IllegalStateException"),
    ("TIMEOUT", "TimeoutException"),
    ("INTERRUPTED", "InterruptedException"),
];

/// The leaf of a possibly module-qualified exception name —
/// `"std/lang::IOException"` and `"IOException"` name the same class, and the
/// declarations are written bare while the runtime constants are qualified.
pub(super) fn short(name: &str) -> String {
    name.rsplit_once("::")
        .map_or_else(|| name.to_string(), |(_, leaf)| leaf.to_string())
}

/// How a raise names its class: a constant the scan can read, or the class the
/// caller passes in the parameter at `Forwarded`'s position.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ClassValue {
    Named(String),
    Forwarded(usize),
}

/// What one function's body can arm, and whether a raise in it named a class
/// the scan could not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RaisedClasses {
    /// The classes the body arms, by leaf name.
    pub(crate) classes: BTreeSet<String>,
    /// A raise whose class is neither constant nor a forwarded parameter. The
    /// crossing refuses it rather than reading "no class" off a set it could
    /// not build.
    pub(crate) unknown: bool,
}

impl RaisedClasses {
    /// `true` when the body can arm the slot at all — a known class or an
    /// unreadable one. A shim that arms nothing is not fallible.
    pub(crate) fn arms(&self) -> bool {
        self.unknown || !self.classes.is_empty()
    }
}
