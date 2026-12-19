//! `axle new <name>` — scaffold a new project: a single crate
//! (manifest + `src/main.axle` or `src/lib.axle`), or with
//! `--workspace`, a root binary crate whose manifest carries the
//! `[workspace]` table, plus a `core` library it depends on.
//!
//! Entry: a package name that is a bare identifier-like word and a destination
//! that does not exist. Exit: the whole tree, or nothing — a failed write
//! removes the partial tree it started.

use std::fs;
use std::path::Path;

use colored::Colorize;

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

/// Whether a crate is run (`src/main.axle`) or depended on (`src/lib.axle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrateKind {
    Binary,
    Library,
}

impl CrateKind {
    fn entry_file(self) -> &'static str {
        match self {
            Self::Binary => "main.axle",
            Self::Library => "lib.axle",
        }
    }
}

/// Everything one scaffolded crate is rendered from.
struct CrateSpec<'a> {
    name: &'a str,
    kind: CrateKind,
    /// `(name, path)` path-dependencies; empty renders the commented hint.
    dependencies: &'a [(&'a str, &'a str)],
    /// Members of a `[workspace]` table the manifest also carries; empty
    /// renders none. Only the root manifest of a build is read for it, and a
    /// manifest needs a `[package]` to be read at all, so the root is a crate
    /// and not a bare aggregator.
    workspace_members: &'a [&'a str],
    /// The body of `src/main.axle`; a library takes [`LIB_TEMPLATE`].
    main_source: &'a str,
}

/// A package name is written into a TOML string and used as a directory, so it
/// is limited to the characters that need neither escaping nor a path split.
fn validate_package_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let starts_well = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if starts_well && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Ok(())
    } else {
        Err(format!(
            "`{name}` is not a valid package name: use letters, digits, `_` and `-`, \
             starting with a letter or `_`"
        ))
    }
}

/// Render a `[package]` manifest.
///
/// The `[fmt]` block spells the formatter's own defaults, read from
/// `axle_fmt` rather than restated here, so the values it advises cannot
/// drift from the ones `axle fmt` applies.
fn manifest_template(spec: &CrateSpec<'_>) -> String {
    let kind_line = match spec.kind {
        CrateKind::Library => "kind = \"lib\"\n",
        CrateKind::Binary => "",
    };
    let dep_lines = if spec.dependencies.is_empty() {
        "# mathx = { path = \"../mathx\" }\n".to_string()
    } else {
        spec.dependencies
            .iter()
            .map(|(n, p)| format!("{n} = {{ path = \"{p}\" }}\n"))
            .collect()
    };
    let workspace_table = if spec.workspace_members.is_empty() {
        String::new()
    } else {
        let members: Vec<String> = spec
            .workspace_members
            .iter()
            .map(|m| format!("\"{m}\""))
            .collect();
        format!("\n[workspace]\nmembers = [{}]\n", members.join(", "))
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
         # single_line_if_max_width = {single_line_if_max_width}\n\
         {workspace_table}",
        name = spec.name,
        max_line_width = config::DEFAULT_MAX_LINE_WIDTH,
        indent_width = config::DEFAULT_INDENT_WIDTH,
        use_tabs = config::DEFAULT_USE_TABS,
        brace_on_same_line = config::DEFAULT_BRACE_ON_SAME_LINE,
        trailing_comma = config::DEFAULT_TRAILING_COMMA,
        max_blank_lines = config::DEFAULT_MAX_BLANK_LINES,
        single_line_if_max_width = config::DEFAULT_SINGLE_LINE_IF_MAX_WIDTH,
    )
}

