//! R9 — every port implements a seam with the same **surface**.
//!
//! [`audit`](super::audit) answers whether a port has the *file*. That is
//! not whether it has what the file's callers use: two ports can each
//! carry `sys_clock.axle`, one declaring `frequency()` and the other
//! `freqHz()`, and nothing says so until somebody compiles for the second
//! target and reads `Method 'frequency' not found` at a call site that
//! never mentions a port.
//!
//! The rule this module holds:
//!
//! > A name declared by one port's implementation of a seam is declared
//! > by every port's.
//!
//! Symmetric on purpose. A portable file sees **one** shape whichever
//! port answers it, so a name present in one port and absent from another
//! is a call that compiles for one target and fails for the other — which
//! of the two is "right" is not the compiler's to guess.
//!
//! What is compared is what a caller reads off the seam: the types the
//! file declares, their method shapes, an enum's variants, a free
//! function's arity — and, of the two kinds a port can keep to itself,
//! the ones it marks `pub`.
//!
//! **A field and a value are gated on `pub`.** Two ports answer one seam
//! by holding different things — each keeps the handle its own OS hands
//! out — and a `const` a file names for its own use is spelled nowhere
//! else. Marked `pub`, either is published and every port owes one;
//! unmarked, it is that port's own business.
//!
//! **A type and its methods never are.** A method carries no visibility
//! of its own, and a seam class is routinely declared without `pub`, so
//! gating those would compare nothing at all for such a seam and report
//! success for it. It is also where the comparison earns the most: a
//! method arrives with its type and is never spelled at an import, so
//! nothing else catches a port that renamed one.
//!
//! The design rule that survives is worth stating, because R9 enforces
//! it: a port's helper does not belong on a seam's *class*. Nothing
//! outside the port imports a port-private module, so a helper put in
//! one owes nothing to anybody; a method put on the seam's class is part
//! of the shape every other port must then declare.
//!
//! Entry/exit: parses each port's seam file (recovering, so a file that
//! does not parse is compared as far as it read rather than reported
//! twice) and touches nothing else; failures surface as [`PortError`]
//! data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use axle_diagnostics::SourceId;

use axle_ast::declaration::{ClassMember, DeclarationKind, ReceiverKind};
use axle_ast::program::Program;

use super::audit;
use super::table::{Port, PortError, PortTable, SurfaceGap};

impl PortTable {
    /// R9 — the names one port's seam declares and another's does not.
    ///
    /// `read` is how a file becomes text, so the LSP can answer from an
    /// unsaved buffer and a test from a fixture.
    pub fn seam_surface_gaps(
        &self,
        seams: &BTreeSet<(PathBuf, String)>,
        read: &dyn Fn(&Path) -> Option<String>,
    ) -> Vec<PortError> {
        let mut gaps = Vec::new();
        for (parent, stem) in seams {
            gaps.extend(self.gaps_of_seam(parent, stem, read));
        }
        gaps
    }

    /// One seam, compared across every port that implements it.
    fn gaps_of_seam(
        &self,
        parent: &Path,
        stem: &str,
        read: &dyn Fn(&Path) -> Option<String>,
    ) -> Vec<PortError> {
        // What each port declares, and where. A port with no file for
        // this seam is `audit`'s business (R8), not this one's: reporting
        // it here would say the same absence twice, in two vocabularies.
        let declared: Vec<(&Port, PathBuf, BTreeSet<String>)> = self
            .ports()
            .iter()
            .filter_map(|port| {
                let file = audit::port_file(port, parent, stem)?;
                let source = read(&file)?;
                Some((port, file, surface_of(&source)))
            })
            .collect();
        if declared.len() < 2 {
            return Vec::new();
        }

        // Who declares each name. The union is the shape a portable
        // caller may write against, and every port owes all of it.
        let mut owners: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (port, _, names) in &declared {
            for name in names {
                owners
                    .entry(name.as_str())
                    .or_default()
                    .push(port.name.clone());
            }
        }

        let gaps: Vec<SurfaceGap> = declared
            .iter()
            .filter_map(|(port, file, names)| {
                let missing: Vec<(String, Vec<String>)> = owners
                    .iter()
                    .filter(|(name, _)| !names.contains(**name))
                    .map(|(name, declared_by)| ((*name).to_string(), declared_by.clone()))
                    .collect();
                (!missing.is_empty()).then(|| SurfaceGap {
                    port: port.name.clone(),
                    file: file.clone(),
                    missing,
                })
            })
            .collect();

        // One error for the seam, carrying every port's half. Shown one
        // port at a time, a symmetric disagreement reads as the wrong
        // port's fault: "win32 does not declare freqHz" is true and is
        // not what the reader wanted to know.
        if gaps.is_empty() {
            return Vec::new();
        }
        vec![PortError::SeamSurfaceGap {
            module: audit::module_label(parent, stem),
            gaps,
        }]
    }
}

