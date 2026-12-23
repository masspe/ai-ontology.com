// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! `HybridIndex` invariants: indexing is idempotent, forgetting is
//! complete, ranking is deterministic and bounded by `top_k`, the weight
//! extremes select one signal, and retrieval degrades gracefully on empty
//! or tiny graphs.

use std::sync::Arc;

use ontology_graph::{
    Concept, ConceptId, ConceptType, Ontology, OntologyGraph, PropertyValue, Relation, RelationId,
    RelationType, TraversalSpec,
};
use ontology_index::{
    Embedder, HashEmbedder, HybridIndex, LexicalIndex, RetrievalRequest, VectorIndex,
};

fn ontology() -> Ontology {
    let mut o = Ontology::new();
    o.add_concept_type(ConceptType {
        name: "Topic".into(),
        ..Default::default()
    });
    o.add_concept_type(ConceptType {
        name: "Subtopic".into(),
        parent: Some("Topic".into()),
        ..Default::default()
    });
    o.add_relation_type(RelationType {
        name: "related_to".into(),
        domain: "Topic".into(),
        range: "Topic".into(),
        ..Default::default()
    })
    .unwrap();
    o
}

fn topic(g: &OntologyGraph, name: &str, description: &str) -> ConceptId {
    g.upsert_concept(Concept::new(ConceptId(0), "Topic", name).with_description(description))
        .unwrap()
}

/// Three well-separated topics so lexical matches are unambiguous.
fn corpus() -> (Arc<OntologyGraph>, ConceptId, ConceptId, ConceptId) {
    let g = OntologyGraph::with_arc(ontology());
    let rag = topic(
        &g,
        "Retrieval Augmented Generation",
        "grounding language models with retrieved passages",
    );
    let knit = topic(&g, "Knitting", "looping yarn into fabric with needles");
    let bread = topic(
        &g,
        "Sourdough Baking",
        "fermenting flour and water into bread",
    );
    (g, rag, knit, bread)
}

fn req(query: &str) -> RetrievalRequest {
    RetrievalRequest {
        query: query.into(),
        ..Default::default()
    }
}

fn ranked_ids(idx: &HybridIndex, r: &RetrievalRequest) -> Vec<ConceptId> {
    idx.rank(r).iter().map(|s| s.id).collect()
}

/// `reindex_all` and repeated `index_concept` are idempotent: no duplicate
/// rows, identical scores, identical ranking.
#[test]
fn reindex_all_and_index_concept_are_idempotent() {
    let (g, rag, _, _) = corpus();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let once = idx.rank(&req("retrieval augmented generation"));
    idx.reindex_all();
    idx.index_concept(rag).unwrap();
    idx.index_concept(rag).unwrap();
    let thrice = idx.rank(&req("retrieval augmented generation"));
    assert_eq!(once.len(), thrice.len());
    for (a, b) in once.iter().zip(&thrice) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.score, b.score, "scores must not drift with re-indexing");
        assert_eq!(a.lexical, b.lexical);
        assert_eq!(a.vector, b.vector);
    }
    assert_eq!(once.first().map(|s| s.id), Some(rag));
    // Indexing an unknown concept is an error and changes nothing.
    assert!(idx.index_concept(ConceptId(999)).is_err());
    assert_eq!(
        ranked_ids(&idx, &req("retrieval augmented generation")),
        vec![rag]
    );
}

/// After `forget`, a concept can no longer be retrieved by either signal,
/// while its neighbours still are; forgetting twice or forgetting an
/// unknown id is harmless.
#[test]
fn forget_removes_a_concept_from_both_signals() {
    let (g, rag, knit, bread) = corpus();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    assert_eq!(ranked_ids(&idx, &req("knitting yarn needles")), vec![knit]);
    idx.forget(knit);
    idx.forget(knit);
    idx.forget(ConceptId(999));
    let after = ranked_ids(&idx, &req("knitting yarn needles"));
    assert!(
        !after.contains(&knit),
        "forgotten concept still ranked: {after:?}"
    );
    // Pure-vector and pure-lexical requests agree it is gone.
    for w in [0.0, 1.0] {
        let r = RetrievalRequest {
            lexical_weight: w,
            ..req("knitting yarn needles")
        };
        assert!(!ranked_ids(&idx, &r).contains(&knit), "weight {w}");
    }
    assert_eq!(ranked_ids(&idx, &req("sourdough bread flour")), vec![bread]);
    assert_eq!(
        ranked_ids(&idx, &req("retrieval augmented generation")),
        vec![rag]
    );
    // Forgetting everything empties the ranking entirely.
    idx.forget(rag);
    idx.forget(bread);
    assert!(idx.rank(&req("retrieval augmented generation")).is_empty());
    let (scored, sg) = idx.retrieve(&req("bread"));
    assert!(scored.is_empty() && sg.is_empty());
}

