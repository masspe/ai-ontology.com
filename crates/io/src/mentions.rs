// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Entity linking: text that names a sheet is linked to it.
//!
//! A help page, a ticket, a README name the things they are about by the
//! names the graph already knows — a screen code, a program path, a
//! table. The linker reads the text of the sheets of some types, finds
//! those names word by word, and writes `mentions_<source>_<target>`
//! links weighted by the number of times the name occurs and by how rare
//! the named sheet is among the texts (a table every ticket names weighs
//! little, so the walk from a ticket reaches the specific sheets first).
//! A ticket is then one hop from the programs it talks about, and a
//! question about a program reaches the pages that mention it. A sync
//! runs it on the sheets it wrote; `link-mentions` runs it on whole types.

use ahash::AHashMap;
use async_trait::async_trait;
use ontology_graph::{Cardinality, Concept, ConceptId, OntologyGraph, PropertyValue, RelationType};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::ingest::{IngestError, Source};
use crate::record::Record;

/// Shorter words are too common to be a name (`ca`, `gl`, `id`).
const MIN_WORD: usize = 4;

/// The sheets a text names, `(type, name)`, with how many times each.
pub type Hits = BTreeMap<(String, String), u32>;

/// The names worth finding, lower-cased, with their aliases: a program
/// `gl/w-gl100.w` is also written `w-gl100.w` and `w-gl100`, a table
/// `appdb.orders` is written `orders`. An alias that could mean two
/// sheets means none.
#[derive(Debug, Default)]
pub struct MentionIndex {
    names: HashMap<String, (String, String)>,
}

impl MentionIndex {
    pub fn from_graph(graph: &OntologyGraph, types: &[String]) -> Self {
        let mut names: HashMap<String, (String, String)> = HashMap::new();
        let mut ambiguous: HashSet<String> = HashSet::new();
        let mut add = |key: String, ty: &str, name: &str| {
            if key.chars().count() < MIN_WORD || ambiguous.contains(&key) {
                return;
            }
            match names.get(&key) {
                Some((t, n)) if t == ty && n == name => {}
                Some(_) => {
                    names.remove(&key);
                    ambiguous.insert(key);
                }
                None => {
                    names.insert(key, (ty.to_string(), name.to_string()));
                }
            }
        };
        for ty in types {
            for c in graph.concepts_of_type(ty, false) {
                let lower = c.name.to_lowercase();
                add(lower.clone(), ty, &c.name);
                if let Some((_, file)) = lower.rsplit_once('/') {
                    add(file.to_string(), ty, &c.name);
                    if let Some((stem, _)) = file.rsplit_once('.') {
                        add(stem.to_string(), ty, &c.name);
                    }
                } else if let Some((_, last)) = lower.rsplit_once('.') {
                    // `db.table` and `db.table.field`: the last part is how
                    // people write it. Shared across tables → ambiguous → none.
                    add(last.to_string(), ty, &c.name);
                }
            }
        }
        Self { names }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The sheets `text` names, with how many times each.
    pub fn find(&self, text: &str) -> Hits {
        let mut out: Hits = BTreeMap::new();
        for word in words(text) {
            if let Some(hit) = self.names.get(&word) {
                *out.entry(hit.clone()).or_insert(0) += 1;
            }
        }
        out
    }
}

/// Words as a name is written: letters, digits and `_ . / -` inside,
/// surrounding punctuation gone, lower-cased.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | '/' | '-')))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
}

pub fn relation_name(source_type: &str, target_type: &str) -> String {
    format!(
        "mentions_{}_{}",
        source_type.to_lowercase(),
        target_type.to_lowercase()
    )
}

/// A link's weight: how often the sheet names the target, times how rare
/// the target is among the `total` sheets of the source type — a thing
/// named by a third of them (`df`) weighs a quarter of one named once, so
/// the walk reaches the specific sheets before the hub's crowd.
pub fn mention_weight(count: u32, total: usize, df: usize) -> f32 {
    count as f32 * (1.0 + total as f32 / (1 + df) as f32).ln()
}

/// What the linker found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MentionReport {
    pub scanned: usize,
    pub links: usize,
    pub targets: usize,
}

/// The `mentions_*` links of some sheets to the sheets of `to` types,
/// read from their description and text properties.
pub struct MentionSource {
    records: VecDeque<Record>,
}

impl MentionSource {
    /// Every sheet of the `from` types.
    pub fn from_graph(
        graph: &OntologyGraph,
        from: &[String],
        to: &[String],
    ) -> (Self, MentionReport) {
        let index = MentionIndex::from_graph(graph, to);
        let mut records = VecDeque::new();
        let mut report = MentionReport::default();
        let mut targets: HashSet<(String, String)> = HashSet::new();
        for src_ty in from {
            let sheets: Vec<(Concept, String)> = graph
                .concepts_of_type(src_ty, false)
                .into_iter()
                .map(|c| (c, String::new()))
                .collect();
            Self::scan(
                graph,
                &index,
                src_ty,
                &sheets,
                &mut records,
                &mut report,
                &mut targets,
            );
        }
        report.targets = targets.len();
        (Self { records }, report)
    }

    /// The sheets of one type named in `names` — what a sync just wrote.
    pub fn for_sheets(
        graph: &OntologyGraph,
        src_ty: &str,
        names: &[String],
        to: &[String],
    ) -> (Self, MentionReport) {
        let texts: Vec<(String, String)> =
            names.iter().map(|n| (n.clone(), String::new())).collect();
        Self::for_texts(graph, src_ty, &texts, to)
    }