/// The names a caller reads off this source, spelled the way it writes
/// them — fields and top-level values excluded (see the module header).
///
/// A method carries its arity — `SysClock.counter()` and
/// `SysClock.counter(_)` are two different things to a caller, and a
/// port that changed one into the other has changed the shape. Parameter
/// *types* are deliberately not compared: a mismatch there fails at the
/// call site when that target is built, with both types named, which is
/// a better message than anything this comparison could produce.
fn surface_of(source: &str) -> BTreeSet<String> {
    let (tokens, _) = axle_lexer::tokenize_recovering(source, SourceId::ANONYMOUS);
    let (program, _) = axle_parser::parse_recovering(tokens);
    program.surface_names()
}

/// `name(_, _)` — how the call site spells it, receiver excluded.
///
/// The receiver is not one of the arguments a caller writes, so counting
/// it would make the message name something the reader cannot find in
/// their own code: `frequency(_)` for a method they call `c.frequency()`.
fn call_shape(name: &str, params: usize, receiver: ReceiverKind) -> String {
    let args = params.saturating_sub(usize::from(receiver != ReceiverKind::None));
    format!("{name}({})", vec!["_"; args].join(", "))
}

/// The names a class body publishes — the type itself, its exported fields, and
/// the call shape of each method. Shared by the two declarations that have one.
fn insert_class_body(names: &mut BTreeSet<String>, name: &str, members: &[ClassMember]) {
    names.insert(name.to_string());
    for member in members {
        match member {
            ClassMember::Field(f) => {
                // Unmarked state is the port's own: two ports hold different
                // handles by construction.
                if f.visibility.is_exported() {
                    names.insert(format!("{}.{}", name, f.name));
                }
            }
            ClassMember::Method(m) => {
                names.insert(format!(
                    "{}.{}",
                    name,
                    call_shape(&m.name, m.params.len(), m.receiver_kind())
                ));
            }
            // A constructor is spelled by the type name and a destructor is
            // never spelled at all.
            ClassMember::Constructor(_) | ClassMember::Destructor(_) => {}
        }
    }
}

/// `Program` belongs to `axle_ast`, so the receiver arrives through a local
/// trait rather than an inherent method.
trait SurfaceNames {
    fn surface_names(&self) -> BTreeSet<String>;
}

