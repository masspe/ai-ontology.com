// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Entity linking: the sheets a text names become its links — by name,
//! by alias, counted, never to itself, never when the alias is ambiguous.

mod hardening_common;

use hardening_common::{VecSource, UPSERT};
use ontology_graph::{Concept, ConceptId, ConceptType, Ontology, OntologyGraph, PropertyValue};
use ontology_io::{ingest_records_with, IngestOptions, MentionIndex, MentionSource, Record};
use ontology_storage::FlakyStore;
use std::collections::VecDeque;

const MERGE: IngestOptions = IngestOptions {
    merge_properties: true,
    ..UPSERT
};

fn ty(name: &str, props: &[&str]) -> Record {
    Record::ConceptTypeDecl(ConceptType {
        name: name.into(),
        properties: Some(props.iter().map(|s| s.to_string()).collect()),
        ..Default::default()
    })
}

fn sheet(ty: &str, name: &str, description: &str, help: Option<&str>) -> Record {
    let mut c = Concept::new(ConceptId(0), ty, name);
    c.description = description.into();
    if let Some(h) = help {
        c = c.with_property("help", PropertyValue::from(h));
    }
    Record::Concept(c)
}

/// Screens, programs, tables, and documents that talk about them.
async fn world() -> (std::sync::Arc<OntologyGraph>, FlakyStore) {
    let graph = OntologyGraph::with_arc(Ontology::new());
    let store = FlakyStore::new();
    let mut src = VecSource(VecDeque::from(vec![
        ty("Screen", &["help"]),
        ty("Program", &[]),
        ty("Table", &[]),
        ty("Document", &[]),
        sheet("Screen", "gl100", "Grand livre", Some("Voir aussi gl101 pour les journaux.")),
        sheet("Screen", "gl101", "Journaux", None),
        sheet("Program", "gl/w-gl100.w", "", None),
        sheet("Program", "pr/w-gl100.w", "", None),
        sheet("Program", "gl/b-gl100.w", "", None),
        sheet("Table", "appdb.emp", "Salariés", None),
        sheet(
            "Document",
            "Ticket 1234",
            "Erreur dans GL100 à l'ouverture ; GL100 plante après b-gl100.w. La table appdb.emp est vide. Voir w-gl100.",
            None,
        ),
        sheet("Document", "Ticket 1235", "Rien de connu ici (cat, dog).", None),
    ]));
    ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    (graph, store)
}

#[tokio::test]
async fn a_text_is_linked_to_the_sheets_it_names_with_counts_and_aliases() {
    let (graph, store) = world().await;
    let to = [
        "Screen".to_string(),
        "Program".to_string(),
        "Table".to_string(),
    ];
    let index = MentionIndex::from_graph(&graph, &to);
    // `w-gl100.w` / `w-gl100` could be two programs: not an alias; `b-gl100` is.
    assert!(index.find("w-gl100").is_empty());
    assert_eq!(
        index.find("B-GL100.W b-gl100")[&("Program".into(), "gl/b-gl100.w".into())],
        2
    );

    let (mut src, report) =
        MentionSource::from_graph(&graph, &["Document".into(), "Screen".into()], &to);
    assert_eq!((report.scanned, report.targets), (4, 4), "{report:?}");
    let stats = ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    assert_eq!(stats.relations, 4, "{stats:?}");

    let ticket = graph.find_by_name("Document", "Ticket 1234").unwrap();
    let gl100 = graph.find_by_name("Screen", "gl100").unwrap();
    let rid = graph
        .relation_between(ticket, gl100, "mentions_document_screen")
        .expect("ticket → screen");
    let twice = graph.get_relation(rid).unwrap();
    assert_eq!(
        twice.properties["count"],
        PropertyValue::Number(2.0),
        "GL100 twice"
    );
    let prog = graph.find_by_name("Program", "gl/b-gl100.w").unwrap();
    let once = graph
        .relation_between(ticket, prog, "mentions_document_program")
        .map(|r| graph.get_relation(r).unwrap())
        .expect("ticket → program");
    assert_eq!(once.properties["count"], PropertyValue::Number(1.0));
    // Both named by one document of two: the count is the only difference.
    assert!(
        (twice.weight - 2.0 * once.weight).abs() < 1e-5,
        "{twice:?} {once:?}"
    );
    let emp = graph.find_by_name("Table", "appdb.emp").unwrap();
    assert!(graph
        .relation_between(ticket, emp, "mentions_document_table")
        .is_some());
    // A screen's help names another screen; never itself.
    let gl101 = graph.find_by_name("Screen", "gl101").unwrap();
    assert!(graph
        .relation_between(gl100, gl101, "mentions_screen_screen")
        .is_some());
    assert!(graph
        .relation_between(gl100, gl100, "mentions_screen_screen")
        .is_none());
    let other = graph.find_by_name("Document", "Ticket 1235").unwrap();
    assert!(graph
        .outgoing_typed(other, &["mentions_document_screen".into()])
        .is_empty());

    // Again: nothing to write.
    let written = store.records_written();
    let (mut src, _) =
        MentionSource::from_graph(&graph, &["Document".into(), "Screen".into()], &to);
    let stats = ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    assert_eq!((stats.relations, stats.updated), (0, 0), "{stats:?}");
    assert_eq!(store.records_written(), written);
}