/// Retrieval on an empty graph, or on an index that was never filled,
/// returns empty results rather than failing.
#[test]
fn retrieve_on_an_empty_graph_or_unfilled_index_is_empty() {
    let g = OntologyGraph::with_arc(ontology());
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let (scored, sg) = idx.retrieve(&req("anything at all"));
    assert!(scored.is_empty());
    assert!(sg.is_empty() && sg.relations.is_empty() && sg.seeds.is_empty());
    let (scored, _) = idx.retrieve(&req(""));
    assert!(scored.is_empty());
    // Concepts in the graph but never indexed are not retrievable.
    topic(&g, "Knitting", "yarn");
    assert!(idx.rank(&req("knitting yarn")).is_empty());
    // An empty query over a filled index yields nothing lexical; the
    // vector side of an empty query is a zero vector, so nothing scores.
    idx.reindex_all();
    assert!(
        idx.rank(&req("")).is_empty(),
        "empty query must not return the whole corpus"
    );
}

/// `lexical_weight` at the extremes (and beyond, clamped) selects exactly
/// one signal: the fused score equals that component for every hit.
#[test]
fn weight_extremes_select_a_single_signal_deterministically() {
    let (g, _, _, _) = corpus();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let q = "retrieval augmented generation with retrieved passages";
    for (w, label) in [(1.0f32, "lexical"), (5.0, "lexical (clamped)")] {
        let out = idx.rank(&RetrievalRequest {
            lexical_weight: w,
            top_k: 10,
            ..req(q)
        });
        assert!(!out.is_empty());
        for s in &out {
            assert_eq!(
                s.score, s.lexical,
                "{label}: score must equal the lexical component"
            );
        }
    }
    for (w, label) in [(0.0f32, "vector"), (-3.0, "vector (clamped)")] {
        let out = idx.rank(&RetrievalRequest {
            lexical_weight: w,
            top_k: 10,
            ..req(q)
        });
        assert!(!out.is_empty());
        for s in &out {
            assert_eq!(
                s.score, s.vector,
                "{label}: score must equal the vector component"
            );
        }
    }
    // The blend is the documented convex combination and the best hit is
    // normalised to 1 on each side.
    let out = idx.rank(&RetrievalRequest {
        lexical_weight: 0.25,
        top_k: 10,
        ..req(q)
    });
    for s in &out {
        let expected = 0.25 * s.lexical + 0.75 * s.vector;
        assert!((s.score - expected).abs() < 1e-6, "{s:?}");
        assert!(s.lexical <= 1.0 + 1e-6 && s.vector <= 1.0 + 1e-6);
    }
    assert!(out.iter().any(|s| (s.lexical - 1.0).abs() < 1e-6));
    // Two identical calls give byte-identical rankings.
    let a = idx.rank(&RetrievalRequest {
        lexical_weight: 0.5,
        ..req(q)
    });
    let b = idx.rank(&RetrievalRequest {
        lexical_weight: 0.5,
        ..req(q)
    });
    assert_eq!(
        a.iter()
            .map(|s| (s.id, s.score.to_bits()))
            .collect::<Vec<_>>(),
        b.iter()
            .map(|s| (s.id, s.score.to_bits()))
            .collect::<Vec<_>>()
    );
    // Ranking is sorted by descending score.
    for w in a.windows(2) {
        assert!(w[0].score >= w[1].score);
    }
}

/// `top_k = 0` yields nothing; `top_k` above the corpus size never pads
/// the result beyond the relevant concepts; results never exceed `top_k`.
#[test]
fn top_k_zero_and_oversized_are_handled() {
    let (g, rag, _, _) = corpus();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let q = "retrieval augmented generation";
    let (scored, sg) = idx.retrieve(&RetrievalRequest { top_k: 0, ..req(q) });
    assert!(scored.is_empty());
    assert!(sg.is_empty());
    let big = idx.rank(&RetrievalRequest {
        top_k: 1_000,
        ..req(q)
    });
    assert!(big.len() <= 3);
    assert_eq!(big.first().map(|s| s.id), Some(rag));
    // A query touching every concept is still capped at top_k.
    let broad = "retrieval knitting sourdough";
    assert_eq!(
        idx.rank(&RetrievalRequest {
            top_k: 3,
            lexical_weight: 1.0,
            ..req(broad)
        })
        .len(),
        3
    );
    assert_eq!(
        idx.rank(&RetrievalRequest {
            top_k: 2,
            lexical_weight: 1.0,
            ..req(broad)
        })
        .len(),
        2
    );
    assert_eq!(
        idx.rank(&RetrievalRequest {
            top_k: 1,
            lexical_weight: 1.0,
            ..req(broad)
        })
        .len(),
        1
    );
}

