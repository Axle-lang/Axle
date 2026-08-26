//! One of each macro the gate forbids, plus the hollow `.expect("")`.

/// A crash with no diagnostic where a typed error belongs.
pub fn classify(kind: u32) -> &'static str {
    match kind {
        0 => "leaf",
        1 => "branch",
        _ => panic!("unknown kind"),
    }
}

/// The same crash under three other spellings.
pub fn spellings(kind: u32) -> u32 {
    match kind {
        0 => unreachable!("no caller passes zero"),
        1 => todo!(),
        2 => unimplemented!(),
        _ => kind,
    }
}

/// An `.expect` that documents nothing is no better than `.unwrap()`.
pub fn hollow(v: Option<u32>) -> u32 {
    v.expect("")
}
