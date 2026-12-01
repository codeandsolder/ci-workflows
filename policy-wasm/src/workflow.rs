//! Shared representation of immutable workflow references and event declarations.
use crate::yaml::{Node, get, scalar};
use std::collections::BTreeMap;

pub fn external_ref<'a>(uses: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = uses.strip_prefix(prefix)?;
    Some(
        rest.split_once(" #")
            .map_or(rest, |(value, _)| value)
            .trim(),
    )
}

pub fn full_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn pinned(uses: &str, prefix: &str) -> bool {
    external_ref(uses, prefix).is_some_and(full_sha)
}

pub fn triggers<'node, 'source>(
    doc: &'node Node<'source>,
) -> BTreeMap<&'node str, Option<&'node Node<'source>>> {
    let Some(value) = get(doc, "on") else {
        return BTreeMap::new();
    };
    if let Some(event) = scalar(value) {
        return BTreeMap::from([(event, None)]);
    }
    match value {
        Node::Sequence(events) => events
            .iter()
            .filter_map(scalar)
            .map(|name| (name, None))
            .collect(),
        Node::Mapping(events) => events
            .iter()
            .filter_map(|(event, settings)| scalar(event).map(|name| (name, Some(settings))))
            .collect(),
        _ => BTreeMap::new(),
    }
}
