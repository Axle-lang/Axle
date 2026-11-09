//! Compiler-version requirements — the `[package] axle = "…"` spelling a
//! manifest states, and whether a running compiler satisfies it.
//!
//! Versions break weekly at the pace a young language moves, and a build
//! against the wrong one fails somewhere unhelpful inside sema. The
//! requirement is one optional field, checked before any compile, with
//! the smallest spelling set that says what a project means:
//!
//! | written | means |
//! |---|---|
//! | `0.19` / `0.19.0` | that major.minor (any patch) |
//! | `>=0.19` / `>=0.19.3` | that version or newer |
//! | `=0.19.0` | exactly that version |
//!
//! Entry: a requirement string from a manifest, and the running version
//! the driver reports (`axle --version`'s spelling, dev suffix and all).
//! Exit: satisfied, or not, or an error naming the malformed part — a
//! requirement the tool cannot read must be an error, never a silent
//! pass.

/// The requirement a package states, checked against the version of the
/// tool about to compile it — the one message every driver that compiles
/// (build, run, check, the MCP server) hands back, so a project pinned to
/// another compiler is refused in the same words everywhere.
///
/// `requirement` is the `[package] axle` value, `None` when the package
/// states none; `running` is the driver's own version spelling.
pub fn enforce(running: &str, requirement: Option<&str>) -> Result<(), String> {
    let Some(req) = requirement else {
        return Ok(());
    };
    if satisfied(running, req)? {
        Ok(())
    } else {
        Err(format!(
            "project requires axle {}, but this is axle {}",
            req, running
        ))
    }
}

/// Whether `running` (e.g. `0.19.0-dev (abc1234)`) satisfies `req`.
///
/// The running spelling is the driver's own: a release reads `0.19.0`, a
/// dev build `0.19.0-dev (49b1927f1)` — the suffix is not a version
/// component and is stripped before comparing.
pub fn satisfied(running: &str, req: &str) -> Result<bool, String> {
    let req = req.trim();
    let (op, rest) = if let Some(r) = req.strip_prefix(">=") {
        (Op::AtLeast, r)
    } else if let Some(r) = req.strip_prefix('=') {
        (Op::Exact, r)
    } else {
        (Op::Compatible, req)
    };
    let required = parse_version(rest.trim()).ok_or_else(|| {
        format!("not a version requirement: `{req}` — write `0.19`, `>=0.19` or `=0.19.0`")
    })?;
    let actual = running_version(running)
        .ok_or_else(|| format!("cannot read the running axle version from `{running}`"))?;
    Ok(match op {
        // Every field the requirement states must match. The running version
        // always has a patch, so comparing the whole value would make `=0.19`
        // impossible to satisfy.
        Op::Exact => {
            actual.major == required.major
                && (required.minor.is_none() || actual.minor == required.minor)
                && (required.patch.is_none() || actual.patch == required.patch)
        }
        Op::AtLeast => actual >= required,
        // Compatible: the two share the requirement's stated fields — the
        // major and minor it names must match, so a breaking release is
        // caught and a patch bump is not.
        Op::Compatible => {
            actual.major == required.major
                && (required.minor.is_none() || actual.minor == required.minor)
        }
    })
}

/// The comparison a requirement spelling asks for.
enum Op {
    /// `X.Y[.Z]` — that major (and minor, when stated).
    Compatible,
    /// `>=X.Y[.Z]`.
    AtLeast,
    /// `=X.Y.Z`.
    Exact,
}

/// The version fields a requirement and a running compiler are compared
/// on. `None` means "not stated": the derived ordering puts it before any
/// stated value, which is what makes `0.19.0 >= 0.19` hold and
/// `0.18.3 >= 0.19` fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    /// First component; always stated.
    major: u64,
    /// Second component, when the spelling names one.
    minor: Option<u64>,
    /// Third component, when the spelling names one.
    patch: Option<u64>,
}

/// The version of the running compiler: its dev suffix (`-dev (49b1927f1)`) is
/// not a version component and is cut before the fields are read.
fn running_version(running: &str) -> Option<Version> {
    parse_version(running.split(['-', ' ', '(']).next().unwrap_or(running))
}

