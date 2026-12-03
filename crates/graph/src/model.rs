// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

use ahash::AHashMap;
use serde::{Deserialize, Serialize};

use crate::id::{ActionId, ConceptId, RelationId, RuleId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropertyValue {
    Text(String),
    Number(f64),
    Bool(bool),
    List(Vec<PropertyValue>),
}

impl From<&str> for PropertyValue {
    fn from(s: &str) -> Self {
        Self::Text(s.to_string())
    }
}

impl From<&String> for PropertyValue {
    fn from(s: &String) -> Self {
        Self::Text(s.clone())
    }
}

impl From<String> for PropertyValue {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl PropertyValue {
    /// A list of texts.
    pub fn list<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::List(items.into_iter().map(|s| Self::Text(s.into())).collect())
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            PropertyValue::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Type a value that arrived as text (an LLM proposal, a CSV cell):
    /// `true`/`false` become `Bool`, a plain decimal number becomes
    /// `Number`, everything else stays `Text`. Deliberately conservative —
    /// identifiers such as `007`, `1e3`, `+41 22…` or `2025-03-31` are kept
    /// verbatim, since turning them into numbers would lose information.
    pub fn from_loose_text(s: &str) -> PropertyValue {
        let t = s.trim();
        match t {
            "true" | "false" => return PropertyValue::Bool(t == "true"),
            _ => {}
        }
        if looks_like_plain_number(t) {
            if let Ok(n) = t.parse::<f64>() {
                if n.is_finite() {
                    return PropertyValue::Number(n);
                }
            }
        }
        PropertyValue::Text(s.to_string())
    }
}

/// `-?digits(.digits)?` with no leading zero (other than `0` itself).
fn looks_like_plain_number(t: &str) -> bool {
    let body = t.strip_prefix('-').unwrap_or(t);
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || (int.len() > 1 && int.starts_with('0')) {
        return false;
    }
    match frac {
        Some(f) => digits(f),
        None => true,
    }
}

pub type Property = (String, PropertyValue);

/// The property that holds a sheet's other names, a list of texts: the
/// label of a table or a field, the title of a screen. Readers fill it
/// from the facts; the name search and the index read it.
pub const ALIASES: &str = "aliases";

/// Where a sheet or a link comes from, as the `origin` property: the readers
/// stamp their layer — `code` (cross-references), `schema` (dumps), `source`
/// (program sources), `document`, `sync` (a data source), `person` — and a
/// model's guess is `model`, with its `confidence` (0‥1) beside it. Facts and
/// guesses never merge: a guess stays marked until a reader states the same.
pub const ORIGIN: &str = "origin";
pub const CONFIDENCE: &str = "confidence";
pub const ORIGIN_MODEL: &str = "model";
/// What the ingest assistant stamps on a sheet it creates: the document it
/// came from and the language it was written in.
pub const SOURCE_FILE: &str = "source_file";
pub const LANG: &str = "lang";
/// Properties every type accepts, declared in its list or not: the stamps
/// above, which no one declares on a type.
pub const RESERVED_PROPERTIES: &[&str] = &[ORIGIN, CONFIDENCE, SOURCE_FILE, LANG];

fn origin_of(props: &AHashMap<String, PropertyValue>) -> Option<&str> {
    match props.get(ORIGIN) {
        Some(PropertyValue::Text(t)) => Some(t.as_str()),
        _ => None,
    }
}

/// A node in the graph. `name` is a human-readable label, unique per
/// concept type, used as the natural-language anchor in RAG retrieval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Concept {
    pub id: ConceptId,
    pub concept_type: String,
    pub name: String,
    /// Optional free-text description; embedded by the index for vector search.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub properties: AHashMap<String, PropertyValue>,
    /// Security labels: a reader sees the sheet only when their
    /// clearances include every label (none: visible to every reader).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

impl Concept {
    pub fn new(id: ConceptId, concept_type: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            concept_type: concept_type.into(),
            name: name.into(),
            description: String::new(),
            properties: AHashMap::new(),
            labels: Vec::new(),
        }
    }
    pub fn with_labels(mut self, labels: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.labels = labels.into_iter().map(Into::into).collect();
        self
    }
    pub fn with_description(mut self, d: impl Into<String>) -> Self {
        self.description = d.into();
        self
    }
    /// The layer this sheet belongs to; `None` for a sheet from before origins.
    pub fn origin(&self) -> Option<&str> {
        origin_of(&self.properties)
    }

    /// True for a model's guess.
    pub fn is_guess(&self) -> bool {
        self.origin() == Some(ORIGIN_MODEL)
    }

    pub fn with_property(mut self, k: impl Into<String>, v: PropertyValue) -> Self {
        self.properties.insert(k.into(), v);
        self
    }

    /// Concatenated text used for indexing (lexical + vector).
    /// The sheet's other names, from its [`ALIASES`] property.
    pub fn aliases(&self) -> Vec<String> {
        match self.properties.get(ALIASES) {
            Some(PropertyValue::List(items)) => items
                .iter()
                .filter_map(PropertyValue::as_text)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn indexable_text(&self) -> String {
        let mut s = String::with_capacity(self.name.len() + self.description.len() + 32);
        s.push_str(&self.name);
        if !self.description.is_empty() {
            s.push_str(". ");
            s.push_str(&self.description);
        }
        for (k, v) in &self.properties {
            // Texts, and the texts of a list (aliases, tabs, menu entries):
            // numbers, booleans and nested lists stay out of the index.
            let text = match v {
                PropertyValue::Text(t) => Some(t.clone()),
                PropertyValue::List(items) => {
                    let texts: Vec<&str> =
                        items.iter().filter_map(PropertyValue::as_text).collect();
                    (!texts.is_empty()).then(|| texts.join(", "))
                }
                _ => None,
            };
            if let Some(t) = text {
                s.push_str(". ");
                s.push_str(k);
                s.push_str(": ");
                s.push_str(&t);
            }
        }
        s
    }
}

/// Partial update to an existing concept. Each `Some` field replaces the
/// corresponding field; `None` leaves it untouched. `concept_type` is
/// intentionally absent — changing it would invalidate incident edges.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConceptPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// When `Some`, replaces the property map wholesale. To merge instead,
    /// fetch the concept, modify the map, and pass the merged result.
    #[serde(default)]
    pub properties: Option<AHashMap<String, PropertyValue>>,
    /// When `Some`, replaces the security labels wholesale.
    #[serde(default)]
    pub labels: Option<Vec<String>>,
}

/// A directed, typed edge between two concepts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Relation {
    pub id: RelationId,
    pub relation_type: String,
    pub source: ConceptId,
    pub target: ConceptId,
    /// Provenance / weight attached to the edge.
    #[serde(default)]
    pub weight: f32,
    #[serde(default)]
    pub properties: AHashMap<String, PropertyValue>,
}

impl Relation {
    /// The layer this link belongs to; `None` for a link from before origins.
    pub fn origin(&self) -> Option<&str> {
        origin_of(&self.properties)
    }

    /// True for a model's guess.
    pub fn is_guess(&self) -> bool {
        self.origin() == Some(ORIGIN_MODEL)
    }

    pub fn new(
        id: RelationId,
        relation_type: impl Into<String>,
        source: ConceptId,
        target: ConceptId,
    ) -> Self {
        Self {
            id,
            relation_type: relation_type.into(),
            source,
            target,
            weight: 1.0,
            properties: AHashMap::new(),
        }
    }
}

/// A runtime instance of a [`crate::schema::RuleType`]. Carries the live
/// `when` / `then` expressions plus a free-form property bag for any
/// metadata (severity, owner, ticket id, …) the host application wants
/// to attach.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: RuleId,
    /// Name of the [`crate::schema::RuleType`] this rule conforms to.
    pub rule_type: String,
    /// Human-readable name, unique per `rule_type`.
    pub name: String,
    #[serde(default)]
    pub when: String,
    #[serde(default)]
    pub then: String,
    /// Concrete concept ids this rule scopes to. Empty means global.
    #[serde(default)]
    pub applies_to: Vec<ConceptId>,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub properties: AHashMap<String, PropertyValue>,
}

