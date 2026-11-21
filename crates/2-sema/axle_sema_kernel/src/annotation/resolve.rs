//! One pass from the annotations written on a site to the values they state.
//!
//! Every annotation is held to its [`Spec`]: known name, admitted site, value
//! of the right shape, no contradiction with the others of its name. What
//! passes lands in a [`Resolved`], keyed by the registry's own spelling of the
//! name; what does not becomes a [`Refusal`]. Both come out of the same walk,
//! so a checker reporting the refusals and a reader taking the values can
//! never disagree about which annotation counted.
//!
//! A refused annotation contributes nothing: a reader of [`Resolved`] sees the
//! program as if it were absent, while the refusal stops the build.

use axle_common::edit_distance;

use super::refusal::Refusal;
use super::registry::Registry;
use super::spec::{Repeat, Spec, ValueShape};
use super::written::{Literal, Written};

/// The value one annotation states on a site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value<'a> {
    /// A marker is present.
    Marker,
    /// An axis's word, as its spec spells it.
    Word(&'static str),
    /// The fields written, each once, each a non-empty string.
    Fields(Vec<(&'static str, &'a str)>),
    /// An annotation whose own reader decodes its arguments.
    Free,
}

/// The annotations a site states, once each, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved<'a> {
    values: Vec<(&'static str, Value<'a>)>,
}

impl<'a> Resolved<'a> {
    /// The value `name` states, when it is written and taken.
    pub fn value(&self, name: &str) -> Option<&Value<'a>> {
        self.values
            .iter()
            .find_map(|(n, value)| (*n == name).then_some(value))
    }

    /// Whether `name` is written and taken.
    pub fn has(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// The word the axis `name` states.
    pub fn word(&self, name: &str) -> Option<&'static str> {
        match self.value(name)? {
            Value::Word(word) => Some(word),
            Value::Marker | Value::Fields(_) | Value::Free => None,
        }
    }

    /// The string `name`'s `field` states.
    pub fn field(&self, name: &str, field: &str) -> Option<&'a str> {
        match self.value(name)? {
            Value::Fields(fields) => fields
                .iter()
                .find_map(|(f, text)| (*f == field).then_some(*text)),
            Value::Marker | Value::Word(_) | Value::Free => None,
        }
    }

    fn value_mut(&mut self, name: &str) -> Option<&mut Value<'a>> {
        self.values
            .iter_mut()
            .find_map(|(n, value)| (*n == name).then_some(value))
    }
}

/// The outcome of resolving one site: what it states, and what was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution<'a, P, S: 'static> {
    /// The values the site states, for a reader.
    pub resolved: Resolved<'a>,
    /// The annotations not taken, in source order, for a checker.
    pub refusals: Vec<Refusal<'a, P, S>>,
}

/// Resolves the annotations `written` on `site` against `registry`.
#[must_use = "the refusals are the diagnostics; dropping them lets a malformed annotation pass"]
pub fn resolve<'a, P: Copy, S: Copy + PartialEq>(
    registry: &Registry<S>,
    written: &[Written<'a, P>],
    site: S,
) -> Resolution<'a, P, S> {
    let mut resolution = Resolution {
        resolved: Resolved::default(),
        refusals: Vec::new(),
    };
    for w in written {
        let Some(spec) = registry.spec(w.name) else {
            resolution.refusals.push(Refusal::Unknown {
                name: w.name,
                suggestion: registry.suggest(w.name),
                at: w.at,
            });
            continue;
        };
        if !spec.sites.contains(&site) {
            resolution.refusals.push(Refusal::Misplaced {
                name: spec.name,
                site,
                sites: spec.sites,
                at: w.at,
            });
            continue;
        }
        match spec.value {
            ValueShape::Marker => take_marker(spec, w, &mut resolution),
            ValueShape::OneOf(words) => take_word(spec, words, w, &mut resolution),
            ValueShape::Fields(fields) => take_fields(spec, fields, w, &mut resolution),
            ValueShape::Free(repeat) => take_free(spec, repeat, w, &mut resolution),
        }
    }
    resolution
}

/// A marker states one fact, so a repeat adds nothing and is not a refusal;
/// only an argument is, since a marker has none to give.
fn take_marker<'a, P: Copy, S>(
    spec: &Spec<S>,
    w: &Written<'a, P>,
    resolution: &mut Resolution<'a, P, S>,
) {
    if !w.args.is_empty() {
        resolution.refusals.push(Refusal::UnexpectedArguments {
            name: spec.name,
            at: w.at,
        });
    } else if !resolution.resolved.has(spec.name) {
        resolution.resolved.values.push((spec.name, Value::Marker));
    }
}