/// The expansion spec is honoured end to end: depth 0 returns only the
/// seeds, depth 1 pulls in neighbours and the connecting relations.
#[test]
fn retrieve_expands_seeds_according_to_the_spec() {
    let (g, rag, knit, bread) = corpus();
    g.add_relation(Relation::new(RelationId(0), "related_to", rag, knit))
        .unwrap();
    g.add_relation(Relation::new(RelationId(0), "related_to", knit, bread))
        .unwrap();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let q = "retrieval augmented generation";
    let (scored, sg0) = idx.retrieve(&RetrievalRequest {
        expansion: TraversalSpec {
            max_depth: 0,
            ..Default::default()
        },
        ..req(q)
    });
    assert_eq!(scored.iter().map(|s| s.id).collect::<Vec<_>>(), vec![rag]);
    assert_eq!(sg0.seeds, vec![rag]);
    assert_eq!(sg0.concepts.len(), 1);
    assert!(sg0.relations.is_empty());
    let (_, sg1) = idx.retrieve(&RetrievalRequest {
        expansion: TraversalSpec {
            max_depth: 1,
            ..Default::default()
        },
        ..req(q)
    });
    assert_eq!(sg1.concepts.len(), 2);
    assert_eq!(sg1.relations.len(), 1);
    assert_eq!(sg1.depth_of[&knit], 1);
    let (_, sg2) = idx.retrieve(&RetrievalRequest {
        expansion: TraversalSpec {
            max_depth: 2,
            ..Default::default()
        },
        ..req(q)
    });
    assert_eq!(sg2.concepts.len(), 3);
    assert_eq!(sg2.depth_of[&bread], 2);
    // The expansion follows the graph as it is *now*, not as indexed.
    g.remove_concept(knit).unwrap();
    idx.forget(knit);
    let (_, sg) = idx.retrieve(&RetrievalRequest {
        expansion: TraversalSpec {
            max_depth: 2,
            ..Default::default()
        },
        ..req(q)
    });
    assert_eq!(sg.concepts.len(), 1);
}

/// The concept-type filter honours subtypes and an unknown type yields
/// nothing rather than everything.
#[test]
fn concept_type_filter_honours_subtypes_and_unknown_types() {
    let g = OntologyGraph::with_arc(ontology());
    let sub = g
        .upsert_concept(Concept::new(ConceptId(0), "Subtopic", "Vector Search"))
        .unwrap();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let with_parent = RetrievalRequest {
        concept_types: vec!["Topic".into()],
        ..req("vector search")
    };
    assert_eq!(ranked_ids(&idx, &with_parent), vec![sub]);
    let with_child = RetrievalRequest {
        concept_types: vec!["Subtopic".into()],
        ..req("vector search")
    };
    assert_eq!(ranked_ids(&idx, &with_child), vec![sub]);
    let unknown = RetrievalRequest {
        concept_types: vec!["Nope".into()],
        ..req("vector search")
    };
    assert!(ranked_ids(&idx, &unknown).is_empty());
}

/// A custom embedder is used as given and its dimension is respected.
#[test]
fn custom_embedder_is_used_as_given() {
    struct Constant;
    impl Embedder for Constant {
        fn dim(&self) -> usize {
            4
        }
        fn embed(&self, _text: &str) -> Vec<f32> {
            vec![0.5, 0.5, 0.5, 0.5]
        }
    }
    let (g, rag, _, _) = corpus();
    let idx = HybridIndex::new(g.clone(), Arc::new(Constant));
    idx.reindex_all();
    // Every vector is identical, so the vector signal cannot discriminate:
    // the lexical signal decides and RAG wins on its own query.
    let out = idx.rank(&RetrievalRequest {
        lexical_weight: 0.5,
        ..req("retrieval augmented generation")
    });
    assert_eq!(out.first().map(|s| s.id), Some(rag));
    assert!(
        out.iter().all(|s| (s.vector - 1.0).abs() < 1e-6),
        "all vectors tie at the max"
    );
    assert_eq!(HashEmbedder::new(16).dim(), 16);
    assert_eq!(HashEmbedder::new(16).embed("x y").len(), 16);
}

