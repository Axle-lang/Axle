use super::*;
use crate::annotation::{Suggestion, WrittenArg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    Function,
    Field,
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
        value: ValueShape::Fields(&["symbol", "lib"]),
        doc: "",
    },
    Spec {
        name: "pure",
        sites: &[Site::Function],
        value: ValueShape::Marker,
        doc: "",
    },
    Spec {
        name: "target",
        sites: &[Site::Function, Site::Field],
        value: ValueShape::Free(Repeat::Once),
        doc: "",
    },
    Spec {
        name: "derive",
        sites: &[Site::Function],
        value: ValueShape::Free(Repeat::Accumulates),
        doc: "",
    },
];

fn registry() -> Registry<Site> {
    Registry::new(TABLE).expect("the test table names each annotation once")
}

fn word(w: &str) -> WrittenArg<'_> {
    WrittenArg {
        name: None,
        value: Literal::Word(w),
    }
}

fn field<'a>(name: &'a str, text: &'a str) -> WrittenArg<'a> {
    WrittenArg {
        name: Some(name),
        value: Literal::Text(text),
    }
}

/// `@<name>(args)`, positioned by its index in the list so a refusal names
/// which annotation it is about.
fn at<'a>(index: u32, name: &'a str, args: Vec<WrittenArg<'a>>) -> Written<'a, u32> {
    Written {
        name,
        args,
        at: index,
    }
}

fn on_function<'a>(written: &[Written<'a, u32>]) -> Resolution<'a, u32, Site> {
    resolve(&registry(), written, Site::Function)
}

#[test]
fn test_resolve_well_formed_site_states_every_value_and_refuses_nothing() {
    let written = [
        at(0, "float", vec![word("fast")]),
        at(1, "link", vec![field("symbol", "write"), field("lib", "c")]),
        at(2, "pure", vec![]),
        at(3, "target", vec![word("anything")]),
    ];
    let resolution = on_function(&written);
    assert!(resolution.refusals.is_empty(), "{:?}", resolution.refusals);
    let resolved = resolution.resolved;
    assert_eq!(resolved.word("float"), Some("fast"));
    assert_eq!(resolved.field("link", "symbol"), Some("write"));
    assert_eq!(resolved.field("link", "lib"), Some("c"));
    assert_eq!(resolved.value("pure"), Some(&Value::Marker));
    assert_eq!(resolved.value("target"), Some(&Value::Free));
}

#[test]
fn test_resolve_unknown_name_is_refused_with_its_suggestion() {
    let written = [at(0, "fast", vec![])];
    let resolution = on_function(&written);
    assert_eq!(
        resolution.refusals,
        vec![Refusal::Unknown {
            name: "fast",
            suggestion: Some(Suggestion::Value {
                name: "float",
                word: "fast"
            }),
            at: 0,
        }]
    );
    assert_eq!(resolution.resolved, Resolved::default());
}

#[test]
fn test_resolve_annotation_off_its_sites_is_misplaced_and_states_nothing() {
    let written = [at(0, "float", vec![word("fast")])];
    let resolution = resolve(&registry(), &written, Site::Field);
    assert_eq!(
        resolution.refusals,
        vec![Refusal::Misplaced {
            name: "float",
            site: Site::Field,
            sites: &[Site::Function],
            at: 0,
        }]
    );
    assert_eq!(resolution.resolved.word("float"), None);
}

#[test]
fn test_resolve_marker_with_arguments_is_refused() {
    let written = [at(0, "pure", vec![word("yes")])];
    assert_eq!(
        on_function(&written).refusals,
        vec![Refusal::UnexpectedArguments {
            name: "pure",
            at: 0
        }]
    );
}

#[test]
fn test_resolve_axis_without_one_bare_word_is_missing_its_word() {
    for args in [
        vec![],
        vec![field("mode", "fast")],
        vec![word("fast"), word("strict")],
    ] {
        let written = [at(0, "float", args)];
        assert!(matches!(
            on_function(&written).refusals.as_slice(),
            [Refusal::MissingWord { name: "float", .. }]
        ));
    }
}

#[test]
fn test_resolve_axis_word_it_lacks_is_refused_with_the_closest() {
    let written = [at(0, "float", vec![word("strcit")])];
    assert!(matches!(
        on_function(&written).refusals.as_slice(),
        [Refusal::UnknownWord {
            written: "strcit",
            suggestion: Some("strict"),
            ..
        }]
    ));
}

/// The same word twice says it twice; another word contradicts it, and the
/// first stands.
#[test]
fn test_resolve_axis_second_word_conflicts_and_the_first_stands() {
    let repeated = [
        at(0, "float", vec![word("fast")]),
        at(1, "float", vec![word("fast")]),
    ];
    assert!(on_function(&repeated).refusals.is_empty());

    let contradicting = [
        at(0, "float", vec![word("fast")]),
        at(1, "float", vec![word("strict")]),
    ];
    let resolution = on_function(&contradicting);
    assert_eq!(
        resolution.refusals,
        vec![Refusal::ConflictingWords {
            name: "float",
            at: 1
        }]
    );
    assert_eq!(resolution.resolved.word("float"), Some("fast"));
}