/// The version fields of `s`, which must be nothing else: the running
/// compiler's dev suffix is cut by the caller, so anything left over — `-beta`,
/// a second bound, trailing words — is not a version.
///
/// A part that is present but does not parse — `0.19.x`, `1.2.3.4` — makes
/// the whole read fail rather than reading as "unstated": a requirement the
/// tool cannot read must be an error, never a silent pass.
fn parse_version(s: &str) -> Option<Version> {
    let mut parts = s.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = match parts.next() {
        Some(p) => Some(p.parse().ok()?),
        None => None,
    };
    let patch = match parts.next() {
        Some(p) => Some(p.parse().ok()?),
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Version {
        major,
        minor,
        patch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compatible_requirement_pins_the_major_minor() {
        assert!(satisfied("0.19.0", "0.19").unwrap());
        assert!(satisfied("0.19.4", "0.19").unwrap());
        assert!(satisfied("0.19.0-dev (abc)", "0.19").unwrap());
        assert!(!satisfied("0.20.0", "0.19").unwrap());
        assert!(!satisfied("0.18.3", "0.19").unwrap());
    }

    #[test]
    fn test_at_least_requirement_admits_newer() {
        assert!(satisfied("0.19.0", ">=0.19").unwrap());
        assert!(satisfied("0.20.1", ">=0.19").unwrap());
        assert!(!satisfied("0.18.9", ">=0.19").unwrap());
        assert!(satisfied("0.19.3", ">=0.19.3").unwrap());
        assert!(!satisfied("0.19.2", ">=0.19.3").unwrap());
    }

    #[test]
    fn test_exact_requirement_takes_the_patch_seriously() {
        assert!(satisfied("0.19.0", "=0.19.0").unwrap());
        assert!(!satisfied("0.19.1", "=0.19.0").unwrap());
    }

    #[test]
    fn test_malformed_requirement_is_an_error_not_a_pass() {
        assert!(satisfied("0.19.0", "latest").is_err());
        assert!(satisfied("0.19.0", "").is_err());
        // A component that is present but not a number is not "unstated".
        assert!(satisfied("0.19.0", "0.19.x").is_err());
        assert!(satisfied("0.19.0", "0.19abc").is_err());
        assert!(satisfied("0.19.0", "0.19.0.1").is_err());
        // Nothing after the version is read as a second requirement or a note.
        assert!(satisfied("0.19.0", ">=0.19 || <0.21").is_err());
        assert!(satisfied("0.19.0", "0.19-beta").is_err());
        assert!(satisfied("0.19.0", "0.19 whatever").is_err());
    }

    #[test]
    fn test_exact_requirement_compares_the_fields_it_states() {
        assert_eq!(satisfied("0.19.0", "=0.19"), Ok(true));
        assert_eq!(satisfied("0.19.4", "=0.19.0"), Ok(false));
        assert_eq!(satisfied("0.20.0", "=0.19"), Ok(false));
    }

    #[test]
    fn test_a_space_after_the_operator_is_part_of_the_spelling() {
        assert_eq!(satisfied("0.19.0", ">= 0.19"), Ok(true));
    }

    #[test]
    fn test_dev_suffix_on_the_running_version_is_ignored() {
        assert_eq!(
            running_version("0.19.0-dev (49b1927f1)").unwrap(),
            Version {
                major: 0,
                minor: Some(19),
                patch: Some(0)
            }
        );
    }

    #[test]
    fn test_enforce_passes_an_absent_requirement_and_refuses_a_bad_one_by_name() {
        assert!(enforce("0.19.0-dev (abc)", None).is_ok());
        assert!(enforce("0.19.0-dev (abc)", Some(">=0.19")).is_ok());
        let err = enforce("0.19.0-dev (abc)", Some(">=9.99")).expect_err("pinned away");
        assert!(
            err.contains("project requires axle >=9.99") && err.contains("this is axle 0.19.0"),
            "the refusal names both versions, got: {err}"
        );
        // A requirement this tool cannot read is an error, never a pass.
        assert!(enforce("0.19.0", Some("latest")).is_err());
    }
}
