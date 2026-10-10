//! Stdlib `use`-resolution checks plus the multi-crate workspace
//! build+run smoke test. The former assert that `use std::…` imports
//! pass semantic analysis; the latter proves the whole multi-crate
//! chain (workspace graph → per-crate sema → crate-symbol mangling →
//! link → run) end to end.

use std::{fs, process};

use axle_common::target::TargetFacts;

use axle_cli::pipeline::{run_check_pipeline, EmitKind, PipelineOptions};
use axle_cli::{pipeline, project};

use crate::support::workspace_root;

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
        .join(format!("it_ws_{}", process::id()));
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

    let ws = project::load_workspace(&app).expect("load workspace");
    assert_eq!(ws.crates.len(), 2, "lib + bin");
    let sources = project::resolve_workspace(&ws, &TargetFacts::host()).expect("resolve workspace");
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
    pipeline::compile_workspace_emit(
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

/// A `pub static` field of a `pub` class is readable from a dependent crate,
/// under its own name and under an import alias, while a non-`pub` one is not.
///
/// A static field is registered as a global named `Class::FIELD`, and no `use`
/// ever names one: a dependent imports the *class* and writes
/// `Flags::RESIZABLE`. So the entry has to travel with the class, and it did
/// not — the export walk carried the type and stopped there, so the path
/// resolved to the type and the read came back typed `Flags`.
///
/// What that cost is the whole point of the feature: a published constant had
/// to be a top-level `const` with a prefix in its name, which is exactly what a
/// class-qualified static exists to make unnecessary.
///
/// The three readings are one test because they are one rule. The alias case is
/// not a variation: the key is spelled from the **type's** name, so `F` and
/// `Flags` must reach the same slot — and a fix that keyed the import by the
/// local alias would pass the first reading and fail the second.
#[test]
fn workspace_reads_a_dependency_class_static_field() {
    use std::process::Command;

    let base = workspace_root()
        .join("target")
        .join(format!("it_statics_{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib_src = base.join("liba").join("src");
    fs::create_dir_all(&lib_src).unwrap();
    fs::write(
        base.join("liba").join("axle.toml"),
        "[package]\nname = \"liba\"\nkind = \"lib\"\n",
    )
    .unwrap();
    fs::write(
        lib_src.join("lib.axle"),
        "pub class Flags {\n\
         \x20   pub static RESIZABLE : i32 = 1;\n\
         \x20   pub static HIDDEN : i32 = 2;\n\
         \x20   pub(file) static SECRET : i32 = 9;\n\
         }\n\
         pub fn both() : i32 { return Flags::RESIZABLE + Flags::HIDDEN; }\n",
    )
    .unwrap();

    let build = |name: &str, main: &str| -> Option<i32> {
        let app = base.join(name);
        let app_src = app.join("src");
        fs::create_dir_all(&app_src).unwrap();
        fs::write(
            app.join("axle.toml"),
            format!(
                "[package]\nname = \"{name}\"\n\n[dependencies]\nliba = {{ path = \"../liba\" }}\n"
            ),
        )
        .unwrap();
        fs::write(app_src.join("main.axle"), main).unwrap();
        let ws = project::load_workspace(&app).expect("load workspace");
        let sources = project::resolve_workspace(&ws, &TargetFacts::host()).ok()?;
        let exe = base.join(format!("{name}_bin"));
        pipeline::compile_workspace_emit(
            &sources,
            ws.root,
            &exe.to_string_lossy(),
            EmitKind::Binary,
            &PipelineOptions::default(),
        )
        .ok()?;
        Command::new(&exe).output().ok()?.status.code()
    };

    assert_eq!(
        build(
            "direct",
            "use liba::{Flags, both};\n\
             fn main() : i32 {\n\
             \x20   if (Flags::RESIZABLE != 1) { return 1; }\n\
             \x20   if (Flags::HIDDEN != 2) { return 2; }\n\
             \x20   if (both() != 3) { return 3; }\n\
             \x20   return 0;\n\
             }\n",
        ),
        Some(0),
        "a dependency's pub static fields must read through the class name"
    );

    assert_eq!(
        build(
            "aliased",
            "use liba::Flags as F;\n\
             fn main() : i32 { if (F::RESIZABLE != 1) { return 1; } return 0; }\n",
        ),
        Some(0),
        "the key is spelled from the type, so an alias reaches the same slot"
    );

    assert_eq!(
        build(
            "private",
            "use liba::Flags;\nfn main() : i32 { return Flags::SECRET; }\n",
        ),
        None,
        "a pub(file) static is as private across a crate boundary as a method"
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
        .join(format!("it_reexport_{}", process::id()));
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

    let ws = project::load_workspace(&app).expect("load workspace");
    let sources = project::resolve_workspace(&ws, &TargetFacts::host()).expect("resolve workspace");
    let exe = base.join(if cfg!(windows) {
        "reexport_bin.exe"
    } else {
        "reexport_bin"
    });

    pipeline::compile_workspace_emit(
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

/// A `pub use` is not a root-file privilege, and it hands on every kind of item
/// — not only a function.
///
/// Three crates, because a re-export of this crate's *own* declaration proves
/// nothing: the declaration is already in the export table, and the merged
/// `Program` makes the line redundant. Here `corex` declares the class and the
/// constant, `facade` declares neither and hands them on **from a module of its
/// own** (`lib.axle` re-exports out of a `surface.axle` module beside it, which is where the
/// `pub use corex::…` lines sit), and `app` imports them from `facade`. A crate
/// is one namespace lowered into one `Program`, so the file a `use` line sits in
/// does not decide what it exports.
///
/// A re-export that covered functions and types alone left both names
/// unresolved: `app` reads `SCALE` as a slot and reaches `RESIZABLE` *through*
/// the class, which is the only way a dependent ever names a `pub static`.
#[test]
fn workspace_pub_use_carries_a_dependency_class_static_and_constant_from_a_module() {
    use std::process::Command;

    let base = workspace_root()
        .join("target")
        .join(format!("it_reexport_mod_{}", process::id()));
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
        "pub class Flags {
    pub static RESIZABLE : i32 = 5;
}

pub const SCALE : i32 = 3;
",
    )
    .unwrap();

    // The façade declares nothing: its whole surface is re-exports, and they
    // are written in a module of its own rather than in its root.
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
        "pub use crate::surface::{Flags, SCALE};
",
    )
    .unwrap();
    fs::write(
        facade_src.join("surface.axle"),
        "pub use corex::{Flags, SCALE};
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
",
    )
    .unwrap();
    fs::write(
        app_src.join("main.axle"),
        "use facade::Flags;
use facade::SCALE;
fn main() : i32 { return Flags::RESIZABLE * SCALE; }
",
    )
    .unwrap();

    let ws = project::load_workspace(&app).expect("load workspace");
    let sources = project::resolve_workspace(&ws, &TargetFacts::host()).expect("resolve workspace");
    let exe = base.join(if cfg!(windows) {
        "reexport_mod_bin.exe"
    } else {
        "reexport_mod_bin"
    });

    pipeline::compile_workspace_emit(
        &sources,
        ws.root,
        &exe.to_string_lossy(),
        EmitKind::Binary,
        &PipelineOptions::default(),
    )
    .expect("a re-export written in a module file must resolve through its crate");

    let out = Command::new(&exe).output().expect("run workspace binary");
    assert_eq!(
        out.status.code(),
        Some(15),
        "Flags::RESIZABLE * SCALE reached through `pub use` should exit 15; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&base);
}
