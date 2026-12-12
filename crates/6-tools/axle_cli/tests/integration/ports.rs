//! Ports, end to end: the target a build was asked for is the target
//! whose source reached the compiler.
//!
//! `axle_project`'s own tests pin the rules — which file a path resolves
//! to, and the three ways that can be wrong. What they cannot see is the
//! wiring above them: the CLI reads the target off `--target`, selects
//! the crate's port from it, and hands that to resolution. Nothing in a
//! unit test notices if the selection is dropped and every build silently
//! resolves for the host. That is the drift this file guards — a cross
//! build would produce an object for Linux out of the Windows source,
//! link cleanly against nothing, and fail only on a machine nobody here
//! has.
//!
//! So each test asserts the marker of the port it asked for **and** the
//! absence of the other's: a merge that folded in both files, or neither,
//! passes a one-sided assertion.

use std::path::{Path, PathBuf};
use std::{env, fs, process};

use axle_common::target::{Arch, Platform, Target, TargetFacts};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_cli::{pipeline, port_audit};
use axle_project::graph::ResolveError;
use axle_project::manifest::Manifest;
use axle_project::ports::{ActivePorts, PortResolveError, PortTable};

/// The marker each port returns, distinct per port so a merged unit says
/// which file it took.
const WIN_MARKER: &str = "port-took-win32";
const X11_MARKER: &str = "port-took-x11";

/// A throwaway project directory, removed by the caller.
fn scratch(tag: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("axle_ports_e2e_{}_{}", process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch project");
    dir
}

fn write(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent directory");
    }
    fs::write(path, body).expect("write module");
}