    /// The sheets of one type by name, each with text read beside it (a
    /// row's columns that are scanned, never stored): the sheet's own
    /// words and that text together name the targets.
    pub fn for_texts(
        graph: &OntologyGraph,
        src_ty: &str,
        texts: &[(String, String)],
        to: &[String],
    ) -> (Self, MentionReport) {
        let index = MentionIndex::from_graph(graph, to);
        let mut records = VecDeque::new();
        let mut report = MentionReport::default();
        let mut targets: HashSet<(String, String)> = HashSet::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let sheets: Vec<(Concept, String)> = texts
            .iter()
            .filter(|(n, _)| seen.insert(n.as_str()))
            .filter_map(|(n, t)| graph.find_by_name(src_ty, n).map(|id| (id, t)))
            .filter_map(|(id, t)| graph.get_concept(id).ok().map(|c| (c, t.clone())))
            .collect();
        Self::scan(
            graph,
            &index,
            src_ty,
            &sheets,
            &mut records,
            &mut report,
            &mut targets,
        );
        report.targets = targets.len();
        (Self { records }, report)
    }

    fn scan(
        graph: &OntologyGraph,
        index: &MentionIndex,
        src_ty: &str,
        sheets: &[(Concept, String)],
        records: &mut VecDeque<Record>,
        report: &mut MentionReport,
        targets: &mut HashSet<(String, String)>,
    ) {
        // Hits first, so the weights see how many sheets name each target:
        // the ones linked before this pass plus the ones found in it.
        let mut hits: Vec<(&Concept, Hits)> = Vec::new();
        let mut found: HashMap<(String, String), usize> = HashMap::new();
        for (c, extra) in sheets {
            report.scanned += 1;
            let mut h = index.find(&text_of(c));
            for (key, n) in index.find(extra) {
                *h.entry(key).or_insert(0) += n;
            }
            h.retain(|(ty, name), _| !(ty == &c.concept_type && name == &c.name));
            for key in h.keys() {
                *found.entry(key.clone()).or_insert(0) += 1;
            }
            hits.push((c, h));
        }
        let total = graph.concepts_of_type(src_ty, false).len().max(1);
        let scanned: HashSet<ConceptId> = sheets.iter().map(|(c, _)| c.id).collect();
        let mut df: HashMap<(String, String), usize> = HashMap::new();
        for (key, new) in &found {
            let rel = relation_name(src_ty, &key.0);
            let before = graph
                .find_by_name(&key.0, &key.1)
                .map(|id| {
                    graph
                        .incoming_typed(id, std::slice::from_ref(&rel))
                        .iter()
                        .filter(|r| !scanned.contains(&r.source))
                        .count()
                })
                .unwrap_or(0);
            df.insert(key.clone(), before + new);
        }
        let mut declared: HashSet<String> = HashSet::new();
        for (c, h) in hits {
            for ((ty, name), count) in h {
                let rel = relation_name(src_ty, &ty);
                if declared.insert(ty.clone()) {
                    records.push_back(Record::RelationTypeDecl(RelationType {
                        name: rel.clone(),
                        domain: src_ty.to_string(),
                        range: ty.clone(),
                        cardinality: Cardinality::ManyToMany,
                        description: "mentions".into(),
                        ..Default::default()
                    }));
                }
                let key = (ty.clone(), name.clone());
                targets.insert(key.clone());
                report.links += 1;
                let mut properties: AHashMap<String, PropertyValue> = AHashMap::new();
                properties.insert("count".into(), PropertyValue::Number(f64::from(count)));
                records.push_back(Record::NamedRelation {
                    relation_type: rel,
                    source_type: src_ty.to_string(),
                    source_name: c.name.clone(),
                    target_type: ty,
                    target_name: name,
                    weight: mention_weight(count, total, df.get(&key).copied().unwrap_or(1)),
                    properties,
                });
            }
        }
    }
}

/// A sheet's words: its description and every text property.
fn text_of(c: &Concept) -> String {
    let mut s = c.description.clone();
    for v in c.properties.values() {
        if let PropertyValue::Text(t) = v {
            s.push(' ');
            s.push_str(t);
        }
    }
    s
}

#[async_trait]
impl Source for MentionSource {
    async fn next(&mut self) -> Result<Option<Record>, IngestError> {
        Ok(self.records.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_what_a_name_is_made_of() {
        let w: Vec<String> =
            words("Voir gl/w-gl100.w (gl100), puis appdb.emp.cono ; fin.").collect();
        assert_eq!(
            w,
            [
                "voir",
                "gl/w-gl100.w",
                "gl100",
                "puis",
                "appdb.emp.cono",
                "fin"
            ]
        );
    }

    #[test]
    fn a_rare_target_weighs_more_than_a_hub_and_counts_multiply() {
        let rare = mention_weight(1, 1000, 1);
        let hub = mention_weight(1, 1000, 330);
        assert!(rare > 3.0 * hub, "{rare} vs {hub}");
        assert!((mention_weight(2, 1000, 1) - 2.0 * rare).abs() < 1e-5);
        // A lone sheet naming a lone target: still above zero.
        assert!(mention_weight(1, 1, 1) > 0.0);
    }

    #[test]
    fn relation_names_are_per_type_pair() {
        assert_eq!(
            relation_name("Document", "Screen"),
            "mentions_document_screen"
        );
    }
}