/// Write one crate at `root`: its `axle.toml`, rendered once, plus the entry
/// source.
fn scaffold_crate(root: &Path, spec: &CrateSpec<'_>) -> Result<(), String> {
    let src = root.join("src");
    fs::create_dir_all(&src).map_err(|e| format!("cannot create {}: {}", src.display(), e))?;

    let manifest = root.join("axle.toml");
    fs::write(&manifest, manifest_template(spec))
        .map_err(|e| format!("cannot write {}: {}", manifest.display(), e))?;

    let template = match spec.kind {
        CrateKind::Library => LIB_TEMPLATE,
        CrateKind::Binary => spec.main_source,
    };
    let entry = src.join(spec.kind.entry_file());
    fs::write(&entry, template).map_err(|e| format!("cannot write {}: {}", entry.display(), e))
}

/// Run `build` to create the tree at `root`, a path that did not exist, and
/// leave nothing behind when it fails: half a project is worse than none.
fn with_fresh_tree(root: &Path, build: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let Err(failure) = build() else {
        return Ok(());
    };
    match fs::remove_dir_all(root) {
        Ok(()) => Err(failure),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(failure),
        Err(e) => Err(format!(
            "{failure}; the partial tree at {} could not be removed: {e}",
            root.display()
        )),
    }
}

/// Create `<name>/axle.toml` plus the crate's entry source: `src/main.axle`
/// for a binary, or `src/lib.axle` (exporting a `pub fn`) for a library.
pub(crate) fn new_command(name: &str, kind: CrateKind) -> Result<(), String> {
    validate_package_name(name)?;
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    let spec = CrateSpec {
        name,
        kind,
        dependencies: &[],
        workspace_members: &[],
        main_source: MAIN_TEMPLATE,
    };
    with_fresh_tree(root, || scaffold_crate(root, &spec))?;

    let noun = match kind {
        CrateKind::Library => "library",
        CrateKind::Binary => "project",
    };
    println!("{}", format!("Created {} `{}`", noun, name).green());
    println!("  {}", root.join("axle.toml").display());
    println!("  {}", root.join("src").join(kind.entry_file()).display());
    match kind {
        CrateKind::Binary => println!("\nBuild & run:\n  cd {}\n  axle run", name),
        CrateKind::Library => {}
    }
    Ok(())
}

/// Write the workspace tree at `root`: the binary crate named `name` at the
/// root, whose manifest also carries the `[workspace]` table, and a `core`
/// library beside it that the binary depends on.
fn write_workspace(root: &Path, name: &str) -> Result<(), String> {
    let app = CrateSpec {
        name,
        kind: CrateKind::Binary,
        dependencies: &[("core", "core")],
        workspace_members: &["core"],
        main_source: WORKSPACE_APP_TEMPLATE,
    };
    scaffold_crate(root, &app)?;
    let core = CrateSpec {
        name: "core",
        kind: CrateKind::Library,
        dependencies: &[],
        workspace_members: &[],
        main_source: "",
    };
    scaffold_crate(&root.join("core"), &core)
}