impl SurfaceNames for Program {
    fn surface_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for decl in &self.declarations {
            match &decl.kind {
                DeclarationKind::Class(class) => {
                    insert_class_body(&mut names, &class.name, &class.members);
                }
                // An exception a port declares is part of its surface: the caller
                // names it in a `catch`, and its `pub` fields are read there.
                DeclarationKind::Exception(e) => {
                    insert_class_body(&mut names, &e.name, &e.members);
                }
                DeclarationKind::Struct(s) => {
                    names.insert(s.name.clone());
                    for field in &s.fields {
                        if field.visibility.is_exported() {
                            names.insert(format!("{}.{}", s.name, field.name));
                        }
                    }
                    for m in &s.methods {
                        names.insert(format!(
                            "{}.{}",
                            s.name,
                            call_shape(&m.name, m.params.len(), m.receiver_kind())
                        ));
                    }
                }
                DeclarationKind::Enum(e) => {
                    names.insert(e.name.clone());
                    for variant in &e.variants {
                        names.insert(format!("{}.{}", e.name, variant.name));
                    }
                }
                DeclarationKind::Trait(t) => {
                    names.insert(t.name.clone());
                }
                // A block gives the target the trait's methods, so every port
                // owes the same one.
                DeclarationKind::Impl(block) => {
                    names.insert(format!("impl {} for {}", block.trait_ref, block.target));
                }
                DeclarationKind::Function(f) => {
                    names.insert(call_shape(&f.name, f.params.len(), f.receiver_kind()));
                }
                // A value a port keeps to itself is not bound from outside.
                DeclarationKind::Variable(v) => {
                    if decl.visibility.is_exported() {
                        names.insert(v.name.clone());
                    }
                }
                DeclarationKind::TypeAlias(a) => {
                    names.insert(a.name.clone());
                }
                // A `use` binds a name declared elsewhere; the port owes the
                // declaration, not the import that reached it.
                DeclarationKind::Use(_) => {}
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::*;
    use crate::manifest::Manifest;
    use crate::ports::testing::{section, table};

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_surface_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    fn write(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, body).expect("write module");
    }

    fn disk(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    fn two_ports() -> Manifest {
        table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ])
    }

    fn seams(root: &Path, stem: &str) -> BTreeSet<(PathBuf, String)> {
        [(root.join("platform"), stem.to_string())]
            .into_iter()
            .collect()
    }

