// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// A sheet's other names (`aliases`): the name search finds a sheet by
// them, on the trigram path and on the short-needle scan; an update that
// changes them, a removal, and a bulk load keep the index right.

use ontology_graph::{
    Concept, ConceptId, ConceptPatch, ConceptType, Ontology, OntologyGraph, PropertyValue, ALIASES,
};

fn graph() -> OntologyGraph {
    let mut o = Ontology::new();
    o.add_concept_type(ConceptType {
        name: "Table".into(),
        ..Default::default()
    });
    OntologyGraph::new(o)
}

fn table(name: &str, aliases: &[&str]) -> Concept {
    Concept::new(ConceptId(0), "Table", name)
        .with_property(ALIASES, PropertyValue::list(aliases.iter().copied()))
}

fn found(g: &OntologyGraph, needle: &str) -> Vec<ConceptId> {
    let (total, page) = g.list_concepts_page(None, Some(needle), 0, 100, true, true);
    assert_eq!(total, page.len());
    page.into_iter().map(|c| c.id).collect()
}

#[test]
fn the_name_search_finds_a_sheet_by_its_aliases() {
    let g = graph();
    let payvar = g
        .upsert_concept(table("appdb.payvar", &["Variables de salaire"]))
        .unwrap();
    let cono = g
        .upsert_concept(table("appdb.cono", &["Société", "Sté"]))
        .unwrap();
    assert_eq!(found(&g, "salaire"), vec![payvar], "trigram path, by alias");
    assert_eq!(
        found(&g, "socié"),
        vec![cono],
        "accents, lowercased by the caller"
    );
    assert_eq!(
        found(&g, "st"),
        vec![cono],
        "short needle: the linear scan reads the aliases"
    );
    assert_eq!(
        found(&g, "appdb"),
        vec![cono, payvar],
        "the name still matches"
    );
    assert_eq!(found(&g, "xyz"), Vec::<ConceptId>::new());

    // The aliases are resident: the sheet's own view reads them back too.
    assert_eq!(
        g.get_concept(payvar).unwrap().aliases(),
        vec!["Variables de salaire".to_string()]
    );
}

#[test]
fn an_update_or_an_upsert_moves_the_aliases_and_a_removal_drops_them() {
    let g = graph();
    let id = g
        .upsert_concept(table("appdb.payvar", &["Variables de salaire"]))
        .unwrap();
    let mut props = g.get_concept(id).unwrap().properties;
    props.insert(ALIASES.into(), PropertyValue::list(["Paie"]));
    g.update_concept(
        id,
        ConceptPatch {
            properties: Some(props),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        found(&g, "salaire"),
        Vec::<ConceptId>::new(),
        "the old alias is gone"
    );
    assert_eq!(found(&g, "paie"), vec![id]);

    // An upsert by name replaces the aliases as it replaces the sheet.
    let mut again = table("appdb.payvar", &["Salaires"]);
    again.id = id;
    g.upsert_concept(again).unwrap();
    assert_eq!(found(&g, "paie"), Vec::<ConceptId>::new());
    assert_eq!(found(&g, "salaires"), vec![id]);

    g.remove_concept(id).unwrap();
    assert_eq!(found(&g, "salaires"), Vec::<ConceptId>::new());
}

#[test]
fn a_bulk_load_rebuilds_the_alias_index() {
    let g = graph();
    let guard = g.begin_bulk();
    let id = g
        .upsert_concept(table("appdb.payvar", &["Variables de salaire"]))
        .unwrap();
    guard.finish();
    assert_eq!(found(&g, "salaire"), vec![id]);
}
