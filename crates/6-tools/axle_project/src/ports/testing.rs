//! Fixtures the port tests share: a manifest built from parts.
//!
//! One copy, because the three test modules assert about the same
//! `[port.<name>]` shape and a second spelling of it would let two of
//! them agree with each other and not with the manifest.

use axle_common::target::{Arch, Platform, Target, TargetFacts};

use crate::manifest::{Manifest, OneOrMany, PortSection, WhenSection};

/// One `[port.<name>]` section pinned to `os`, carrying `dirs`.
pub fn section(os: &str, dirs: &[&str]) -> PortSection {
    PortSection {
        when: WhenSection {
            os: Some(OneOrMany::One(os.to_string())),
            arch: None,
            feature: None,
        },
        dirs: dirs.iter().map(|d| (*d).to_string()).collect(),
    }
}

/// A manifest carrying exactly `entries` as its port table.
pub fn table(entries: Vec<(&str, PortSection)>) -> Manifest {
    let mut m = Manifest::for_tests();
    for (name, s) in entries {
        m.port.insert(name.to_string(), s);
    }
    m
}

/// The facts of a plain Linux build.
pub fn linux() -> TargetFacts {
    TargetFacts::from(Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    })
}