/// The standalone indexes: re-inserting an id replaces its row instead of
/// duplicating it, `remove` is complete, and search honours `limit`.
#[test]
fn lexical_and_vector_indexes_replace_rows_and_honour_limit() {
    let lex = LexicalIndex::new();
    lex.insert(ConceptId(1), "alpha beta");
    lex.insert(ConceptId(1), "gamma");
    assert!(lex.search("alpha", 10).is_empty(), "old postings replaced");
    assert_eq!(lex.search("gamma", 10).len(), 1);
    lex.insert(ConceptId(2), "gamma gamma");
    assert_eq!(lex.search("gamma", 1).len(), 1);
    assert_eq!(lex.search("gamma", 10).len(), 2);
    assert_eq!(lex.search("gamma", 0).len(), 0);
    lex.remove(ConceptId(1));
    lex.remove(ConceptId(1));
    assert_eq!(
        lex.search("gamma", 10)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        vec![ConceptId(2)]
    );
    lex.remove(ConceptId(2));
    assert!(lex.search("gamma", 10).is_empty());

    let vec = VectorIndex::new(Arc::new(HashEmbedder::new(32)));
    assert!(vec.is_empty());
    vec.insert(ConceptId(1), "alpha");
    vec.insert(ConceptId(1), "beta");
    assert_eq!(vec.len(), 1, "re-insert replaces");
    vec.insert(ConceptId(2), "gamma");
    assert_eq!(vec.search("beta", 1).len(), 1);
    assert_eq!(vec.search("beta", 1)[0].0, ConceptId(1));
    assert_eq!(vec.search("beta", 0).len(), 0);
    vec.remove(ConceptId(1));
    vec.remove(ConceptId(1));
    assert_eq!(vec.len(), 1);
    assert_eq!(vec.search("anything", 10).len(), 1);
}

/// The vector index removes by swap: the row moved into the hole keeps a
/// correct position, so a later re-insert of it replaces instead of
/// duplicating and a later removal finds it.
#[test]
fn vector_swap_remove_keeps_positions_consistent() {
    let vec = VectorIndex::new(Arc::new(HashEmbedder::new(32)));
    vec.insert(ConceptId(1), "alpha");
    vec.insert(ConceptId(2), "beta");
    vec.insert(ConceptId(3), "gamma");
    vec.remove(ConceptId(1)); // gamma moves to slot 0
    assert_eq!(vec.len(), 2);
    vec.insert(ConceptId(3), "gamma delta");
    assert_eq!(vec.len(), 2, "re-insert of the moved row replaces it");
    // Which ids are present is the invariant; their order depends on the
    // hash embedder's collisions, which differ between platforms.
    let ids = |v: Vec<(ConceptId, f32)>| {
        let mut ids: Vec<u64> = v.into_iter().map(|(id, _)| id.0).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(vec.search("delta", 10)), vec![2, 3]);
    vec.remove(ConceptId(3));
    assert_eq!(vec.len(), 1);
    assert_eq!(ids(vec.search("beta", 10)), vec![2]);
    vec.remove(ConceptId(2));
    assert!(vec.is_empty());

    // Lexical: an update only rewrites the document's own terms; a term
    // whose last document leaves disappears from the vocabulary.
    let lex = LexicalIndex::new();
    lex.insert(ConceptId(1), "alpha beta");
    lex.insert(ConceptId(2), "beta gamma");
    lex.insert(ConceptId(1), "delta");
    assert_eq!(lex.search("alpha", 10).len(), 0);
    assert_eq!(lex.search("beta", 10).len(), 1);
    assert_eq!(lex.search("delta", 10)[0].0, ConceptId(1));
    lex.remove(ConceptId(2));
    assert!(lex.search("gamma", 10).is_empty());
    assert!(lex.search("beta", 10).is_empty());
}

/// Deterministic pseudo-random unit vectors (LCG), no dependency.
fn unit_vectors(n: usize, dim: usize, seed: u64) -> Vec<Vec<f32>> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            let mut v: Vec<f32> = (0..dim)
                .map(|_| {
                    x = x
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    ((x >> 33) as f32 / (1u64 << 31) as f32) - 0.5
                })
                .collect();
            let norm = v.iter().map(|a| a * a).sum::<f32>().sqrt();
            v.iter_mut().for_each(|a| *a /= norm);
            v
        })
        .collect()
}