impl Rule {
    pub fn new(id: RuleId, rule_type: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            rule_type: rule_type.into(),
            name: name.into(),
            when: String::new(),
            then: String::new(),
            applies_to: Vec::new(),
            strict: false,
            description: String::new(),
            properties: AHashMap::new(),
        }
    }
}

/// Partial update to an existing rule. Each `Some` field replaces the
/// corresponding field; `None` leaves it untouched. `rule_type` is
/// intentionally absent — changing it would invalidate type validation
/// already applied at insert time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RulePatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub then: Option<String>,
    #[serde(default)]
    pub applies_to: Option<Vec<ConceptId>>,
    #[serde(default)]
    pub strict: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub properties: Option<AHashMap<String, PropertyValue>>,
}

/// A runtime instance of a [`crate::schema::ActionType`]. Records a
/// concrete invocation (or invocation template) including the subject /
/// object concept ids and any captured parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub id: ActionId,
    /// Name of the [`crate::schema::ActionType`] this action conforms to.
    pub action_type: String,
    /// Human-readable name, unique per `action_type`.
    pub name: String,
    pub subject: ConceptId,
    #[serde(default)]
    pub object: Option<ConceptId>,
    #[serde(default)]
    pub parameters: AHashMap<String, PropertyValue>,
    #[serde(default)]
    pub effect: String,
    #[serde(default)]
    pub description: String,
}

