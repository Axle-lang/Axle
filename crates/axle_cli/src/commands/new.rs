//! `axle new <name>` — scaffold a new project: a manifest and a
//! runnable `src/main.axle`.

use std::path::Path;

const MAIN_TEMPLATE: &str = "fn main() : void {\n    Console.println(\"Hello from Axle!\");\n}\n";

fn manifest_template(name: &str) -> String {
    format!(
        "[package]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         # entry = \"src/main.axle\"   # the default\n\
         \n\
         [dependencies]\n\
         # mathx = {{ path = \"../mathx\" }}\n\
         \n\
         [link]\n\
         # libs  = [\"SDL2\"]\n\
         # paths = [\"C:/SDL2/lib\"]\n",
        name = name
    )
}

/// Create `<name>/axle.toml` and `<name>/src/main.axle`.
pub(crate) fn new_command(name: &str) -> Result<(), String> {
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{}` already exists", name));
    }
    let src = root.join("src");
    std::fs::create_dir_all(&src).map_err(|e| format!("cannot create {}: {}", src.display(), e))?;

    let manifest = root.join("axle.toml");
    std::fs::write(&manifest, manifest_template(name))
        .map_err(|e| format!("cannot write {}: {}", manifest.display(), e))?;

    let main = src.join("main.axle");
    std::fs::write(&main, MAIN_TEMPLATE)
        .map_err(|e| format!("cannot write {}: {}", main.display(), e))?;

    use colored::*;
    println!("{}", format!("Created project `{}`", name).green());
    println!("  {}", manifest.display());
    println!("  {}", main.display());
    println!("\nBuild & run:\n  cd {}\n  axle run", name);
    Ok(())
}