/// Parallel scan: above 16 384 rows the scan is split
/// across the cores; its result must be the one a single scan gives.
#[test]
fn parallel_scan_returns_the_same_top_k_as_a_single_scan() {
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(32));
    let idx = VectorIndex::new(embedder.clone());
    let rows = unit_vectors(50_000, 32, 7);
    for (i, v) in rows.iter().enumerate() {
        idx.insert_vector(ConceptId(i as u64 + 1), v);
    }
    assert_eq!(idx.len(), 50_000);
    // Overwriting a row keeps the count; removing the first row moves the
    // last one into its slot without losing anybody.
    idx.insert_vector(ConceptId(1), &rows[1]);
    assert_eq!(idx.len(), 50_000);
    idx.remove(ConceptId(1));
    assert_eq!(idx.len(), 49_999);
    // The last row, moved into slot 0 by the swap-remove, is still there.
    let last = ConceptId(50_000);
    let all = idx.search("placeholder", 50_000);
    assert_eq!(all.len(), 49_999);
    assert!(all.iter().any(|(id, _)| *id == last), "row 50 000 vanished");
    assert!(
        all.iter().all(|(id, _)| *id != ConceptId(1)),
        "row 1 still listed"
    );

    let q = "alpha beta gamma delta";
    let qv = embedder.embed(q);
    let mut expected: Vec<(ConceptId, f32)> = (1..50_000usize)
        .map(|i| {
            let id = ConceptId(i as u64 + 1);
            (id, ontology_index::embed::cosine(&qv, &rows[i]))
        })
        .collect();
    expected.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    expected.truncate(10);
    let got = idx.search(q, 10);
    assert_eq!(
        got.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        expected.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        "parallel top-10 differs from the single scan"
    );
    assert!(idx.search(q, 0).is_empty());
}

/// Parallel reindex: `reindex_all` tokenises and embeds on every core; the index
/// it builds must rank like one filled concept by concept.
#[test]
fn parallel_reindex_matches_incremental_indexing() {
    let g = OntologyGraph::with_arc(ontology());
    let words = [
        "ledger", "invoice", "audit", "graph", "tenant", "segment", "vector", "cursor",
    ];
    for i in 0..10_000u64 {
        let a = words[(i % 8) as usize];
        let b = words[((i / 8) % 8) as usize];
        topic(
            &g,
            &format!("topic-{i}"),
            &format!("about {a} and {b} number {i}"),
        );
    }
    let bulk = HybridIndex::with_default_embedder(g.clone());
    let report = bulk.reindex_all_timed();
    assert_eq!(report.concepts, 10_000);
    assert!(report.lexical_ms >= 0.0 && report.vector_ms >= 0.0);
    let one_by_one = HybridIndex::with_default_embedder(g.clone());
    for c in g.all_concepts() {
        one_by_one.index_concept(c.id).unwrap();
    }
    // Thousands of documents tie on both signals (64 distinct bags of
    // words), so which of the tied ids fill a top-8 depends on hash-map
    // order; the scores are what both indexes must agree on, and a unique
    // token has a unique winner.
    let vector_scores = |idx: &HybridIndex, q: &str| -> Vec<i64> {
        let r = RetrievalRequest {
            query: q.into(),
            lexical_weight: 0.0,
            ..Default::default()
        };
        idx.rank(&r)
            .iter()
            .map(|s| (s.vector * 1e5).round() as i64)
            .collect()
    };
    for q in ["ledger audit", "vector segment number 42", "tenant"] {
        assert_eq!(
            vector_scores(&bulk, q),
            vector_scores(&one_by_one, q),
            "query {q}"
        );
    }
    let lexical_only = RetrievalRequest {
        query: "42".into(),
        lexical_weight: 1.0,
        ..Default::default()
    };
    let first = |idx: &HybridIndex| ranked_ids(idx, &lexical_only)[0];
    assert_eq!(first(&bulk), first(&one_by_one));
    assert_eq!(g.get_concept(first(&bulk)).unwrap().name, "topic-42");
    // The lexical index still updates and forgets a document through its
    // interned terms.
    let lex = LexicalIndex::new();
    lex.insert(ConceptId(1), "alpha beta");
    lex.insert(ConceptId(2), "beta gamma");
    lex.insert(ConceptId(1), "gamma only");
    assert_eq!(lex.search("alpha", 5), Vec::<(ConceptId, f32)>::new());
    assert_eq!(lex.search("gamma", 5).len(), 2);
    lex.remove(ConceptId(2));
    assert_eq!(lex.search("gamma", 5).len(), 1);
}

// ---------------------------------------------------------------------------
// Grain and names (A.14): BM25, the naming boost, detail types

/// An ERP-shaped ontology: `Screen` and `Table` are the grain people ask
/// about, `Field` is below it (`detail`), `Column` is a detail subtype.
fn erp_ontology() -> Ontology {
    let mut o = Ontology::new();
    for name in ["Screen", "Table", "Document"] {
        o.add_concept_type(ConceptType {
            name: name.into(),
            ..Default::default()
        });
    }
    o.add_concept_type(ConceptType {
        name: "Field".into(),
        detail: true,
        ..Default::default()
    });
    o.add_concept_type(ConceptType {
        name: "Column".into(),
        parent: Some("Field".into()),
        ..Default::default()
    });
    o
}