impl Action {
    pub fn new(
        id: ActionId,
        action_type: impl Into<String>,
        name: impl Into<String>,
        subject: ConceptId,
    ) -> Self {
        Self {
            id,
            action_type: action_type.into(),
            name: name.into(),
            subject,
            object: None,
            parameters: AHashMap::new(),
            effect: String::new(),
            description: String::new(),
        }
    }
}

/// Partial update to an existing action. Each `Some` field replaces the
/// corresponding field; `None` leaves it untouched. `action_type` is
/// intentionally absent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ActionPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub subject: Option<ConceptId>,
    /// Replaces `object`. Use `Some(None)` to clear, `Some(Some(id))` to set.
    /// In JSON: an absent field leaves it untouched, `null` clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub object: Option<Option<ConceptId>>,
    #[serde(default)]
    pub parameters: Option<AHashMap<String, PropertyValue>>,
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// `Option<Option<T>>` field where a present JSON `null` means `Some(None)`
/// (explicit clear) and an absent field stays `None` (via `default`).
/// Serde's derived `Option` handling would map `null` to the outer `None`,
/// making the clear unreachable over the wire.
fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Partial update to an existing relation. Only edge metadata is mutable;
/// `source`, `target`, and `relation_type` are immutable because they
/// underpin the materialized adjacency index.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RelationPatch {
    #[serde(default)]
    pub weight: Option<f32>,
    #[serde(default)]
    pub properties: Option<AHashMap<String, PropertyValue>>,
}

#[cfg(test)]
mod constructor_tests {
    use super::*;

    #[test]
    fn texts_and_lists_build_from_strings() {
        assert_eq!(PropertyValue::from("a"), PropertyValue::Text("a".into()));
        assert_eq!(
            PropertyValue::from(&"b".to_string()),
            PropertyValue::Text("b".into())
        );
        assert_eq!(
            PropertyValue::from("c".to_string()),
            PropertyValue::Text("c".into())
        );
        assert_eq!(
            PropertyValue::list(["x", "y"]),
            PropertyValue::List(vec![
                PropertyValue::Text("x".into()),
                PropertyValue::Text("y".into())
            ])
        );
    }
}

#[cfg(test)]
mod loose_text_tests {
    use super::PropertyValue;

    #[test]
    fn numbers_and_booleans_are_typed_identifiers_are_kept() {
        assert!(
            matches!(PropertyValue::from_loose_text("18000"), PropertyValue::Number(n) if n == 18000.0)
        );
        assert!(
            matches!(PropertyValue::from_loose_text(" 1200.5 "), PropertyValue::Number(n) if n == 1200.5)
        );
        assert!(
            matches!(PropertyValue::from_loose_text("-3"), PropertyValue::Number(n) if n == -3.0)
        );
        assert!(
            matches!(PropertyValue::from_loose_text("0"), PropertyValue::Number(n) if n == 0.0)
        );
        assert!(matches!(
            PropertyValue::from_loose_text("true"),
            PropertyValue::Bool(true)
        ));
        assert!(matches!(
            PropertyValue::from_loose_text("false"),
            PropertyValue::Bool(false)
        ));
        for kept in [
            "007",
            "1e3",
            "+41 22 000 00 00",
            "2025-03-31",
            "INV-1001",
            "12,5",
            "",
            "1.",
            ".5",
            "NaN",
        ] {
            assert!(
                matches!(PropertyValue::from_loose_text(kept), PropertyValue::Text(ref t) if t == kept),
                "{kept:?} must stay text"
            );
        }
    }
}
