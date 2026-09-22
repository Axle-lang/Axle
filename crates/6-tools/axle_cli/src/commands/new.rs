//! `axle new <name>` — scaffold a new project: a single crate
//! (manifest + `src/main.axle` or `src/lib.axle`), or with
//! `--workspace`, a root `[workspace]` manifest plus an `app` binary
//! and a `core` library it depends on.

use std::fs;
use std::path::Path;

use axle_fmt::config;

const MAIN_TEMPLATE: &str = "fn main() : void {\n    Console::println(\"Hello from Axle!\");\n}\n";

/// A library's root exports one `pub` item so a dependent can `use` it
/// immediately.
const LIB_TEMPLATE: &str =
    "pub fn greet(name : string) : string {\n    return \"Hello, \" + name;\n}\n";

/// The workspace `app` binary calls into its sibling `core` library, so
/// the scaffold is a working cross-crate build out of the box.
const WORKSPACE_APP_TEMPLATE: &str =
    "use core::greet;\n\nfn main() : void {\n    Console::println(greet(\"workspace\"));\n}\n";

/// Render a `[package]` manifest. `deps` is a list of `(name, path)`
/// path-dependencies; empty renders the commented hint.
///
/// The `[fmt]` block spells the formatter's own defaults, read from
/// `axle_fmt` rather than restated here, so the values it advises cannot
/// drift from the ones `axle fmt` applies.
fn manifest_template(name: &str, lib: bool, deps: &[(&str, &str)]) -> String {
    let kind_line = if lib { "kind = \"lib\"\n" } else { "" };
    let dep_lines = if deps.is_empty() {
        "# mathx = { path = \"../mathx\" }\n".to_string()
    } else {
        deps.iter()
            .map(|(n, p)| format!("{n} = {{ path = \"{p}\" }}\n"))
            .collect()
    };
    format!(
        "[package]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         {kind_line}\
         \n\
         [dependencies]\n\
         {dep_lines}\
         \n\
         [link]\n\
         # libs  = [\"SDL2\"]\n\
         # paths = [\"C:/SDL2/lib\"]\n\
         \n\
         # [fmt]                      # `axle fmt` overrides (all optional)\n\
         # max_line_width = {max_line_width}\n\
         # indent_width = {indent_width}\n\
         # use_tabs = {use_tabs}\n\
         # brace_on_same_line = {brace_on_same_line}\n\
         # trailing_comma = {trailing_comma}\n\
         # max_blank_lines = {max_blank_lines}\n\
         # single_line_if_max_width = {single_line_if_max_width}\n",
        max_line_width = config::DEFAULT_MAX_LINE_WIDTH,
        indent_width = config::DEFAULT_INDENT_WIDTH,
        use_tabs = config::DEFAULT_USE_TABS,
        brace_on_same_line = config::DEFAULT_BRACE_ON_SAME_LINE,
        trailing_comma = config::DEFAULT_TRAILING_COMMA,
        max_blank_lines = config::DEFAULT_MAX_BLANK_LINES,
        single_line_if_max_width = config::DEFAULT_SINGLE_LINE_IF_MAX_WIDTH,
    )
}

/// Write one crate at `root`: its `axle.toml` plus the entry source
/// (`src/main.axle` for a binary, `src/lib.axle` for a library). The
/// binary entry is `main_src` so the workspace `app` can ship a body
/// that calls its `core` dependency.
fn scaffold_crate(
    root: &Path,
    pkg_name: &str,
    lib: bool,
    deps: &[(&str, &str)],
    main_src: &str,
) -> Result<(), String> {
    let src = root.join("src");
    fs::create_dir_all(&src).map_err(|e| format!("cannot create {}: {}", src.display(), e))?;

    let manifest = root.join("axle.toml");
    fs::write(&manifest, manifest_template(pkg_name, lib, deps))
        .map_err(|e| format!("cannot write {}: {}", manifest.display(), e))?;

    let (entry_name, template) = if lib {
        ("lib.axle", LIB_TEMPLATE)
    } else {
        ("main.axle", main_src)
    };
    let entry = src.join(entry_name);
    fs::write(&entry, template).map_err(|e| format!("cannot write {}: {}", entry.display(), e))?;
    Ok(())
}

/// Create `<name>/axle.toml` plus the crate's entry source: `src/main.axle`
/// for a binary, or `src/lib.axle` (exporting a `pub fn`) for a library.
pub(crate) fn new_command(name: &str, lib: bool) -> Result<(), String> {
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    scaffold_crate(root, name, lib, &[], MAIN_TEMPLATE)?;

    use colored::*;
    let kind = if lib { "library" } else { "project" };
    println!("{}", format!("Created {} `{}`", kind, name).green());
    println!("  {}", root.join("axle.toml").display());
    println!(
        "  {}",
        root.join("src")
            .join(if lib { "lib.axle" } else { "main.axle" })
            .display()
    );
    if !lib {
        println!("\nBuild & run:\n  cd {}\n  axle run", name);
    }
    Ok(())
}

/// Scaffold a multi-crate workspace at `<name>/`: a root `[workspace]`
/// manifest listing `app` + `core`, an `app` binary, and a `core`
/// library `app` depends on (a working cross-crate build).
pub(crate) fn new_workspace_command(name: &str) -> Result<(), String> {
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {}", root.display(), e))?;

    let manifest = root.join("axle.toml");
    fs::write(&manifest, "[workspace]\nmembers = [\"app\", \"core\"]\n")
        .map_err(|e| format!("cannot write {}: {}", manifest.display(), e))?;

    scaffold_crate(&root.join("core"), "core", true, &[], "")?;
    scaffold_crate(
        &root.join("app"),
        "app",
        false,
        &[("core", "../core")],
        WORKSPACE_APP_TEMPLATE,
    )?;

    use colored::*;
    println!("{}", format!("Created workspace `{}`", name).green());
    println!("  {}", manifest.display());
    println!("  {}/core  (library)", name);
    println!("  {}/app   (binary, depends on core)", name);
    println!("\nBuild & run:\n  cd {}/app\n  axle run", name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    #[test]
    fn manifest_renders_path_dependency() {
        let m = manifest_template("app", false, &[("core", "../core")]);
        assert!(m.contains("name = \"app\""));
        assert!(m.contains("core = { path = \"../core\" }"));
        assert!(!m.contains("kind = \"lib\""));
    }

    #[test]
    fn manifest_lib_marks_kind_with_no_deps() {
        let m = manifest_template("core", true, &[]);
        assert!(m.contains("kind = \"lib\""));
        assert!(m.contains("# mathx ="));
    }

    #[test]
    fn scaffold_crate_writes_manifest_and_entry() {
        let dir = env::temp_dir().join(format!("axle_new_scaffold_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        scaffold_crate(
            &dir,
            "app",
            false,
            &[("core", "../core")],
            WORKSPACE_APP_TEMPLATE,
        )
        .expect("scaffold");
        let manifest = fs::read_to_string(dir.join("axle.toml")).expect("manifest");
        assert!(manifest.contains("core = { path = \"../core\" }"));
        let main = fs::read_to_string(dir.join("src").join("main.axle")).expect("entry");
        assert!(main.contains("use core::greet;"));
        let _ = fs::remove_dir_all(&dir);
    }
}