/// A free annotation is taken once. A repeat is refused under
/// [`Repeat::Once`]; under [`Repeat::Accumulates`] it is accepted as written,
/// since the annotation's own reader adds the occurrences up.
fn take_free<'a, P: Copy, S>(
    spec: &Spec<S>,
    repeat: Repeat,
    w: &Written<'a, P>,
    resolution: &mut Resolution<'a, P, S>,
) {
    match (resolution.resolved.has(spec.name), repeat) {
        (false, _) => resolution.resolved.values.push((spec.name, Value::Free)),
        (true, Repeat::Accumulates) => {}
        (true, Repeat::Once) => resolution.refusals.push(Refusal::Repeated {
            name: spec.name,
            at: w.at,
        }),
    }
}

/// An axis takes one bare word; a second annotation of the axis may repeat
/// it, never change it — the first word stands.
fn take_word<'a, P: Copy, S>(
    spec: &Spec<S>,
    words: &'static [&'static str],
    w: &Written<'a, P>,
    resolution: &mut Resolution<'a, P, S>,
) {
    let written = match w.args.as_slice() {
        [arg] if arg.name.is_none() => match arg.value {
            Literal::Word(word) => Some(word),
            Literal::Text(_) | Literal::Other => None,
        },
        _ => None,
    };
    let Some(written) = written else {
        resolution.refusals.push(Refusal::MissingWord {
            name: spec.name,
            words,
            at: w.at,
        });
        return;
    };
    let Some(word) = words.iter().copied().find(|word| *word == written) else {
        resolution.refusals.push(Refusal::UnknownWord {
            name: spec.name,
            written,
            suggestion: edit_distance::closest(written, words.iter().copied()),
            words,
            at: w.at,
        });
        return;
    };
    match resolution.resolved.word(spec.name) {
        Some(first) if first != word => resolution.refusals.push(Refusal::ConflictingWords {
            name: spec.name,
            at: w.at,
        }),
        Some(_) => {}
        None => resolution
            .resolved
            .values
            .push((spec.name, Value::Word(word))),
    }
}

/// Fields accumulate across every annotation of the name on the site, so a
/// field written in two of them is the same field written twice, and the
/// first value stands. An annotation that earns any refusal states none of its
/// fields: they are gathered apart and kept only when it is refused nothing.
fn take_fields<'a, P: Copy, S>(
    spec: &Spec<S>,
    fields: &'static [&'static str],
    w: &Written<'a, P>,
    resolution: &mut Resolution<'a, P, S>,
) {
    let name = spec.name;
    let at = w.at;
    let refused_before = resolution.refusals.len();
    let mut taken: Vec<(&'static str, &'a str)> = Vec::new();
    if w.args.is_empty() {
        resolution
            .refusals
            .push(Refusal::NoFields { name, fields, at });
    }
    for arg in &w.args {
        let Some(written) = arg.name else {
            resolution
                .refusals
                .push(Refusal::PositionalField { name, fields, at });
            continue;
        };
        let Some(field) = fields.iter().copied().find(|f| *f == written) else {
            resolution.refusals.push(Refusal::UnknownField {
                name,
                field: written,
                suggestion: edit_distance::closest(written, fields.iter().copied()),
                fields,
                at,
            });
            continue;
        };
        if resolution.resolved.field(name, field).is_some()
            || taken.iter().any(|(held, _)| *held == field)
        {
            resolution.refusals.push(Refusal::RepeatedField {
                name,
                field,
                fields,
                at,
            });
            continue;
        }
        let text = match arg.value {
            Literal::Text(text) if !text.is_empty() => text,
            Literal::Text(_) | Literal::Word(_) | Literal::Other => {
                resolution.refusals.push(Refusal::BadFieldValue {
                    name,
                    field,
                    fields,
                    at,
                });
                continue;
            }
        };
        taken.push((field, text));
    }
    if resolution.refusals.len() != refused_before || taken.is_empty() {
        return;
    }
    match resolution.resolved.value_mut(name) {
        Some(Value::Fields(held)) => held.extend(taken),
        Some(Value::Marker | Value::Word(_) | Value::Free) => {}
        None => resolution
            .resolved
            .values
            .push((name, Value::Fields(taken))),
    }
}

#[cfg(test)]
mod tests;
