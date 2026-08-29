//! Local-module resolution — thin CLI wrapper over `axle_project::merge`.
//!
//! The pure resolution + import-discovery graph live in `axle_project`
//! (shared with the LSP so neither driver depends on the other). This
//! wrapper keeps the CLI's public API and renders any [`ResolveError`]
//! against the offending file's own source, exactly as before.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use axle_common::target::TargetFacts;
use axle_project::{
    ActivePorts, CrateSource, PortError, PortResolveError, ResolveError, SurfaceGap, Workspace,
    WorkspaceError,
};

use crate::errors;

/// Render a resolve error against the offending file. Returns `()` so the
/// callers keep their `Result<_, ()>` shape.
fn report(e: ResolveError) {
    match e {
        ResolveError::Read { path, msg } => {
            eprintln!("error: cannot read module `{}`: {}", path.display(), msg)
        }
        ResolveError::Lex {
            path,
            source,
            errors,
        } => errors::print_lex_errors(&path.to_string_lossy(), &source, &errors),
        ResolveError::Parse {
            path,
            source,
            errors,
        } => errors::print_parse_errors(&path.to_string_lossy(), &source, &errors),
        ResolveError::PortResolve { path, error } => report_port_resolve(&path, &error),
        ResolveError::PortTable { dir, error } => report_ports(&dir, &error),
        ResolveError::ImportTooDeep { path, depth } => eprintln!(
            "error: import chain too deep at `{}` ({} levels) — possible import cycle \
             or a generated project exceeding the resolver's depth limit",
            path.display(),
            depth,
        ),
    }
}

/// Render a module path that resolves to the wrong number of files:
/// answered twice, or by no port this build compiles.
///
/// Each is printed with the *fix* rather than the rule — the author has a
/// file to delete or a file to write, and the message names which.
fn report_port_resolve(path: &Path, error: &PortResolveError) {
    match error {
        PortResolveError::Ambiguous {
            portable,
            port,
            in_port,
        } => {
            eprintln!(
                "error: `{}` imports a module implemented twice:",
                readable(path)
            );
            eprintln!("  portable:      {}", readable(portable));
            eprintln!("  port `{port}`: {}", readable(in_port));
            eprintln!(
                "note: a module path resolves to one file. Delete the portable one if the \
                 module belongs to a port, or the port's one if it does not."
            );
        }
        PortResolveError::AmbiguousWithinPort {
            port,
            first,
            second,
        } => {
            eprintln!(
                "error: `{}` imports a module port `{port}` implements twice:",
                readable(path)
            );
            eprintln!("  {}", readable(first));
            eprintln!("  {}", readable(second));
            eprintln!(
                "note: which one compiled would depend on the order the directories were \
                 written in `axle.toml`. Delete one."
            );
        }
        PortResolveError::Unsupported {
            module,
            port,
            provided_by,
            candidates,
        } => {
            eprintln!(
                "error: `{}` imports `{module}`, which port `{port}` does not implement",
                readable(path),
            );
            eprintln!("  implemented by: {}", provided_by.join(", "));
            eprintln!("note: port `{port}` could carry it at:");
            for candidate in candidates {
                eprintln!("        {}", readable(candidate));
            }
        }
    }
}

/// Render a port-table failure — a manifest that does not describe a
/// buildable project.
fn report_ports(dir: &Path, error: &PortError) {
    eprintln!("error: {}", describe_ports(dir, error));
}