#[test]
fn short_names_are_not_indexed() {
    let graph = OntologyGraph::with_arc(Ontology::new());
    let index = MentionIndex::from_graph(&graph, &["Nothing".into()]);
    assert!(index.is_empty());
    assert_eq!(index.len(), 0);
}

/// A table every text names is a hub: its links weigh less than the link
/// to the one screen a single text names, so the walk from a text reaches
/// the specific sheet first. Dotted names are found by their last part.
#[tokio::test]
async fn a_hub_weighs_less_than_a_rare_target_and_a_sync_scans_only_its_sheets() {
    let graph = OntologyGraph::with_arc(Ontology::new());
    let store = FlakyStore::new();
    let mut src = VecSource(VecDeque::from(vec![
        ty("Screen", &[]),
        ty("Table", &[]),
        ty("Note", &[]),
        sheet("Screen", "gl100", "Grand livre", None),
        sheet("Table", "appdb.orders", "Commandes", None),
        sheet("Note", "N-1", "orders bloquées dans gl100", None),
        sheet("Note", "N-2", "orders en retard", None),
        sheet("Note", "N-3", "orders livrées", None),
        sheet("Note", "N-4", "orders annulées", None),
    ]));
    ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    let to = ["Screen".to_string(), "Table".to_string()];

    // The sync's entry point: the sheets it just wrote, by name, once each.
    let names: Vec<String> = ["N-1", "N-2", "N-3", "N-4", "N-4", "nope"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (mut src, report) = MentionSource::for_sheets(&graph, "Note", &names, &to);
    assert_eq!(
        (report.scanned, report.links, report.targets),
        (4, 5, 2),
        "{report:?}"
    );
    let stats = ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    assert_eq!(stats.relations, 5, "{stats:?}");

    let n1 = graph.find_by_name("Note", "N-1").unwrap();
    let orders = graph.find_by_name("Table", "appdb.orders").unwrap();
    let gl100 = graph.find_by_name("Screen", "gl100").unwrap();
    let hub = graph
        .relation_between(n1, orders, "mentions_note_table")
        .map(|r| graph.get_relation(r).unwrap())
        .expect("`orders` names appdb.orders");
    let rare = graph
        .relation_between(n1, gl100, "mentions_note_screen")
        .map(|r| graph.get_relation(r).unwrap())
        .unwrap();
    assert!(rare.weight > 1.5 * hub.weight, "{rare:?} vs {hub:?}");
    assert_eq!(hub.properties["count"], PropertyValue::Number(1.0));

    // One sheet again, later: the weights see the links the others already
    // have, so nothing changes and nothing is written.
    let written = store.records_written();
    let (mut src, report) = MentionSource::for_sheets(&graph, "Note", &["N-1".to_string()], &to);
    assert_eq!(report.scanned, 1);
    let stats = ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    assert_eq!((stats.relations, stats.updated), (0, 0), "{stats:?}");
    assert_eq!(store.records_written(), written);
}

/// A ticket's prose is read beside the sheet and never stored: the links
/// come from it all the same, and the sheet stays thin.
#[tokio::test]
async fn text_read_beside_a_sheet_links_it_without_being_stored() {
    let graph = OntologyGraph::with_arc(Ontology::new());
    let store = FlakyStore::new();
    let mut src = VecSource(VecDeque::from(vec![
        ty("Screen", &[]),
        ty("Ticket", &[]),
        sheet("Screen", "gl100", "Grand livre", None),
        sheet("Ticket", "T-1", "", None),
        sheet("Ticket", "T-2", "gl100 dans le titre", None),
    ]));
    ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    let to = ["Screen".to_string()];
    let texts = vec![
        (
            "T-1".to_string(),
            "la solution : relancer gl100 puis gl100".to_string(),
        ),
        ("T-2".to_string(), String::new()),
        ("T-9".to_string(), "gl100".to_string()),
    ];
    let (mut src, report) = MentionSource::for_texts(&graph, "Ticket", &texts, &to);
    assert_eq!(
        (report.scanned, report.links, report.targets),
        (2, 2, 1),
        "{report:?}"
    );
    ingest_records_with(&mut src, &graph, Some(&store), MERGE)
        .await
        .unwrap();
    let t1 = graph.find_by_name("Ticket", "T-1").unwrap();
    let gl100 = graph.find_by_name("Screen", "gl100").unwrap();
    let r = graph
        .relation_between(t1, gl100, "mentions_ticket_screen")
        .map(|r| graph.get_relation(r).unwrap())
        .expect("linked from the text read beside it");
    assert_eq!(r.properties["count"], PropertyValue::Number(2.0));
    let c = graph.get_concept(t1).unwrap();
    assert!(
        c.description.is_empty()
            && !c
                .properties
                .values()
                .any(|v| matches!(v, PropertyValue::Text(t) if t.contains("solution")))
    );
}
