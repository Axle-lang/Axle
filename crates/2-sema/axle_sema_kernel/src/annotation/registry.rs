//! The set of annotations a program may write, and what to offer for a name
//! outside it.
//!
//! Built from the caller's table of built-in [`Spec`]s; [`Registry::register`]
//! adds one more under the same rules — the door for an annotation defined
//! outside the compiler.
//!
//! Names are unique: a second annotation under a taken name is refused rather
//! than shadowing the first.

use axle_common::edit_distance;

use super::spec::{Spec, ValueShape};

/// A name [`Registry::register`] already holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyRegistered {
    /// The name already held.
    pub name: &'static str,
}

/// What an unknown name most likely meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggestion {
    /// Another annotation's name.
    Name(&'static str),
    /// A value written as a name of its own: `@fast` for `@float(fast)`.
    Value {
        /// The annotation that takes it.
        name: &'static str,
        /// The value.
        word: &'static str,
    },
}

/// Every annotation known, by name.
#[derive(Debug, Clone)]
pub struct Registry<S: 'static> {
    specs: Vec<Spec<S>>,
}

impl<S> Registry<S> {
    /// A registry holding `table`, or the first name it holds twice.
    pub fn new(table: &[Spec<S>]) -> Result<Self, AlreadyRegistered>
    where
        S: Copy,
    {
        let mut registry = Self { specs: Vec::new() };
        for spec in table {
            registry.register(*spec)?;
        }
        Ok(registry)
    }

    /// Adds `spec`, unless its name is taken.
    pub fn register(&mut self, spec: Spec<S>) -> Result<(), AlreadyRegistered> {
        if self.spec(spec.name).is_some() {
            return Err(AlreadyRegistered { name: spec.name });
        }
        self.specs.push(spec);
        Ok(())
    }

    /// The annotation called `name`.
    pub fn spec(&self, name: &str) -> Option<&Spec<S>> {
        self.specs.iter().find(|spec| spec.name == name)
    }

    /// Every annotation, in registration order.
    pub fn specs(&self) -> impl Iterator<Item = &Spec<S>> {
        self.specs.iter()
    }

    /// What `name`, known to no annotation, most likely meant — in order:
    ///
    /// - a value of an axis, answered with the axis that takes it (`fast` →
    ///   `float(fast)`);
    /// - a known name extended with an `_…` suffix, a detail of that
    ///   annotation spelled as one of its own (`link_name` → `link`);
    /// - the closest known name, when one reads as the same typo
    ///   ([`edit_distance::closest`]).
    pub fn suggest(&self, name: &str) -> Option<Suggestion> {
        for spec in &self.specs {
            if let ValueShape::OneOf(words) = spec.value {
                if let Some(word) = words.iter().find(|w| **w == name) {
                    return Some(Suggestion::Value {
                        name: spec.name,
                        word,
                    });
                }
            }
        }
        let extended = self.specs.iter().find(|spec| {
            name.strip_prefix(spec.name)
                .is_some_and(|rest| rest.starts_with('_'))
        });
        if let Some(spec) = extended {
            return Some(Suggestion::Name(spec.name));
        }
        let names = self.specs.iter().map(|spec| spec.name);
        edit_distance::closest(name, names).map(Suggestion::Name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Site {
        Function,
    }

    const TABLE: &[Spec<Site>] = &[
        Spec {
            name: "float",
            sites: &[Site::Function],
            value: ValueShape::OneOf(&["fast", "strict"]),
            doc: "",
        },
        Spec {
            name: "link",
            sites: &[Site::Function],
            value: ValueShape::Fields(&["symbol"]),
            doc: "",
        },
    ];

    fn registry() -> Registry<Site> {
        Registry::new(TABLE).expect("the test table names each annotation once")
    }

    #[test]
    fn test_register_taken_name_is_refused() {
        let mut registry = registry();
        assert_eq!(
            registry.register(TABLE[0]),
            Err(AlreadyRegistered { name: "float" })
        );
        assert_eq!(registry.specs().count(), 2);
    }

    #[test]
    fn test_suggest_value_written_as_a_name_names_its_axis() {
        assert_eq!(
            registry().suggest("fast"),
            Some(Suggestion::Value {
                name: "float",
                word: "fast"
            })
        );
    }

    #[test]
    fn test_suggest_suffixed_name_names_the_annotation_it_extends() {
        assert_eq!(
            registry().suggest("link_name"),
            Some(Suggestion::Name("link"))
        );
        assert_eq!(registry().suggest("linkname"), None);
    }

    #[test]
    fn test_suggest_typo_names_the_closest_and_nothing_names_none() {
        assert_eq!(
            registry().suggest("floatt"),
            Some(Suggestion::Name("float"))
        );
        assert_eq!(registry().suggest("completely_unrelated"), None);
    }

    /// A table naming one annotation twice is refused as a whole, and the error
    /// names the annotation that was repeated.
    #[test]
    fn test_new_refuses_a_table_that_names_an_annotation_twice() {
        let doubled = [TABLE[0], TABLE[1], TABLE[0]];
        assert_eq!(
            Registry::new(&doubled).err(),
            Some(AlreadyRegistered { name: "float" })
        );
    }

    #[test]
    fn test_register_adds_an_annotation_that_lookup_and_iteration_then_see() {
        let mut registry = registry();
        let pure = Spec {
            name: "pure",
            sites: &[Site::Function],
            value: ValueShape::Marker,
            doc: "",
        };
        assert_eq!(registry.register(pure), Ok(()));
        assert_eq!(registry.spec("pure"), Some(&pure));
        let names: Vec<&str> = registry.specs().map(|spec| spec.name).collect();
        assert_eq!(
            names,
            vec!["float", "link", "pure"],
            "in registration order"
        );
    }
}