    /// The case R8 cannot see: both files exist, and one is missing a
    /// method the other declares.
    #[test]
    fn test_seam_surface_gaps_names_the_method_a_port_does_not_declare() {
        let root = scratch("missing_method");
        write(
            &root.join("platform/win32/sys_clock.axle"),
            "pub class SysClock {\n    fn frequency(self) : i64 { return 1; }\n}\n",
        );
        write(
            &root.join("platform/x11/sys_clock.axle"),
            "pub class SysClock {\n    fn freqHz(self) : i64 { return 1; }\n}\n",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");

        let gaps = t.seam_surface_gaps(&seams(&root, "sys_clock"), &disk);
        let mut reported: Vec<(String, Vec<String>)> = gaps
            .iter()
            .flat_map(|g| match g {
                PortError::SeamSurfaceGap { gaps, .. } => gaps.iter().map(|gap| {
                    (
                        gap.port.clone(),
                        gap.missing.iter().map(|(name, _)| name.clone()).collect(),
                    )
                }),
                other => panic!("expected a surface gap, got {other:?}"),
            })
            .collect();
        reported.sort();

        assert_eq!(
            reported,
            vec![
                ("win32".to_string(), vec!["SysClock.freqHz()".to_string()]),
                ("x11".to_string(), vec!["SysClock.frequency()".to_string()]),
            ],
            "both directions, because which one is right is the author's call"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Same names, same arities: nothing to say. Without this the guard
    /// above could pass by the comparison always reporting something.
    #[test]
    fn test_seam_surface_gaps_is_silent_when_the_shapes_agree() {
        let root = scratch("agree");
        for dir in ["win32", "x11"] {
            write(
                &root.join(format!("platform/{dir}/sys_clock.axle")),
                "pub class SysClock {\n\
                 \x20   fn frequency(self) : i64 { return 1; }\n\
                 \x20   static fn sleep(ms : i32) : void {}\n\
                 }\n",
            );
        }
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        assert!(t
            .seam_surface_gaps(&seams(&root, "sys_clock"), &disk)
            .is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// A method that gained a parameter in one port is a different thing
    /// to its caller, so it is a gap in both directions.
    #[test]
    fn test_seam_surface_gaps_reads_arity_as_part_of_the_shape() {
        let root = scratch("arity");
        write(
            &root.join("platform/win32/sys_clock.axle"),
            "pub class SysClock {\n    fn counter(self) : i64 { return 1; }\n}\n",
        );
        write(
            &root.join("platform/x11/sys_clock.axle"),
            "pub class SysClock {\n    fn counter(self, scale : i32) : i64 { return 1; }\n}\n",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        // One error for the seam, carrying both ports' halves.
        match t
            .seam_surface_gaps(&seams(&root, "sys_clock"), &disk)
            .as_slice()
        {
            [PortError::SeamSurfaceGap { gaps, .. }] => assert_eq!(gaps.len(), 2),
            other => panic!("expected one seam error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// A port's own state and its own named numbers are not the shape
    /// its callers see. Neither is filtered on `pub`: a seam class is
    /// routinely declared without it, and a rule keyed on visibility
    /// would compare nothing for such a seam at all.
    #[test]
    fn test_seam_surface_gaps_ignores_a_ports_state_and_its_own_constants() {
        let root = scratch("private");
        write(
            &root.join("platform/win32/sys_clock.axle"),
            "const TICK_MS : i32 = 1;
             class SysClock {
                 device : i64;
                 fn frequency(self) : i64 { return TICK_MS; }
             }
",
        );
        write(
            &root.join("platform/x11/sys_clock.axle"),
            "const NANOS : i64 = 1000000000;
             class SysClock {
                 fd : i64;
                 fn frequency(self) : i64 { return NANOS; }
             }
",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        assert!(
            t.seam_surface_gaps(&seams(&root, "sys_clock"), &disk)
                .is_empty(),
            "state and values are not what a caller reads off the seam"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// The other half: `pub` on a field or a value means "I publish
    /// this", so it is surface and a port that does not declare it owes
    /// one. Without this the exclusion above could pass by the
    /// comparison having stopped reading either kind.
    #[test]
    fn test_seam_surface_gaps_names_the_published_field_and_value_a_port_lacks() {
        let root = scratch("published");
        write(
            &root.join("platform/win32/sys_clock.axle"),
            "pub const TICK_MS : i32 = 1;
             class SysClock {
                 pub epoch : i64;
             }
",
        );
        write(
            &root.join("platform/x11/sys_clock.axle"),
            "class SysClock {}
",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        match t
            .seam_surface_gaps(&seams(&root, "sys_clock"), &disk)
            .as_slice()
        {
            [PortError::SeamSurfaceGap { gaps, .. }] => {
                assert_eq!(
                    gaps.len(),
                    1,
                    "one port is missing what the other publishes"
                );
                let missing: Vec<&str> = gaps[0].missing.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(missing, vec!["SysClock.epoch", "TICK_MS"]);
            }
            other => panic!("expected one seam error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// The non-vacuity half of the rule above: a class carrying no `pub`
    /// is still compared, methods and all. Two of the demo library's
    /// seams are declared that way, so a visibility-keyed rule would
    /// have left them uncovered while reporting success.
    #[test]
    fn test_seam_surface_gaps_compares_a_class_declared_without_pub() {
        let root = scratch("no_pub");
        write(
            &root.join("platform/win32/sys_cursor.axle"),
            "class SysCursor {
    fn hide(self) : void {}
}
",
        );
        write(
            &root.join("platform/x11/sys_cursor.axle"),
            "class SysCursor {
    fn conceal(self) : void {}
}
",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        match t
            .seam_surface_gaps(&seams(&root, "sys_cursor"), &disk)
            .as_slice()
        {
            [PortError::SeamSurfaceGap { gaps, .. }] => assert_eq!(gaps.len(), 2),
            other => panic!("expected one seam error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// One port having the file and the other not is R8's answer, not
    /// this one's — saying it twice in two vocabularies helps nobody.
    #[test]
    fn test_seam_surface_gaps_leaves_a_missing_file_to_the_completeness_check() {
        let root = scratch("absent");
        write(
            &root.join("platform/win32/sys_clock.axle"),
            "pub class SysClock {\n    fn frequency(self) : i64 { return 1; }\n}\n",
        );
        let t = PortTable::from_manifest(&two_ports()).expect("valid");
        assert!(t
            .seam_surface_gaps(&seams(&root, "sys_clock"), &disk)
            .is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