/// The unit's files as one text, for a marker search: which file carried
/// a marker is the resolver's business (its own tests), not this one's.
fn joined(files: &[axle_project::unit::UnitFile]) -> String {
    files
        .iter()
        .map(|f| f.sema_source.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A project whose `main` imports one per-port module. `dirs` names the
/// port directories to fill; one left out is the "not implemented by this
/// port" case.
fn project_with(tag: &str, dirs: &[(&str, &str)]) -> PathBuf {
    project_promising(tag, dirs, "")
}

/// The same, with a `[package] targets` line — the promise the
/// completeness and coverage checks are held to. Both port directories
/// are created either way, so a missing *file* is what a test varies and
/// not a missing directory (which is R7, a different refusal).
fn project_promising(tag: &str, dirs: &[(&str, &str)], targets: &str) -> PathBuf {
    let dir = scratch(tag);
    write(
        &dir.join("axle.toml"),
        &format!(
            "[package]\n\
             name = \"ports\"\n\
             version = \"0.1.0\"\n\
             {targets}\n\
             [port.win32]\n\
             when = {{ os = \"windows\" }}\n\
             dirs = [\"win32\"]\n\
             \n\
             [port.x11]\n\
             when = {{ os = \"linux\" }}\n\
             dirs = [\"x11\"]\n"
        ),
    );
    for port_dir in ["win32", "x11"] {
        fs::create_dir_all(dir.join("src/platform").join(port_dir)).expect("create port directory");
    }
    write(
        &dir.join("src/main.axle"),
        "use crate::platform::sys_name::SysName;\n\
         \n\
         fn main() : void {\n\
         \x20   Console::println(SysName::label());\n\
         }\n",
    );
    for (port_dir, marker) in dirs {
        write(
            &dir.join("src/platform")
                .join(port_dir)
                .join("sys_name.axle"),
            &format!(
                "class SysName {{\n\
                 \x20   pub static fn label() : string {{\n\
                 \x20       return \"{marker}\";\n\
                 \x20   }}\n\
                 }}\n"
            ),
        );
    }
    dir
}

/// The options a `--target <triple>` build carries.
fn opts_for(platform: Platform) -> PipelineOptions {
    PipelineOptions {
        target: Some(Target {
            os: platform,
            arch: Arch::X86_64,
        }),
        ..PipelineOptions::default()
    }
}

/// The port selection a build of `dir` for `platform` produces — the
/// whole chain the CLI runs, in one call.
fn ports_for(dir: &Path, platform: Platform) -> Result<ActivePorts, String> {
    let manifest = Manifest::load(dir).expect("manifest parses");
    let table = PortTable::from_manifest(&manifest).map_err(|e| format!("{e:?}"))?;
    let facts = TargetFacts::from(Target {
        os: platform,
        arch: Arch::X86_64,
    });
    ActivePorts::select(table, &facts).map_err(|e| format!("{e:?}"))
}

#[test]
fn test_resolve_for_windows_takes_only_the_win32_port() {
    let dir = project_with("win", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");

    let unit =
        axle_project::unit::unit(&dir.join("src/main.axle"), &ports).expect("resolve for windows");
    let source = joined(&unit.files);

    assert!(
        source.contains(WIN_MARKER),
        "a windows build must fold in the win32 port"
    );
    assert!(
        !source.contains(X11_MARKER),
        "a windows build must not fold in the x11 port"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_for_linux_takes_only_the_x11_port() {
    let dir = project_with("lin", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    let ports = ports_for(&dir, Platform::Linux).expect("a port applies");

    let unit =
        axle_project::unit::unit(&dir.join("src/main.axle"), &ports).expect("resolve for linux");
    let source = joined(&unit.files);

    assert!(
        source.contains(X11_MARKER),
        "a linux build must fold in the x11 port"
    );
    assert!(
        !source.contains(WIN_MARKER),
        "a linux build must not fold in the win32 port"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The one assertion that spans the whole toolchain: the port chosen by
/// resolution is the one whose code is in the emitted module. A target
/// threaded correctly into resolution and then dropped before codegen
/// would still pass the two tests above.
#[test]
fn test_cross_target_emit_carries_the_active_ports_code() {
    let dir = project_with("emit", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    let ports = ports_for(&dir, Platform::Linux).expect("a port applies");
    let entry = dir.join("src/main.axle");
    let opts = opts_for(Platform::Linux);

    let source = joined(
        &axle_project::unit::unit(&entry, &ports)
            .expect("resolve for linux")
            .files,
    );
    let out = dir.join("ports.ll");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        &source,
        &entry.to_string_lossy(),
        &out_str,
        EmitKind::Llvm,
        opts,
    )
    .expect("cross emit for linux must succeed");

    let ir = fs::read_to_string(&out).expect("emitted .ll must be readable");
    assert!(
        ir.contains(X11_MARKER),
        "the x11 port's string must reach the emitted module"
    );
    assert!(
        !ir.contains(WIN_MARKER),
        "the win32 port's string must not reach a linux module"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// R6 — the active port has no implementation and another does. Named,
/// not fallen back from.
#[test]
fn test_a_module_the_active_port_lacks_is_a_typed_error() {
    let dir = project_with("missing", &[("win32", WIN_MARKER)]);
    let ports = ports_for(&dir, Platform::Linux).expect("a port applies");

    let err = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect_err("a linux build of a win32-only module must fail");

    match err {
        ResolveError::PortResolve { error, .. } => match *error {
            PortResolveError::Unsupported {
                port, provided_by, ..
            } => {
                assert_eq!(port, "x11");
                assert_eq!(provided_by, vec!["win32"]);
            }
            other => panic!("expected an Unsupported port error, got {other:?}"),
        },
        other => panic!("expected a port-resolution error, got {other:?}"),
    }
    let _ = fs::remove_dir_all(&dir);
}

/// R4 — a portable file the active port also answers for.
#[test]
fn test_a_portable_module_shadowed_by_a_port_is_rejected() {
    let dir = project_with("ambiguous", &[("win32", WIN_MARKER)]);
    write(
        &dir.join("src/platform/sys_name.axle"),
        "class SysName {\n\
         \x20   pub static fn label() : string {\n\
         \x20       return \"port-took-portable\";\n\
         \x20   }\n\
         }\n",
    );
    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");

    let err = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect_err("two implementations of one path must fail");

    let ambiguous = matches!(
        &err,
        ResolveError::PortResolve { error, .. }
            if matches!(**error, PortResolveError::Ambiguous { .. })
    );
    assert!(ambiguous, "expected an Ambiguous port error, got {err:?}");
    let _ = fs::remove_dir_all(&dir);
}

/// R2 — declaring ports is declaring which backends exist. Asking for one
/// that is not among them is an error, not a silent absence.
#[test]
fn test_a_target_no_port_covers_is_refused_before_any_file_is_read() {
    let dir = project_with("uncovered", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    assert!(
        ports_for(&dir, Platform::MacOs).is_err(),
        "a project declaring only windows and linux ports does not build for macos"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The trap the port table closes, and the reason nothing is reserved: a
/// project that declares no port has no port directories at all, so a
/// directory called `linux` is an ordinary directory.
#[test]
fn test_without_a_port_table_no_directory_belongs_to_a_port() {
    let dir = scratch("undeclared");
    write(
        &dir.join("axle.toml"),
        "[package]\nname = \"plain\"\nversion = \"0.1.0\"\n",
    );
    write(
        &dir.join("src/main.axle"),
        "use crate::probes::scan::Scan;\n\
         \n\
         fn main() : void {\n\
         \x20   Console::println(Scan::label());\n\
         }\n",
    );
    write(
        &dir.join("src/probes/linux/scan.axle"),
        "class Scan {\n\
         \x20   pub static fn label() : string {\n\
         \x20       return \"captured\";\n\
         \x20   }\n\
         }\n",
    );

    let source = joined(
        &axle_project::unit::unit(&dir.join("src/main.axle"), &ActivePorts::default())
            .expect("resolution must not fail over an ordinary directory")
            .files,
    );
    assert!(
        !source.contains("captured"),
        "an undeclared `linux/` must not be reachable as a port directory"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The workspace a scratch project resolves to, for the checks that read
/// the manifest rather than the source.
fn workspace_of(dir: &Path) -> Result<axle_project::workspace::Workspace, String> {
    axle_project::workspace::load_workspace(dir).map_err(|e| format!("{e:?}"))
}

/// R8 — a port missing a seam another port has is a refusal, but only
/// once the project has promised to serve that port's target. The
/// promise is what turns a port being written into a port that is late.
#[test]
fn test_an_incomplete_port_is_refused_once_the_project_promises_its_target() {
    let dir = project_promising(
        "r8_promised",
        &[("win32", WIN_MARKER)],
        "targets = [\"x86_64-pc-windows-msvc\", \"x86_64-unknown-linux-gnu\"]\n",
    );
    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");
    let seams = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect("resolve for windows")
        .seams;
    let ws = workspace_of(&dir).expect("workspace loads");
    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .expect("root crate");

    let refusal = port_audit::completeness(root, &root.ports, &seams)
        .expect_err("a promised linux port missing the seam must be refused");
    assert!(
        refusal.contains("x11") && refusal.contains("sys_name"),
        "the refusal names the port and the module: {refusal}"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// The same project promising nothing builds: a half-written port is how
/// every port starts, and refusing it would leave no way to write one.
#[test]
fn test_an_incomplete_port_is_accepted_while_nothing_is_promised() {
    let dir = project_promising("r8_unpromised", &[("win32", WIN_MARKER)], "");
    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");
    let seams = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect("resolve for windows")
        .seams;
    let ws = workspace_of(&dir).expect("workspace loads");
    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .expect("root crate");

    assert!(
        port_audit::completeness(root, &root.ports, &seams).is_ok(),
        "an unpromised target owes no port"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// The promise is checked target by target, not only for the one being
/// built: a Windows build refuses a project that promises macOS with no
/// port for it, on the Windows machine, before compiling anything.
#[test]
fn test_a_promised_target_with_no_port_is_refused_on_any_machine() {
    let dir = project_promising(
        "coverage",
        &[("win32", WIN_MARKER), ("x11", X11_MARKER)],
        "targets = [\"x86_64-apple-darwin\"]\n",
    );
    let ws = workspace_of(&dir).expect("workspace loads");

    let refusal = port_audit::promised_coverage(&ws)
        .expect_err("a promised target no port serves must be refused");
    assert!(
        refusal.contains("x86_64-apple-darwin"),
        "the refusal names the target: {refusal}"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// A `targets` entry naming no target this compiler has is refused when
/// the manifest is read. A promise nobody can ask for is a promise
/// nothing checks, and a typo would read as one kept.
#[test]
fn test_an_unknown_triple_in_targets_is_refused() {
    let dir = project_promising(
        "unknown_triple",
        &[("win32", WIN_MARKER), ("x11", X11_MARKER)],
        "targets = [\"x86_64-unknown-linux-musl\"]\n",
    );

    assert!(
        workspace_of(&dir).is_err(),
        "a triple this compiler does not have is not a promise it can keep"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// R7 — a declared directory that exists nowhere. Its own refusal,
/// separate from a missing file, because the two have different fixes:
/// one is a typo in the manifest, the other is code to write.
#[test]
fn test_a_declared_directory_that_exists_nowhere_is_refused() {
    let dir = project_with("r7", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    fs::remove_dir_all(dir.join("src/platform/x11")).expect("drop the x11 directory");
    let ws = workspace_of(&dir).expect("workspace loads");

    let refusal = port_audit::declared_directories(&ws)
        .expect_err("a directory no file lives in must be refused");
    assert!(
        refusal.contains("x11"),
        "the refusal names the directory: {refusal}"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// The two entry points answer the same question.
///
/// `axle build <file>` names a file directly, and a file inside a project
/// is still part of it: `crate::` roots at the package's `src/` and a
/// seam resolves through the same port `axle build <dir>` would compile.
/// Guessing instead — the file's own folder, no ports — makes a file that
/// builds through its project fail through its own path, and fail as an
/// unknown type rather than as a missing backend, which is the one
/// failure this whole mechanism exists to prevent.
#[test]
fn test_a_file_named_directly_resolves_in_its_projects_context() {
    let dir = project_with("file_ctx", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    let entry = dir.join("src/main.axle");
    let facts = TargetFacts::from(Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    });

    let (root, ports) = axle_project::model::file_context(&entry, &facts);
    assert_eq!(
        axle_project::graph::canon(&root),
        axle_project::graph::canon(&dir.join("src")),
        "the crate root is the package's source directory, not the file's folder"
    );

    let source = joined(
        &axle_project::unit::unit_at(&entry, &root, &ports)
            .expect("resolve the named file")
            .files,
    );
    assert!(
        source.contains(WIN_MARKER),
        "the file's seam resolves through the project's port"
    );
    assert!(!source.contains(X11_MARKER), "and through only that one");

    let _ = fs::remove_dir_all(&dir);
}

/// A file with no manifest above it keeps the behaviour it always had:
/// its own directory is the crate root and no directory is a port's.
#[test]
fn test_a_file_outside_any_project_roots_at_its_own_directory() {
    let dir = scratch("file_loose");
    write(&dir.join("main.axle"), "fn main() : i32 { return 0; }\n");
    let facts = TargetFacts::from(Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    });

    let (root, ports) = axle_project::model::file_context(&dir.join("main.axle"), &facts);
    assert_eq!(
        axle_project::graph::canon(&root),
        axle_project::graph::canon(&dir)
    );
    assert!(ports.is_empty(), "no manifest, no ports");

    let _ = fs::remove_dir_all(&dir);
}

/// The check a promise is worth: does the *other* port still compile?
///
/// `missing_seam_files` answers "is the file there", which is a question
/// about the disk. Whether what is in it still says what its callers
/// expect is a question for sema — and sema needs no backend, so it can
/// be asked about a target this machine cannot link for. A port that
/// drifted out of its seam's shape is found here, on whatever machine the
/// author is sitting at, instead of on the first Linux box that tries.
#[test]
fn test_a_cross_check_analyses_the_other_ports_source() {
    let dir = scratch("cross_check");
    write(
        &dir.join("axle.toml"),
        "[package]\n\
         name = \"cross\"\n\
         version = \"0.1.0\"\n\
         \n\
         [port.win32]\n\
         when = { os = \"windows\" }\n\
         dirs = [\"win32\"]\n\
         \n\
         [port.x11]\n\
         when = { os = \"linux\" }\n\
         dirs = [\"x11\"]\n",
    );
    write(
        &dir.join("src/main.axle"),
        "use crate::platform::sys_name::SysName;\n\
         \n\
         fn main() : void {\n\
         \x20   Console::println(SysName::label());\n\
         }\n",
    );
    write(
        &dir.join("src/platform/win32/sys_name.axle"),
        &format!(
            "class SysName {{\n\
             \x20   pub static fn label() : string {{\n\
             \x20       return \"{WIN_MARKER}\";\n\
             \x20   }}\n\
             }}\n"
        ),
    );
    // The x11 port has the file — R8 is satisfied — and what is in it does
    // not compile.
    write(
        &dir.join("src/platform/x11/sys_name.axle"),
        "class SysName {\n\
         \x20   pub static fn label() : string {\n\
         \x20       return notAThing();\n\
         \x20   }\n\
         }\n",
    );

    let entry = dir.join("src/main.axle");
    let check = |platform: Platform| {
        let ports = ports_for(&dir, platform).expect("a port applies");
        let files = axle_project::unit::unit(&entry, &ports)
            .expect("resolution succeeds either way")
            .files;
        pipeline::run_check_pipeline_unit(&files, opts_for(platform))
    };

    assert!(
        check(Platform::Windows).is_ok(),
        "the host's port is sound, and the broken one is not in its unit"
    );
    assert!(
        check(Platform::Linux).is_err(),
        "checking for linux must analyse the x11 port and reject it"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// `@target` is the port rule at a declaration's granularity, and the
/// property that makes it worth having is the *ordering*: a declaration
/// this target does not select is removed before a name is registered,
/// so it never has to typecheck against a world it was not written for.
///
/// The source below proves it by being uncompilable for one target and
/// fine for the other — the linux declaration calls a function that
/// exists nowhere. A filter running after name resolution, or not at
/// all, fails the windows half.
#[test]
fn test_a_declaration_another_target_selects_is_never_typechecked() {
    let dir = scratch("target_decl");
    write(
        &dir.join("main.axle"),
        "@target(os = linux)\n\
         fn pick() : i32 { return thisExistsNowhere(); }\n\
         \n\
         @target(os = windows)\n\
         fn pick() : i32 { return 7; }\n\
         \n\
         fn main() : i32 { return pick(); }\n",
    );
    let entry = dir.join("main.axle");
    let source = fs::read_to_string(&entry).expect("read the scratch source");

    let check = |platform: Platform| {
        pipeline::run_check_pipeline_with_opts(
            &source,
            &entry.to_string_lossy(),
            opts_for(platform),
        )
    };

    assert!(
        check(Platform::Windows).is_ok(),
        "the linux declaration is removed before it can fail to resolve"
    );
    assert!(
        check(Platform::Linux).is_err(),
        "and for linux it is the one that compiles, so it must fail"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// The same target decides a port's files and a declaration's
/// `@target` — one mechanism, two granularities. A build that read one
/// and not the other would compile a program neither target describes.
#[test]
fn test_one_target_decides_both_the_port_and_the_declaration() {
    let dir = project_with("both", &[("win32", WIN_MARKER), ("x11", X11_MARKER)]);
    write(
        &dir.join("src/main.axle"),
        "use crate::platform::sys_name::SysName;\n\
         \n\
         @target(os = windows)\n\
         fn label() : string { return \"decl-windows\"; }\n\
         \n\
         @target(os = linux)\n\
         fn label() : string { return \"decl-linux\"; }\n\
         \n\
         fn main() : void {\n\
         \x20   Console::println(SysName::label());\n\
         \x20   Console::println(label());\n\
         }\n",
    );

    let ports = ports_for(&dir, Platform::Linux).expect("a port applies");
    let files = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect("resolve")
        .files;
    let out = dir.join("both.ll");
    pipeline::compile_emit_unit(
        &files,
        &out.to_string_lossy(),
        EmitKind::Llvm,
        opts_for(Platform::Linux),
    )
    .expect("emit for linux");

    let ir = fs::read_to_string(&out).expect("read the emitted module");
    assert!(ir.contains(X11_MARKER), "the port's file");
    assert!(ir.contains("decl-linux"), "and the declaration");
    assert!(!ir.contains(WIN_MARKER), "not the other port's");
    assert!(!ir.contains("decl-windows"), "not the other declaration");

    let _ = fs::remove_dir_all(&dir);
}

/// R9 — the check a file listing cannot make.
///
/// Both ports have `sys_clock.axle`, so R8 is satisfied; one of them
/// declares `frequency()` and the other `freqHz()`. Without this the
/// author learns of it as `Method 'frequency' not found` at a call site
/// in a portable file that never mentions a port — and only when
/// somebody compiles for the other target.
///
/// The refusal carries both halves, because the disagreement is
/// symmetric: shown one port at a time it reads as the wrong port's
/// fault.
#[test]
fn test_two_ports_implementing_a_seam_differently_are_refused() {
    let dir = scratch("surface");
    write(
        &dir.join("axle.toml"),
        "[package]\n\
         name = \"surface\"\n\
         version = \"0.1.0\"\n\
         targets = [\"x86_64-pc-windows-msvc\", \"x86_64-unknown-linux-gnu\"]\n\
         \n\
         [port.win32]\n\
         when = { os = \"windows\" }\n\
         dirs = [\"win32\"]\n\
         \n\
         [port.x11]\n\
         when = { os = \"linux\" }\n\
         dirs = [\"x11\"]\n",
    );
    write(
        &dir.join("src/main.axle"),
        "use crate::platform::sys_clock::SysClock;\n\
         \n\
         fn main() : i32 {\n\
         \x20   var c : SysClock = new SysClock();\n\
         \x20   return c.frequency() as i32;\n\
         }\n",
    );
    write(
        &dir.join("src/platform/win32/sys_clock.axle"),
        "pub class SysClock {\n\
         \x20   constructor() {}\n\
         \x20   fn frequency(self) : i64 { return 1; }\n\
         }\n",
    );
    write(
        &dir.join("src/platform/x11/sys_clock.axle"),
        "pub class SysClock {\n\
         \x20   constructor() {}\n\
         \x20   fn freqHz(self) : i64 { return 1; }\n\
         }\n",
    );

    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");
    let seams = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect("the host's port resolves — its file has the method")
        .seams;
    let ws = workspace_of(&dir).expect("workspace loads");
    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .expect("root crate");

    let refusal = port_audit::completeness(root, &root.ports, &seams)
        .expect_err("two surfaces for one seam must be refused");

    assert!(
        refusal.contains("frequency") && refusal.contains("freqHz"),
        "both halves are named: {refusal}"
    );
    assert!(
        refusal.contains("win32") && refusal.contains("x11"),
        "and both ports: {refusal}"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// Same names on both sides: nothing to say. Without this the guard above
/// could pass by the comparison rejecting everything.
#[test]
fn test_two_ports_agreeing_on_a_seams_surface_are_accepted() {
    let dir = scratch("surface_ok");
    write(
        &dir.join("axle.toml"),
        "[package]\n\
         name = \"surfaceok\"\n\
         version = \"0.1.0\"\n\
         targets = [\"x86_64-pc-windows-msvc\", \"x86_64-unknown-linux-gnu\"]\n\
         \n\
         [port.win32]\n\
         when = { os = \"windows\" }\n\
         dirs = [\"win32\"]\n\
         \n\
         [port.x11]\n\
         when = { os = \"linux\" }\n\
         dirs = [\"x11\"]\n",
    );
    write(
        &dir.join("src/main.axle"),
        "use crate::platform::sys_clock::SysClock;\n\
         \n\
         fn main() : i32 {\n\
         \x20   var c : SysClock = new SysClock();\n\
         \x20   return c.frequency() as i32;\n\
         }\n",
    );
    for port_dir in ["win32", "x11"] {
        write(
            &dir.join("src/platform")
                .join(port_dir)
                .join("sys_clock.axle"),
            "pub class SysClock {\n\
             \x20   constructor() {}\n\
             \x20   fn frequency(self) : i64 { return 1; }\n\
             }\n",
        );
    }

    let ports = ports_for(&dir, Platform::Windows).expect("a port applies");
    let seams = axle_project::unit::unit(&dir.join("src/main.axle"), &ports)
        .expect("resolve")
        .seams;
    let ws = workspace_of(&dir).expect("workspace loads");
    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .expect("root crate");

    assert!(
        port_audit::completeness(root, &root.ports, &seams).is_ok(),
        "agreeing surfaces are not a refusal"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// `target::os` is the same selection at a *value*'s granularity, and it
/// is the half a `check` cannot see: the declaration filter shows up as a
/// name that fails to resolve, while a wrong `target::os` resolves fine
/// and simply answers for the wrong machine. So the assertion has to read
/// the lowered program, not the verdict.
///
/// Both targets are compiled from one source and the emitted HIR is read
/// back: the scrutinee is a literal variant by then, so the constant the
/// arms are chosen from is visible, and the other target's variant must
/// not be.
#[test]
fn test_a_target_axis_value_follows_the_target_it_was_built_for() {
    let dir = scratch("target_value");
    let entry = dir.join("main.axle");
    write(
        &entry,
        "fn main() : i32 {\n\
        \x20   return match target::os {\n\
        \x20       TargetOs::WINDOWS => 0,\n\
        \x20       TargetOs::MACOS => 0,\n\
        \x20       TargetOs::LINUX => 0,\n\
        \x20   };\n\
         }\n",
    );
    let source = fs::read_to_string(&entry).expect("read the scratch source");

    let hir_for = |platform: Platform, tag: &str| -> String {
        let out = dir.join(format!("{tag}.hir"));
        compile_emit_with_opts(
            &source,
            &entry.to_string_lossy(),
            &out.to_string_lossy(),
            EmitKind::Hir,
            opts_for(platform),
        )
        .expect("emitting HIR for a target must succeed");
        fs::read_to_string(&out).expect("emitted .hir must be readable")
    };

    let linux = hir_for(Platform::Linux, "linux");
    assert!(
        linux.contains("TargetOs::LINUX") && !linux.contains("TargetOs::WINDOWS"),
        "a linux build must substitute LINUX and keep no other variant as a scrutinee"
    );

    let windows = hir_for(Platform::Windows, "windows");
    assert!(
        windows.contains("TargetOs::WINDOWS") && !windows.contains("TargetOs::LINUX"),
        "and a windows build of the same source must substitute WINDOWS"
    );

    let _ = fs::remove_dir_all(&dir);
}
