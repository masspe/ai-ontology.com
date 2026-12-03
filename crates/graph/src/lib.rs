// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Ontology-structured graph database.
//!
//! Stores `Concept` nodes and typed `Relation` edges that conform to an
//! `Ontology` schema. The schema declares which concept types exist, which
//! relation types are permitted, and the (domain, range) constraints between
//! them. All mutating operations validate against the schema so the graph
//! cannot drift away from its ontology.

pub mod error;
pub mod graph;
pub mod id;
pub mod model;
pub mod schema;
pub mod traversal;

pub use error::{GraphError, GraphResult};
pub use graph::{BulkLoad, BulkLoadReport, ConceptKey, Loc, OntologyGraph, PayloadSource};
pub use id::{ActionId, ConceptId, IdWatermarks, RelationId, RuleId, MAX_CONCEPT_ID};
pub use model::{
    Action, ActionPatch, Concept, ConceptPatch, Property, PropertyValue, Relation, RelationPatch,
    Rule, RulePatch, ALIASES, CONFIDENCE, LANG, ORIGIN, ORIGIN_MODEL, RESERVED_PROPERTIES,
    SOURCE_FILE,
};
pub use schema::{
    is_valid_ns, ActionType, Cardinality, ConceptType, Ontology, RelationType, RuleType,
    DEFAULT_NS, MAX_NS_LEN,
};
pub use traversal::{Direction, Path, PathStep, Subgraph, TraversalSpec, Visibility};
