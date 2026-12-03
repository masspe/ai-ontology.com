// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The two layers on a sheet and a link: `origin` and `confidence` are
// accepted by every type, declared or not; a model's guess is told apart
// from a fact; a sheet from before origins belongs to neither.

use ontology_graph::{
    Concept, ConceptId, ConceptType, Ontology, OntologyGraph, PropertyValue, Relation,
    RelationType, CONFIDENCE, ORIGIN, ORIGIN_MODEL,
};

fn closed_ontology() -> Ontology {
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

#[test]
fn origin_and_confidence_pass_a_closed_type_and_tell_a_guess_from_a_fact() {
    let g = OntologyGraph::with_arc(closed_ontology());
    let fact = g
        .upsert_concept(
            Concept::new(ConceptId(0), "Table", "caba")
                .with_property(ORIGIN, PropertyValue::Text("schema".into())),
        )
        .expect("a reserved property passes the closed type");
    let guess = g
        .upsert_concept(
            Concept::new(ConceptId(0), "Table", "cabb")
                .with_property(ORIGIN, PropertyValue::Text(ORIGIN_MODEL.into()))
                .with_property(CONFIDENCE, PropertyValue::Number(0.6)),
        )
        .unwrap();
    let old = g
        .upsert_concept(Concept::new(ConceptId(0), "Table", "cabc"))
        .unwrap();

    let c = g.get_concept(fact).unwrap();
    assert_eq!(c.origin(), Some("schema"));
    assert!(!c.is_guess());
    let c = g.get_concept(guess).unwrap();
    assert_eq!(c.origin(), Some("model"));
    assert!(c.is_guess());
    let c = g.get_concept(old).unwrap();
    assert_eq!(c.origin(), None);
    assert!(!c.is_guess());

    // Any other undeclared property is still refused.
    let err = g
        .upsert_concept(
            Concept::new(ConceptId(0), "Table", "cabd")
                .with_property("colour", PropertyValue::Text("red".into())),
        )
        .unwrap_err();
    assert!(err.to_string().contains("colour"), "{err}");

    let mut rel = Relation::new(Default::default(), "joined_on", fact, guess);
    rel.properties
        .insert(ORIGIN.into(), PropertyValue::Text(ORIGIN_MODEL.into()));
    let rid = g.add_relation(rel).unwrap();
    assert!(g.get_relation(rid).unwrap().is_guess());
    let plain = g
        .add_relation(Relation::new(Default::default(), "joined_on", guess, old))
        .unwrap();
    assert_eq!(g.get_relation(plain).unwrap().origin(), None);
}