fn sheet(g: &OntologyGraph, ty: &str, name: &str, description: &str) -> ConceptId {
    g.upsert_concept(Concept::new(ConceptId(0), ty, name).with_description(description))
        .unwrap()
}

/// Enough unrelated sheets for a word in a few of them to be rare.
fn filler(g: &OntologyGraph) {
    for i in 0..40 {
        sheet(
            g,
            "Document",
            &format!("Page {i}"),
            &format!("texte{i} page{i}"),
        );
    }
}

/// BM25: repeats of a term saturate and a long sheet is not ranked under
/// a short one for its length alone — a screen with its help page, which
/// says the word eight times in two hundred, outranks a five-word label
/// that says it once (the old tf/length score put the label 2.5× ahead).
#[test]
fn a_long_sheet_that_says_the_word_more_outranks_a_short_one_that_says_it_once() {
    let lex = LexicalIndex::new();
    let filler: Vec<String> = (0..192).map(|i| format!("w{i}")).collect();
    let long = format!(
        "{} comptes comptes comptes comptes comptes comptes comptes comptes",
        filler.join(" ")
    );
    lex.insert(ConceptId(1), &long);
    lex.insert(ConceptId(2), "libelle du plan des comptes");
    let hits = lex.search("comptes", 10);
    assert_eq!(hits[0].0, ConceptId(1), "{hits:?}");
    assert!(hits[1].1 > 0.0);
    // Updating a sheet's text moves the corpus average with it.
    lex.insert(ConceptId(1), "comptes");
    let again = lex.search("comptes", 10);
    assert!(again.iter().all(|(_, s)| *s > 0.0));
}

/// `rarity`: 0 for a word the index never saw, near 0 for one it sees
/// everywhere, 1 for a word in one sheet of many, in between otherwise.
#[test]
fn rarity_grades_how_identifying_a_word_is() {
    let lex = LexicalIndex::new();
    for i in 0..50u64 {
        lex.insert(ConceptId(i), "alpha");
    }
    lex.insert(ConceptId(50), "alpha zeta");
    lex.insert(ConceptId(51), "alpha beta");
    lex.insert(ConceptId(52), "alpha beta");
    assert_eq!(lex.rarity("omega"), 0.0);
    let alpha = lex.rarity("alpha");
    let beta = lex.rarity("beta");
    let zeta = lex.rarity("zeta");
    assert!(alpha < 0.05, "everywhere: {alpha}");
    assert!(alpha < beta && beta < zeta, "{alpha} {beta} {zeta}");
    assert!((zeta - 1.0).abs() < 1e-6, "one sheet: {zeta}");
    let one = LexicalIndex::new();
    one.insert(ConceptId(1), "solo");
    assert!(one.rarity("solo") <= 1.0);
}

/// `search_where` filters before the cut to `limit`: the best kept sheet
/// is returned even when a dropped one scored higher.
#[test]
fn filtered_search_cuts_after_filtering() {
    let lex = LexicalIndex::new();
    lex.insert(ConceptId(1), "gamma gamma gamma");
    lex.insert(ConceptId(2), "gamma delta epsilon");
    let keep = |id: ConceptId| id != ConceptId(1);
    assert_eq!(lex.search("gamma", 1)[0].0, ConceptId(1));
    assert_eq!(lex.search_where("gamma", 1, keep)[0].0, ConceptId(2));

    let vec = VectorIndex::new(Arc::new(HashEmbedder::new(32)));
    vec.insert(ConceptId(1), "gamma");
    vec.insert(ConceptId(2), "gamma delta");
    assert_eq!(vec.search("gamma", 1)[0].0, ConceptId(1));
    assert_eq!(vec.search_where("gamma", 1, &keep)[0].0, ConceptId(2));
}

