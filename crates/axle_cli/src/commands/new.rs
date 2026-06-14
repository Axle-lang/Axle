//! `axle new <name>` — scaffold a new project: a manifest and a
//! runnable `src/main.axle`.

use std::path::Path;

const MAIN_TEMPLATE: &str = "fn main() : void {\n    Console.println(\"Hello from Axle!\");\n}\n";

/// A library's root exports one `pub` item so a dependent can `use` it
/// immediately.
const LIB_TEMPLATE: &str =
    "pub fn greet(name : string) : string {\n    return \"Hello, \" + name;\n}\n";

fn manifest_template(name: &str, lib: bool) -> String {
    let kind_line = if lib { "kind = \"lib\"\n" } else { "" };
    format!(
        "[package]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         {kind_line}\
         \n\
         [dependencies]\n\
         # mathx = {{ path = \"../mathx\" }}\n\
         \n\
         [link]\n\
         # libs  = [\"SDL2\"]\n\
         # paths = [\"C:/SDL2/lib\"]\n",
        name = name,
        kind_line = kind_line
    )
}

/// Create `<name>/axle.toml` plus the crate's entry source: `src/main.axle`
/// for a binary, or `src/lib.axle` (exporting a `pub fn`) for a library.
pub(crate) fn new_command(name: &str, lib: bool) -> Result<(), String> {
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    let src = root.join("src");
    std::fs::create_dir_all(&src).map_err(|e| format!("cannot create {}: {}", src.display(), e))?;

    let manifest = root.join("axle.toml");
    std::fs::write(&manifest, manifest_template(name, lib))
        .map_err(|e| format!("cannot write {}: {}", manifest.display(), e))?;

    let (entry_name, template) = if lib {
        ("lib.axle", LIB_TEMPLATE)
    } else {
        ("main.axle", MAIN_TEMPLATE)
    };
    let entry = src.join(entry_name);
    std::fs::write(&entry, template)
        .map_err(|e| format!("cannot write {}: {}", entry.display(), e))?;

    use colored::*;
    let kind = if lib { "library" } else { "project" };
    println!("{}", format!("Created {} `{}`", kind, name).green());
    println!("  {}", manifest.display());
    println!("  {}", entry.display());
    if !lib {
        println!("\nBuild & run:\n  cd {}\n  axle run", name);
    }
    Ok(())
}
