// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The ingester stamps its layer: every sheet and link gets the options'
// `origin` when it has none; a reader's fact replaces a model's guess and
// drops its confidence; without an origin option nothing is stamped.

use async_trait::async_trait;
use ontology_graph::{
    Concept, ConceptId, ConceptType, Ontology, OntologyGraph, PropertyValue, RelationType,
    CONFIDENCE, ORIGIN, ORIGIN_MODEL,
};
use ontology_io::{ingest_records_with, IngestError, IngestOptions, Record, Source};
use std::collections::VecDeque;

struct VecSource(VecDeque<Record>);

#[async_trait]
impl Source for VecSource {
    async fn next(&mut self) -> Result<Option<Record>, IngestError> {
        Ok(self.0.pop_front())
    }
}

fn ontology() -> Ontology {
    let mut o = Ontology::new();
    o.add_concept_type(ConceptType {
        name: "Table".into(),
        properties: Some(vec!["db".into()]),
        ..Default::default()
    });
    o.add_relation_type(RelationType {
        name: "joined_on".into(),
        domain: "Table".into(),
        range: "Table".into(),
        ..Default::default()
    })
    .unwrap();
    o
}

fn table(name: &str) -> Concept {
    Concept::new(ConceptId(0), "Table", name)
}

fn join(a: &str, b: &str) -> Record {
    Record::NamedRelation {
        relation_type: "joined_on".into(),
        source_type: "Table".into(),
        source_name: a.into(),
        target_type: "Table".into(),
        target_name: b.into(),
        weight: 1.0,
        properties: Default::default(),
    }
}

fn text(s: &str) -> PropertyValue {
    PropertyValue::Text(s.into())
}

#[tokio::test]
async fn the_layer_is_stamped_and_a_fact_replaces_a_guess() {
    let g = OntologyGraph::with_arc(ontology());

    // A model's guess first: marked by whoever wrote it.
    let guess = table("caba")
        .with_property(ORIGIN, text(ORIGIN_MODEL))
        .with_property(CONFIDENCE, PropertyValue::Number(0.5));
    let mut src = VecSource(VecDeque::from([Record::Concept(guess)]));
    ingest_records_with(&mut src, &g, None, IngestOptions::default())
        .await
        .unwrap();
    let id = g.find_by_name("Table", "caba").unwrap();
    assert!(g.get_concept(id).unwrap().is_guess());

    // Then the schema dump: the same sheet becomes a fact, the confidence
    // goes; the new sheet and the link are stamped too.
    let mut src = VecSource(VecDeque::from([
        Record::Concept(table("caba").with_property("db", text("msdb"))),
        Record::Concept(table("cali")),
        join("caba", "cali"),
    ]));
    let opts = IngestOptions {
        upsert: true,
        merge_properties: true,
        ..Default::default()
    }
    .with_origin("schema");
    let stats = ingest_records_with(&mut src, &g, None, opts).await.unwrap();
    assert_eq!(stats.updated, 1);
    let caba = g.get_concept(id).unwrap();
    assert_eq!(caba.origin(), Some("schema"));
    assert!(!caba.properties.contains_key(CONFIDENCE));
    assert_eq!(caba.properties.get("db"), Some(&text("msdb")));
    let cali = g.find_by_name("Table", "cali").unwrap();
    assert_eq!(g.get_concept(cali).unwrap().origin(), Some("schema"));
    let rel = g.all_relations().into_iter().next().expect("the join");
    assert_eq!(rel.origin(), Some("schema"));

    // A re-import of the same facts changes nothing.
    let mut src = VecSource(VecDeque::from([
        Record::Concept(table("caba").with_property("db", text("msdb"))),
        join("caba", "cali"),
    ]));
    let stats = ingest_records_with(&mut src, &g, None, opts).await.unwrap();
    assert_eq!((stats.updated, stats.unchanged), (0, 2), "{stats:?}");

    // Another layer never overwrites the first: the sources say the table
    // too, it stays the schema's.
    let mut src = VecSource(VecDeque::from([Record::Concept(table("caba"))]));
    ingest_records_with(&mut src, &g, None, opts.with_origin("source"))
        .await
        .unwrap();
    assert_eq!(g.get_concept(id).unwrap().origin(), Some("schema"));

    // No origin option: nothing stamped.
    let mut src = VecSource(VecDeque::from([Record::Concept(table("free"))]));
    ingest_records_with(&mut src, &g, None, IngestOptions::default())
        .await
        .unwrap();
    let free = g.find_by_name("Table", "free").unwrap();
    assert_eq!(g.get_concept(free).unwrap().origin(), None);
}