/// A sheet the query names (`gl100`, `sdba` for `appdb.sdba`) comes
/// first, whatever its text scored and even under the relevance floor a
/// long help text would have put it; a one-character segment (`w` of
/// `gl/w-gl100.w`) never names.
#[test]
fn a_sheet_the_query_names_comes_first() {
    let g = OntologyGraph::with_arc(erp_ontology());
    let help: Vec<String> = (0..300).map(|i| format!("mot{i}")).collect();
    let screen = sheet(&g, "Screen", "gl100", &help.join(" "));
    let _doc = sheet(
        &g,
        "Document",
        "Saisie des ecritures (gl100)",
        "gl100 gl100 gl100 gl100 ouvre la saisie gl100",
    );
    let table = sheet(&g, "Table", "appdb.sdba", "Salaries");
    let _other = sheet(&g, "Table", "appdb.sdba_cs", "Salaries, sdba sdba sdba");
    let w = sheet(&g, "Screen", "gl/w-gl100.w", "w w w");
    filler(&g);
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();

    let r = |q: &str| {
        idx.rank(&RetrievalRequest {
            lexical_weight: 1.0,
            top_k: 3,
            ..req(q)
        })
    };
    assert_eq!(r("gl100").first().map(|s| s.id), Some(screen));
    assert_eq!(r("ou est gl100").first().map(|s| s.id), Some(screen));
    assert_eq!(r("sdba").first().map(|s| s.id), Some(table));
    assert_eq!(
        r("quels programmes modifient la table appdb.sdba")
            .first()
            .map(|s| s.id),
        Some(table)
    );
    let top_w = r("w").into_iter().next().unwrap();
    assert_eq!(top_w.id, w, "the only sheet saying w");
    assert!(top_w.score <= 1.0 + 1e-6, "not named by w: {}", top_w.score);
    // The boost sits on top of the fused score: a named sheet's score is
    // more than its best signal.
    let top = r("gl100").into_iter().next().unwrap();
    assert!(top.score > top.lexical.max(top.vector));
}

/// Detail sheets (fields) are seeds only by their full name
/// (`sdba.comment`, `appdb.sdba.comment`) or when their type is asked
/// for: a bare `comment` is a French word, not a field. A subtype of a
/// detail type is detail too.
#[test]
fn detail_sheets_are_seeds_only_by_full_name_or_by_type() {
    let g = OntologyGraph::with_arc(erp_ontology());
    let table = sheet(&g, "Table", "appdb.sdba", "Salarie");
    let field = sheet(&g, "Field", "appdb.sdba.comment", "Commentaire du salarie");
    let column = sheet(&g, "Column", "appdb.sdba.km", "km du salarie");
    let doc = sheet(&g, "Document", "Comment creer un salarie", "comment creer");
    filler(&g);
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let ids = |r: RetrievalRequest| ranked_ids(&idx, &r);
    let lex = |q: &str| RetrievalRequest {
        lexical_weight: 1.0,
        top_k: 5,
        ..req(q)
    };

    let plain = ids(lex("salarie km comment"));
    assert!(plain.contains(&doc) && plain.contains(&table), "{plain:?}");
    assert!(
        !plain.contains(&field) && !plain.contains(&column),
        "{plain:?}"
    );

    assert_eq!(ids(lex("sdba.comment")).first(), Some(&field));
    assert_eq!(
        ids(lex("que contient appdb.sdba.comment ?")).first(),
        Some(&field)
    );
    assert_eq!(ids(lex("appdb.sdba.km")).first(), Some(&column));

    let by_type = ids(RetrievalRequest {
        concept_types: vec!["Field".into()],
        ..lex("comment")
    });
    assert!(by_type.contains(&field), "{by_type:?}");
    assert!(!by_type.contains(&doc), "{by_type:?}");
}

/// A reader's visibility on the request: a hidden sheet is never a
/// candidate, whatever it scored, and the expansion inherits it.
#[test]
fn a_hidden_sheet_is_never_a_candidate_and_the_expansion_inherits_the_reader() {
    let (g, rag, knit, bread) = corpus();
    g.add_relation(Relation {
        id: RelationId(0),
        relation_type: "related_to".into(),
        source: rag,
        target: knit,
        weight: 1.0,
        properties: Default::default(),
    })
    .unwrap();
    let idx = HybridIndex::with_default_embedder(g.clone());
    idx.reindex_all();
    let outsider = ontology_graph::Visibility::new(1, move |id| id != rag);

    let open = RetrievalRequest {
        lexical_weight: 1.0,
        top_k: 5,
        expansion: TraversalSpec {
            max_depth: 1,
            ..Default::default()
        },
        ..req("retrieval augmented generation")
    };
    let (scored, sub) = idx.retrieve(&open);
    assert_eq!(scored.first().map(|s| s.id), Some(rag));
    assert!(
        sub.concepts.iter().any(|c| c.id == knit),
        "expanded to the neighbour"
    );

    let limited = RetrievalRequest {
        visible: Some(outsider.clone()),
        ..open.clone()
    };
    let (scored, sub) = idx.retrieve(&limited);
    assert!(scored.iter().all(|s| s.id != rag), "{scored:?}");
    assert!(sub.concepts.iter().all(|c| c.id != rag));

    // Seeds the reader may see still expand, but never into a hidden sheet.
    let from_knit = RetrievalRequest {
        visible: Some(ontology_graph::Visibility::new(2, move |id| id != rag)),
        ..RetrievalRequest {
            lexical_weight: 1.0,
            top_k: 5,
            expansion: TraversalSpec {
                max_depth: 1,
                ..Default::default()
            },
            ..req("knitting yarn needles")
        }
    };
    let (scored, sub) = idx.retrieve(&from_knit);
    assert_eq!(scored.first().map(|s| s.id), Some(knit));
    assert!(
        sub.concepts.iter().all(|c| c.id != rag),
        "{:?}",
        sub.concepts
    );
    let _ = bread;
}