/// A path as a reader recognises it.
///
/// Two shapes reach a diagnostic and neither is readable. Canonicalising
/// on Windows yields the extended-length form, so the line opens with
/// four punctuation characters the reader has to parse before seeing a
/// file. And a path built by joining a dependency's relative location
/// keeps its `..` hops — `examples/hello/../../src/lib.axle` names the
/// right file and describes a walk nobody took.
///
/// Public because the commands live in the binary beside this library, and
/// a path printed by `axle ports` and one printed by a refusal must read
/// the same way.
///
/// Both are flattened for **display only**; every path the compiler acts
/// on keeps what it had. The `..` folding is lexical on purpose: it
/// touches no filesystem, so rendering a diagnostic cannot fail or
/// block, and the answer is the same on a machine where the file has
/// since moved.
pub fn readable(path: &Path) -> String {
    const EXTENDED_LENGTH_PREFIX: &str = r"\\?\";
    let mut folded = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // A `..` after a normal segment cancels it; one with nothing
            // to cancel (a relative path that climbs above its own start)
            // is kept, because dropping it would name a different file.
            Component::ParentDir
                if matches!(folded.components().next_back(), Some(Component::Normal(_))) =>
            {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let shown = folded.display().to_string();
    shown
        .strip_prefix(EXTENDED_LENGTH_PREFIX)
        .map(str::to_string)
        .unwrap_or(shown)
}

/// A port-table failure as one string, so a caller that returns errors
/// rather than printing them says the same thing this does.
pub fn describe_ports(dir: &Path, error: &PortError) -> String {
    let where_ = readable(&dir.join("axle.toml"));
    let body = match error {
        PortError::UnknownAxisValue {
            port,
            axis,
            value,
            valid,
        } => format!(
            "port `{port}` has `{axis} = \"{value}\"`, which is not an {axis}\n\
             note: valid values are {}",
            valid.join(", ")
        ),
        PortError::UndeclaredFeature { port, feature } => format!(
            "port `{port}` requires feature `{feature}`, which `[features]` does not \
             declare\n\
             note: a feature nobody declared can never be on, so this port could never apply"
        ),
        PortError::NoDirectories { port } => {
            format!("port `{port}` lists no `dirs`, so nothing could resolve through it")
        }
        PortError::NoPortForTarget { target, ports } => format!(
            "no port applies to `{target}`\nnote: this project declares {}",
            ports.join(", ")
        ),
        PortError::UnknownTarget { target, valid } => format!(
            "`targets` names `{target}`, which is not a target this compiler has\n\
             note: valid targets are {}",
            valid.join(", ")
        ),
        PortError::AmbiguousPorts {
            target,
            first,
            second,
        } => format!(
            "ports `{first}` and `{second}` both apply to `{target}`, and neither is \
             narrower\n\
             note: exactly one port is active for a target. Narrow one `when`, or drop one."
        ),
        PortError::UnusedDirectory { port, dir } => {
            format!("port `{port}` declares directory `{dir}`, which exists nowhere under `src/`")
        }
        PortError::SeamSurfaceGap { module, gaps } => format!(
            "`{module}` is implemented with different surfaces:\n{}\n\
             note: a portable file sees one shape whichever port answers it, so a \
             name declared in one port and not another is a call that compiles for \
             one target and fails for the other.",
            join_lines(gaps.iter().map(surface_gap))
        ),
        PortError::IncompletePort {
            port,
            module,
            provided_by,
            candidates,
        } => format!(
            "port `{port}` does not implement `{module}`, which {} does\n\
             note: port `{port}` could carry it at:\n{}",
            provided_by.join(", "),
            candidate_list(candidates)
        ),
    };
    format!("{where_}: {body}")
}

/// One port's half of a surface disagreement: the names it does not
/// declare, and the file that would carry them.
fn surface_gap(gap: &SurfaceGap) -> String {
    let names = join_lines(gap.missing.iter().map(|(name, declared_by)| {
        format!(
            "  port `{}` does not declare `{name}` — {} does",
            gap.port,
            declared_by.join(", ")
        )
    }));
    format!("{names}\n      in {}", readable(&gap.file))
}

/// The files a port could carry a module in, one per line.
fn candidate_list(candidates: &[PathBuf]) -> String {
    join_lines(
        candidates
            .iter()
            .map(|c| format!("        {}", readable(c))),
    )
}

fn join_lines(parts: impl Iterator<Item = String>) -> String {
    parts.collect::<Vec<_>>().join("\n")
}

/// Resolve one **file** — the `axle build <file>` path — in the context of
/// whatever project owns it.
///
/// A file inside a project is part of that project even when it is named
/// directly: its `crate::` paths root at the package's source directory,
/// and the ones that reach a seam resolve through the port `facts`
/// selects. Guessing instead (the file's own folder, no ports) makes the
/// same file build through `axle build <dir>` and fail through
/// `axle build <file>`, with the missing backend surfacing as an unknown
/// type far from its cause.
///
/// A file with no manifest above it roots at its own directory with no
/// ports, which is every sample and scratch file.
#[allow(clippy::result_unit_err)]
pub fn resolve_file(entry: &Path, facts: &TargetFacts) -> Result<String, ()> {
    let (root, ports) = axle_project::file_context(entry, facts);
    axle_project::merge::resolve_at(entry, &root, &ports)
        .map(|(source, _)| source)
        .map_err(report)
}

/// The same resolution, per file: each module kept separate with its own
/// text, so a span addresses the file its author wrote instead of a
/// concatenation of the closure.
#[allow(clippy::result_unit_err)]
pub fn unit_file(entry: &Path, facts: &TargetFacts) -> Result<Vec<axle_project::UnitFile>, ()> {
    let (root, ports) = axle_project::file_context(entry, facts);
    axle_project::unit_at(entry, &root, &ports)
        .map(|u| u.files)
        .map_err(report)
}

/// The same resolution, keeping the seams — the module paths portable
/// code reached through the active port, which is what the completeness
/// check compares every port against.
#[allow(clippy::result_unit_err)]
pub fn resolve_with_seams(
    entry: &Path,
    ports: &ActivePorts,
) -> Result<(String, BTreeSet<(PathBuf, String)>), ()> {
    axle_project::merge::resolve(entry, ports).map_err(report)
}

/// A resolved unit and the seams its portable code reached through the
/// active port.
pub type UnitWithSeams = (Vec<axle_project::UnitFile>, BTreeSet<(PathBuf, String)>);

/// The per-file unit, keeping the seams — the module paths portable code
/// reached through the active port, which is what the completeness check
/// compares every port against.
#[allow(clippy::result_unit_err)]
pub fn unit_with_seams(entry: &Path, ports: &ActivePorts) -> Result<UnitWithSeams, ()> {
    axle_project::unit(entry, ports)
        .map(|u| (u.files, u.seams))
        .map_err(report)
}

/// Render a workspace-resolution error.
fn report_ws(e: WorkspaceError) {
    match e {
        WorkspaceError::Manifest { dir, msg } => {
            eprintln!("error: {}: {}", dir.display(), msg)
        }
        WorkspaceError::MissingDependency { from, name, dir } => eprintln!(
            "error: dependency `{}` of `{}` has no axle.toml at {}",
            name,
            from.display(),
            dir.display()
        ),
        WorkspaceError::PortTable { dir, error } => report_ports(&dir, &error),
        WorkspaceError::Cycle { path } => {
            eprintln!(
                "error: dependency cycle between crates: {}",
                path.join(" → ")
            )
        }
        WorkspaceError::DepGraphTooDeep { name, depth } => eprintln!(
            "error: crate dependency chain too deep at `{}` ({} levels) — \
             possible cycle or a generated workspace exceeding the depth limit",
            name, depth,
        ),
    }
}

/// Build the crate dependency graph rooted at `project_dir`.
#[allow(clippy::result_unit_err)]
pub fn load_workspace(project_dir: &Path) -> Result<Workspace, ()> {
    load_workspace_with_features(project_dir, &[])
}

/// The same, with `--features` applied to the root crate.
///
/// The three commands that read a project — build, check, ports — go
/// through this one, so a port active for a build is the port the check
/// analyses and the listing marks. A flag honoured by one of them and
/// not the others would answer three different questions.
#[allow(clippy::result_unit_err)]
pub fn load_workspace_with_features(
    project_dir: &Path,
    features: &[String],
) -> Result<Workspace, ()> {
    axle_project::load_workspace_with_features(project_dir, features).map_err(report_ws)
}

/// Resolve every crate of a workspace into its own merged source (cross-
/// crate `use` kept). Lex / parse failures are printed and surface as
/// `Err(())`.
#[allow(clippy::result_unit_err)]
pub fn resolve_workspace(ws: &Workspace, facts: &TargetFacts) -> Result<Vec<CrateSource>, ()> {
    axle_project::resolve_workspace(ws, facts).map_err(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dependency's root is built by joining its relative location, so
    /// a path in a diagnostic arrives describing a walk nobody took:
    /// `examples/hello/../../src/lib.axle`. The reader has to undo it
    /// mentally to see which file is meant.
    #[test]
    fn test_readable_folds_the_hops_a_dependency_join_leaves_behind() {
        let joined = Path::new("examples")
            .join("hello")
            .join("..")
            .join("..")
            .join("src")
            .join("lib.axle");
        assert_eq!(
            readable(&joined),
            Path::new("src").join("lib.axle").display().to_string()
        );
    }

    /// A `..` with nothing to cancel names a different file if dropped,
    /// so it stays. The folding is a rendering aid, not a resolution.
    #[test]
    fn test_readable_keeps_a_hop_that_climbs_above_its_own_start() {
        let climbing = Path::new("..").join("sibling").join("src");
        assert_eq!(
            readable(&climbing),
            Path::new("..")
                .join("sibling")
                .join("src")
                .display()
                .to_string()
        );
    }

    #[test]
    fn test_readable_drops_a_no_op_current_directory_segment() {
        let noisy = Path::new(".").join("src").join("main.axle");
        assert_eq!(
            readable(&noisy),
            Path::new("src").join("main.axle").display().to_string()
        );
    }
}