#[test]
fn test_resolve_fields_refusals_cover_every_malformed_field() {
    let cases = [
        (vec![], "NoFields"),
        (
            vec![WrittenArg {
                name: None,
                value: Literal::Text("write"),
            }],
            "PositionalField",
        ),
        (vec![field("symbl", "write")], "UnknownField"),
        (vec![field("symbol", "")], "BadFieldValue"),
        (
            vec![WrittenArg {
                name: Some("symbol"),
                value: Literal::Word("write"),
            }],
            "BadFieldValue",
        ),
    ];
    for (args, expected) in cases {
        let written = [at(0, "link", args)];
        let refusals = on_function(&written).refusals;
        let found = match refusals.as_slice() {
            [Refusal::NoFields { .. }] => "NoFields",
            [Refusal::PositionalField { .. }] => "PositionalField",
            [Refusal::UnknownField { .. }] => "UnknownField",
            [Refusal::BadFieldValue { .. }] => "BadFieldValue",
            other => panic!("unexpected refusals {other:?}"),
        };
        assert_eq!(found, expected);
    }
}

/// A field written in two annotations of the name is the same field twice:
/// the second is refused, the first value stands.
#[test]
fn test_resolve_field_repeated_across_annotations_keeps_the_first() {
    let written = [
        at(0, "link", vec![field("symbol", "read")]),
        at(1, "link", vec![field("symbol", "write")]),
    ];
    let resolution = on_function(&written);
    assert_eq!(
        resolution.refusals,
        vec![Refusal::RepeatedField {
            name: "link",
            field: "symbol",
            fields: &["symbol", "lib"],
            at: 1,
        }]
    );
    assert_eq!(resolution.resolved.field("link", "symbol"), Some("read"));
}

/// A second `@target` is a predicate its reader would never see: refused, the
/// first one standing.
#[test]
fn test_resolve_repeated_free_annotation_written_once_is_refused() {
    let written = [
        at(0, "target", vec![word("linux")]),
        at(1, "target", vec![word("x86_64")]),
    ];
    let resolution = on_function(&written);
    assert_eq!(
        resolution.refusals,
        vec![Refusal::Repeated {
            name: "target",
            at: 1
        }]
    );
    assert_eq!(resolution.resolved.value("target"), Some(&Value::Free));
}

/// A marker states one fact, so writing it twice says it twice and is not a
/// refusal. Reddens if a repeat starts producing a refusal or a second value.
#[test]
fn test_resolve_repeated_marker_is_taken_once_without_a_refusal() {
    let written = [at(0, "pure", vec![]), at(1, "pure", vec![])];
    let resolution = on_function(&written);
    assert!(resolution.refusals.is_empty(), "{:?}", resolution.refusals);
    assert_eq!(resolution.resolved.value("pure"), Some(&Value::Marker));
}

#[test]
fn test_resolve_repeated_free_annotation_that_accumulates_is_taken() {
    let written = [
        at(0, "derive", vec![word("Eq")]),
        at(1, "derive", vec![word("Hash")]),
    ];
    let resolution = on_function(&written);
    assert!(resolution.refusals.is_empty(), "{:?}", resolution.refusals);
    assert!(resolution.resolved.has("derive"));
}

/// A refused annotation states nothing: `symbol` is well formed, but its
/// annotation also writes a field `link` has none of, and the whole annotation
/// is refused — its valid field with it.
#[test]
fn test_resolve_refused_fields_annotation_states_none_of_its_fields() {
    let written = [at(
        0,
        "link",
        vec![field("symbol", "read"), field("bogus", "x")],
    )];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::UnknownField { .. }]
    ));
    assert_eq!(resolution.resolved.field("link", "symbol"), None);
}

/// A field written twice inside one annotation is refused, and the annotation
/// is refused whole, so its valid first field is not stated either.
#[test]
fn test_resolve_field_repeated_inside_one_annotation_refuses_the_whole_annotation() {
    let written = [at(
        0,
        "link",
        vec![field("symbol", "read"), field("symbol", "write")],
    )];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::RepeatedField {
            field: "symbol",
            at: 0,
            ..
        }]
    ));
    assert_eq!(resolution.resolved.field("link", "symbol"), None);
}

/// A refused annotation contributes no field, even one that would have been
/// fine on its own: the second `lib` is not stated because `symbol` repeats.
#[test]
fn test_resolve_refused_repeat_across_annotations_states_none_of_its_other_fields() {
    let written = [
        at(0, "link", vec![field("symbol", "read")]),
        at(1, "link", vec![field("symbol", "x"), field("lib", "c")]),
    ];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::RepeatedField {
            field: "symbol",
            at: 1,
            ..
        }]
    ));
    assert_eq!(resolution.resolved.field("link", "symbol"), Some("read"));
    assert_eq!(resolution.resolved.field("link", "lib"), None);
}