/// Three sheets of the same text score the same: the question's client's
/// one comes first, then the most recent; a stronger match stays above
/// them all, whatever its date.
#[test]
fn inside_the_score_band_the_client_comes_first_then_the_most_recent() {
    let g = OntologyGraph::with_arc(ontology());
    let note = |name: &str, date: &str| {
        g.upsert_concept(
            Concept::new(ConceptId(0), "Topic", name)
                .with_description("yarn looped with needles")
                .with_property("date", PropertyValue::Text(date.into())),
        )
        .unwrap()
    };
    let old = note("Note A", "2016-01-01");
    let mid = note("Note B", "2019-06-01");
    let new = note("Note C", "2024-05-03");
    // Undated, but as long as the others: the lexical score must tie.
    let undated = g
        .upsert_concept(
            Concept::new(ConceptId(0), "Topic", "Note D")
                .with_description("yarn looped with needles")
                .with_property("ref", PropertyValue::Text("none-none-none".into())),
        )
        .unwrap();
    let acme = topic(&g, "ACME", "a client");
    g.add_relation(Relation::new(RelationId(0), "related_to", old, acme))
        .unwrap();
    let idx = HybridIndex::new(g.clone(), Arc::new(HashEmbedder::new(64)));
    idx.reindex_all();
    let mut r = req("yarn looped with needles");
    r.lexical_weight = 1.0;
    r.top_k = 6;
    let notes = |ids: Vec<ConceptId>| -> Vec<ConceptId> {
        ids.into_iter()
            .filter(|i| [old, mid, new, undated].contains(i))
            .collect()
    };
    // No client: the most recent first, the undated last.
    assert_eq!(notes(ranked_ids(&idx, &r)), vec![new, mid, old, undated]);
    // The client's own note first, however old; an unknown client changes nothing.
    r.client = Some("ACME".into());
    assert_eq!(notes(ranked_ids(&idx, &r)), vec![old, new, mid, undated]);
    r.client = Some("Nobody".into());
    assert_eq!(notes(ranked_ids(&idx, &r)), vec![new, mid, old, undated]);
    // A sheet the query names is far above the band: it stays first.
    r.client = Some("ACME".into());
    r.query = "Note B yarn looped with needles".into();
    assert_eq!(ranked_ids(&idx, &r)[0], mid);
}

/// `before` keeps what was known on a day: the older dated sheets only.
#[test]
fn before_keeps_only_the_sheets_dated_earlier() {
    let g = OntologyGraph::with_arc(ontology());
    let note = |name: &str, date: Option<&str>| {
        let mut c =
            Concept::new(ConceptId(0), "Topic", name).with_description("yarn looped with needles");
        if let Some(d) = date {
            c = c.with_property("date", PropertyValue::Text(d.into()));
        }
        g.upsert_concept(c).unwrap()
    };
    let old = note("Note A", Some("2016-01-01"));
    let mid = note("Note B", Some("2019-06-01"));
    let new = note("Note C", Some("2024-05-03"));
    let undated = note("Note D", None);
    let idx = HybridIndex::new(g.clone(), Arc::new(HashEmbedder::new(64)));
    idx.reindex_all();
    let mut r = req("yarn looped with needles");
    r.lexical_weight = 1.0;
    r.top_k = 6;
    assert_eq!(ranked_ids(&idx, &r).len(), 4);
    r.before = Some("2019-06-01".into());
    assert_eq!(
        ranked_ids(&idx, &r),
        vec![old],
        "strictly before, never the undated"
    );
    r.before = Some("2030-01-01".into());
    let all = ranked_ids(&idx, &r);
    assert!(all.contains(&new) && all.contains(&mid) && !all.contains(&undated));
    r.before = Some("2000-01-01".into());
    assert!(ranked_ids(&idx, &r).is_empty());
}
