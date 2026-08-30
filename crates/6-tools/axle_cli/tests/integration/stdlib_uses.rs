//! Stdlib `use`-resolution checks plus the multi-crate workspace
//! build+run smoke test. The former assert that `use std::…` imports
//! pass semantic analysis; the latter proves the whole multi-crate
//! chain (workspace graph → per-crate sema → crate-symbol mangling →
//! link → run) end to end.

use crate::support::workspace_root;
use axle_cli::pipeline::{run_check_pipeline, EmitKind, PipelineOptions};
use std::fs;

#[test]
fn stdlib_use_file() {
    let source = r#"
use std::io::File;

fn main() : void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_use_file.axle").is_ok(),
        "stdlib File `use` should pass semantic analysis"
    );
}

#[test]
fn stdlib_use_atomic_integer() {
    let source = r#"
use std::concurrent::AtomicI32;

fn main() : void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_use_atomic.axle").is_ok(),
        "stdlib AtomicI32 `use` should pass semantic analysis"
    );
}

#[test]
fn stdlib_multiple_uses() {
    let source = r#"
use std::io::File;
use std::net::HttpClient;
use std::concurrent::AtomicI32;

fn helper() : void {
}

fn main() : void {
    helper();
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_multiple_uses.axle").is_ok(),
        "multiple stdlib `use` directives should pass semantic analysis"
    );
}

/// A `bin` crate that `use`s a `pub fn` from a path-dependency `lib`
/// crate must build, link, and run to the dependency's result — proving
/// the whole multi-crate chain (workspace graph → per-crate sema →
/// crate-symbol mangling → link).
#[test]
fn workspace_bin_calls_lib_pub_fn_and_runs() {
    use std::process::Command;

    let base = workspace_root()
        .join("target")
        .join(format!("it_ws_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib_src = base.join("mathx").join("src");
    fs::create_dir_all(&lib_src).unwrap();
    fs::write(
        base.join("mathx").join("axle.toml"),
        "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
    )
    .unwrap();
    fs::write(
        lib_src.join("lib.axle"),
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    )
    .unwrap();
    let app = base.join("app");
    let app_src = app.join("src");
    fs::create_dir_all(&app_src).unwrap();
    fs::write(
        app.join("axle.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
    )
    .unwrap();
    fs::write(
        app_src.join("main.axle"),
        "use mathx::triple;\nfn main() : i32 { return triple(7); }\n",
    )
    .unwrap();

    let ws = axle_cli::project::load_workspace(&app).expect("load workspace");
    assert_eq!(ws.crates.len(), 2, "lib + bin");
    let sources =
        axle_cli::project::resolve_workspace(&ws, &axle_common::target::TargetFacts::host())
            .expect("resolve workspace");
    // The output binary must not collide with the `app` crate directory,
    // or the linker cannot open it for writing.
    let exe = base.join(if cfg!(windows) {
        "app_bin.exe"
    } else {
        "app_bin"
    });

    // The compile + link pipeline is concurrency-safe (subprocess
    // linker, per-thread scratch dirs) and the output path is unique to
    // this test's PID-keyed dir, so no cross-test serialisation is
    // needed even while the sample harnesses fan out concurrently.
    axle_cli::pipeline::compile_workspace_emit(
        &sources,
        ws.root,
        &exe.to_string_lossy(),
        EmitKind::Binary,
        &PipelineOptions::default(),
    )
    .expect("workspace build should succeed");

    let out = Command::new(&exe).output().expect("run workspace binary");
    assert_eq!(
        out.status.code(),
        Some(21),
        "triple(7) should exit 21; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&base);
}

/// A `pub use` is a re-export: the crate that writes it hands the name on to
/// its own dependents, which then reach the original item without ever
/// naming the crate it was declared in.
///
/// Three crates are the minimum that can show it. `core` declares the
/// function, `facade` re-exports it and declares nothing of its own, and
/// `app` imports it from `facade`. If the re-export were a no-op — which it
/// was, the `Use` arm of `record_exports` being a deliberate blank — `app`
/// would fail to resolve the name and the build would stop before linking.
#[test]
fn workspace_pub_use_reexports_a_dependency_item() {
    use std::process::Command;

    let base = workspace_root()
        .join("target")
        .join(format!("it_reexport_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);

    let core_src = base.join("corex").join("src");
    fs::create_dir_all(&core_src).unwrap();
    fs::write(
        base.join("corex").join("axle.toml"),
        "[package]
name = \"corex\"
kind = \"lib\"
",
    )
    .unwrap();
    fs::write(
        core_src.join("lib.axle"),
        "pub fn quadruple(x : i32) : i32 { return x * 4; }
",
    )
    .unwrap();

    // The façade owns no item — its whole export surface is the re-export.
    let facade_src = base.join("facade").join("src");
    fs::create_dir_all(&facade_src).unwrap();
    fs::write(
        base.join("facade").join("axle.toml"),
        "[package]
name = \"facade\"
kind = \"lib\"

[dependencies]
corex = { path = \"../corex\" }
",
    )
    .unwrap();
    fs::write(
        facade_src.join("lib.axle"),
        "pub use corex::quadruple;
",
    )
    .unwrap();

    let app = base.join("app");
    let app_src = app.join("src");
    fs::create_dir_all(&app_src).unwrap();
    fs::write(
        app.join("axle.toml"),
        "[package]
name = \"app\"

[dependencies]
facade = { path = \"../facade\" }
corex = { path = \"../corex\" }
",
    )
    .unwrap();
    fs::write(
        app_src.join("main.axle"),
        "use facade::quadruple;
fn main() : i32 { return quadruple(6); }
",
    )
    .unwrap();

    let ws = axle_cli::project::load_workspace(&app).expect("load workspace");
    let sources =
        axle_cli::project::resolve_workspace(&ws, &axle_common::target::TargetFacts::host())
            .expect("resolve workspace");
    let exe = base.join(if cfg!(windows) {
        "reexport_bin.exe"
    } else {
        "reexport_bin"
    });

    axle_cli::pipeline::compile_workspace_emit(
        &sources,
        ws.root,
        &exe.to_string_lossy(),
        EmitKind::Binary,
        &PipelineOptions::default(),
    )
    .expect("a re-exported item must resolve through the facade crate");

    let out = Command::new(&exe).output().expect("run workspace binary");
    assert_eq!(
        out.status.code(),
        Some(24),
        "quadruple(6) reached through a `pub use` should exit 24; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&base);
}