/// Fields accumulate across annotations of one name: `symbol` from the first and
/// `lib` from the second are both stated.
#[test]
fn test_resolve_fields_across_annotations_of_one_name_accumulate() {
    let written = [
        at(0, "link", vec![field("symbol", "read")]),
        at(1, "link", vec![field("lib", "c")]),
    ];
    let resolution = on_function(&written);
    assert!(resolution.refusals.is_empty(), "{:?}", resolution.refusals);
    assert_eq!(resolution.resolved.field("link", "symbol"), Some("read"));
    assert_eq!(resolution.resolved.field("link", "lib"), Some("c"));
}

/// A refused annotation of a name leaves the name free: a later valid one of the
/// same name still states its fields.
#[test]
fn test_resolve_a_refused_fields_annotation_does_not_block_a_later_valid_one() {
    let written = [
        at(0, "link", vec![field("bogus", "x")]),
        at(1, "link", vec![field("symbol", "write")]),
    ];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::UnknownField { at: 0, .. }]
    ));
    assert_eq!(resolution.resolved.field("link", "symbol"), Some("write"));
}

/// A field whose value is empty refuses the whole annotation, so the valid
/// `symbol` written beside it is not stated.
#[test]
fn test_resolve_empty_field_value_refuses_the_whole_annotation_including_siblings() {
    let written = [at(
        0,
        "link",
        vec![field("symbol", "read"), field("lib", "")],
    )];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::BadFieldValue { field: "lib", .. }]
    ));
    assert_eq!(resolution.resolved.field("link", "symbol"), None);
}

/// An axis's word is a bare identifier; a string literal in its place is a
/// missing word, not a word spelled differently.
#[test]
fn test_resolve_axis_given_a_string_literal_is_missing_its_word() {
    let written = [at(
        0,
        "float",
        vec![WrittenArg {
            name: None,
            value: Literal::Text("fast"),
        }],
    )];
    assert!(matches!(
        on_function(&written).refusals.as_slice(),
        [Refusal::MissingWord { name: "float", .. }]
    ));
}

/// A field value that is neither a string nor a word is refused as a bad value,
/// not taken as text.
#[test]
fn test_resolve_field_given_an_expression_is_a_bad_field_value() {
    let written = [at(
        0,
        "link",
        vec![WrittenArg {
            name: Some("symbol"),
            value: Literal::Other,
        }],
    )];
    assert!(matches!(
        on_function(&written).refusals.as_slice(),
        [Refusal::BadFieldValue {
            name: "link",
            field: "symbol",
            ..
        }]
    ));
}

/// Refusals come back in the order the annotations were written, each carrying
/// its own position, so a checker reports them where they occur.
#[test]
fn test_resolve_refusals_come_back_in_source_order() {
    let written = [
        at(0, "pure", vec![word("yes")]),
        at(1, "float", vec![word("bogus")]),
        at(2, "link", vec![]),
    ];
    assert!(matches!(
        on_function(&written).refusals.as_slice(),
        [
            Refusal::UnexpectedArguments { at: 0, .. },
            Refusal::UnknownWord { at: 1, .. },
            Refusal::NoFields { at: 2, .. },
        ]
    ));
}

#[test]
fn test_resolve_an_empty_list_of_annotations_states_and_refuses_nothing() {
    let resolution = on_function(&[]);
    assert!(resolution.refusals.is_empty());
    assert_eq!(resolution.resolved, Resolved::default());
}

/// Each accessor answers only for the shape it reads: a marker has no word and
/// an axis has no field.
#[test]
fn test_resolved_accessors_answer_only_for_the_shape_they_read() {
    let written = [at(0, "pure", vec![]), at(1, "float", vec![word("fast")])];
    let resolved = on_function(&written).resolved;
    assert_eq!(resolved.word("pure"), None, "a marker states no word");
    assert_eq!(
        resolved.field("float", "symbol"),
        None,
        "an axis states no field"
    );
    assert_eq!(resolved.word("float"), Some("fast"));
}

/// An unknown annotation does not stop the ones after it: it is refused on its
/// own and the valid annotation still states its value.
#[test]
fn test_resolve_an_unknown_name_does_not_stop_the_annotations_after_it() {
    let written = [at(0, "fast", vec![]), at(1, "float", vec![word("fast")])];
    let resolution = on_function(&written);
    assert!(matches!(
        resolution.refusals.as_slice(),
        [Refusal::Unknown {
            name: "fast",
            at: 0,
            ..
        }]
    ));
    assert_eq!(resolution.resolved.word("float"), Some("fast"));
}
