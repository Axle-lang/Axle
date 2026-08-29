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
//! The consequence is a design rule worth stating: a port's helper does
//! not belong on a seam's class. Nothing outside the port imports a
//! port-private module, so a helper put in one is not a seam and owes
//! nothing to anybody; a helper put on the seam's class is part of the
//! shape every other port must then declare.
//!
//! Entry/exit: parses each port's seam file (recovering, so a file that
//! does not parse is compared as far as it read rather than reported
//! twice) and touches nothing else; failures surface as [`PortError`]
//! data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use axle_ast::{ClassMember, DeclarationKind, Program, ReceiverKind};
use axle_diagnostics::SourceId;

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
                let file = super::audit::port_file(port, parent, stem)?;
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
            module: super::audit::module_label(parent, stem),
            gaps,
        }]
    }
}

/// Every name a source declares, spelled the way a caller writes it.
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
    names_of(&program)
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

fn names_of(program: &Program) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for decl in &program.declarations {
        match &decl.kind {
            DeclarationKind::Class(class) => {
                names.insert(class.name.clone());
                for member in &class.members {
                    match member {
                        ClassMember::Field(f) => {
                            names.insert(format!("{}.{}", class.name, f.name));
                        }
                        ClassMember::Method(m) => {
                            names.insert(format!(
                                "{}.{}",
                                class.name,
                                call_shape(&m.name, m.params.len(), m.receiver_kind())
                            ));
                        }
                        // A constructor is spelled by the class name and a
                        // destructor is never spelled at all.
                        ClassMember::Constructor(_) | ClassMember::Destructor(_) => {}
                    }
                }
            }
            DeclarationKind::Struct(s) => {
                names.insert(s.name.clone());
                for field in &s.fields {
                    names.insert(format!("{}.{}", s.name, field.name));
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
            DeclarationKind::Function(f) => {
                names.insert(call_shape(&f.name, f.params.len(), f.receiver_kind()));
            }
            DeclarationKind::Variable(v) => {
                names.insert(v.name.clone());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::testing::{section, table};
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_surface_{}_{}", std::process::id(), tag));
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

    fn two_ports() -> crate::manifest::Manifest {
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