/// Scaffold a multi-crate workspace at `<name>/`: the `<name>` binary at the
/// root, its manifest listing the `core` member, and a `core` library the
/// binary depends on (a working cross-crate build).
pub(crate) fn new_workspace_command(name: &str) -> Result<(), String> {
    validate_package_name(name)?;
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    with_fresh_tree(root, || write_workspace(root, name))?;

    println!("{}", format!("Created workspace `{}`", name).green());
    println!("  {}", root.join("axle.toml").display());
    println!("  {}/src/main.axle  (binary, depends on core)", name);
    println!("  {}/core           (library)", name);
    println!("\nBuild & run:\n  cd {}\n  axle run", name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    fn spec<'a>(
        name: &'a str,
        kind: CrateKind,
        dependencies: &'a [(&'a str, &'a str)],
    ) -> CrateSpec<'a> {
        CrateSpec {
            name,
            kind,
            dependencies,
            workspace_members: &[],
            main_source: MAIN_TEMPLATE,
        }
    }

    fn scratch(label: &str) -> std::path::PathBuf {
        let dir = env::temp_dir().join(format!("axle_new_{label}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_manifest_renders_path_dependency() {
        let m = manifest_template(&spec("app", CrateKind::Binary, &[("core", "../core")]));
        assert!(m.contains("name = \"app\""));
        assert!(m.contains("core = { path = \"../core\" }"));
        assert!(!m.contains("kind = \"lib\""));
        assert!(!m.contains("[workspace]"));
    }

    #[test]
    fn test_manifest_lib_marks_kind_with_no_deps() {
        let m = manifest_template(&spec("core", CrateKind::Library, &[]));
        assert!(m.contains("kind = \"lib\""));
        assert!(m.contains("# mathx ="));
    }

    #[test]
    fn test_manifest_carries_the_workspace_table_once_at_the_end() {
        let mut root = spec("studio", CrateKind::Binary, &[("core", "core")]);
        root.workspace_members = &["core", "extra"];
        let m = manifest_template(&root);
        assert_eq!(m.matches("[workspace]").count(), 1);
        assert!(
            m.ends_with("\n[workspace]\nmembers = [\"core\", \"extra\"]\n"),
            "{m}"
        );
    }

    #[test]
    fn test_validate_package_name_refuses_quotes_separators_and_empty() {
        for bad in ["", "a\"b", "a/b", "a\\b", "../x", "1app", "a b", "a.b"] {
            assert!(validate_package_name(bad).is_err(), "{bad:?}");
        }
        for good in ["app", "_app", "my-app_2"] {
            assert_eq!(validate_package_name(good), Ok(()), "{good:?}");
        }
    }

    /// The workspace scaffold is read back by the loader the build uses: the
    /// root loads as the binary, `core` is a library member reached through
    /// the dependency edge, and the `[workspace]` table survives.
    #[test]
    fn test_write_workspace_output_loads_as_a_workspace() {
        let dir = scratch("workspace");
        write_workspace(&dir, "studio").expect("scaffold");

        let manifest =
            axle_project::manifest::Manifest::load(&dir).expect("root manifest must load");
        assert_eq!(manifest.package.name, "studio");
        let members = manifest
            .workspace
            .expect("[workspace] must survive")
            .members;
        assert_eq!(members, vec!["core".to_string()]);

        let ws = axle_project::workspace::load_workspace(&dir)
            .expect("scaffold must load as a workspace");
        let names: Vec<&str> = ws.crates.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["core", "studio"]);
        let root = ws.crates.iter().find(|c| c.id == ws.root).expect("root");
        assert_eq!(root.name, "studio");
        assert!(root.entry.ends_with("main.axle"), "{:?}", root.entry);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_scaffold_crate_writes_manifest_and_entry() {
        let dir = scratch("scaffold");
        let app = CrateSpec {
            main_source: WORKSPACE_APP_TEMPLATE,
            ..spec("app", CrateKind::Binary, &[("core", "../core")])
        };
        scaffold_crate(&dir, &app).expect("scaffold");
        let manifest = fs::read_to_string(dir.join("axle.toml")).expect("manifest");
        assert!(manifest.contains("core = { path = \"../core\" }"));
        let main = fs::read_to_string(dir.join("src").join("main.axle")).expect("entry");
        assert!(main.contains("use core::greet;"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_write_workspace_under_a_file_is_an_error() {
        let parent = scratch("blocked");
        fs::write(&parent, "not a directory").expect("create the blocking file");
        let outcome = write_workspace(&parent.join("ws"), "ws");
        let _ = fs::remove_file(&parent);
        assert!(outcome.is_err(), "{outcome:?}");
    }

    #[test]
    fn test_failed_scaffold_leaves_no_partial_tree() {
        let dir = scratch("partial");
        let outcome = with_fresh_tree(&dir, || {
            fs::create_dir_all(dir.join("src")).expect("start the tree");
            Err("second write failed".to_string())
        });
        assert_eq!(outcome, Err("second write failed".to_string()));
        assert!(!dir.exists(), "the partial tree must be removed");
    }
}
