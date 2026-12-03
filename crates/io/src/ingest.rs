// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

use ahash::AHashSet;
use async_trait::async_trait;
use ontology_graph::{
    Concept, ConceptId, GraphError, Ontology, OntologyGraph, PropertyValue, Relation, RelationId,
    CONFIDENCE, ORIGIN, ORIGIN_MODEL,
};
use ontology_storage::{LogRecord, Store};
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;

use crate::record::Record;

/// Drains the entire graph through `sink` as a stream of `Ontology` ->
/// `Concept`(s) -> `Relation`(s) records. The output round-trips through
/// `ingest_records` to rebuild the same graph.
pub async fn export_graph<S: Sink + ?Sized>(
    graph: &Arc<OntologyGraph>,
    sink: &mut S,
) -> Result<ExportStats, IngestError> {
    let mut stats = ExportStats::default();
    sink.write(&Record::Ontology(graph.ontology())).await?;

    let concepts = graph.all_concepts();
    let ontology = graph.ontology();
    let mut relation_ids: std::collections::HashSet<ontology_graph::RelationId> =
        std::collections::HashSet::new();
    // Symmetric edges materialize an inverse on insert, so the graph holds
    // both directions. Re-ingest would materialize another inverse — emit
    // only the canonical direction.
    let mut seen_symmetric: std::collections::HashSet<(
        String,
        ontology_graph::ConceptId,
        ontology_graph::ConceptId,
    )> = std::collections::HashSet::new();
    for c in &concepts {
        sink.write(&Record::Concept(c.clone())).await?;
        stats.concepts += 1;
    }
    for c in &concepts {
        for r in graph.outgoing(c.id) {
            if !relation_ids.insert(r.id) {
                continue;
            }
            let symmetric = ontology
                .relation_types
                .get(&r.relation_type)
                .map(|rt| rt.symmetric)
                .unwrap_or(false);
            if symmetric {
                let (a, b) = if r.source <= r.target {
                    (r.source, r.target)
                } else {
                    (r.target, r.source)
                };
                if !seen_symmetric.insert((r.relation_type.clone(), a, b)) {
                    continue;
                }
            }
            sink.write(&Record::Relation(r)).await?;
            stats.relations += 1;
        }
    }
    for rule in graph.all_rules() {
        sink.write(&Record::Rule(rule)).await?;
        stats.rules += 1;
    }
    for action in graph.all_actions() {
        sink.write(&Record::Action(action)).await?;
        stats.actions += 1;
    }
    sink.finish().await?;
    Ok(stats)
}

#[derive(Debug, Default, Clone)]
pub struct ExportStats {
    pub concepts: u64,
    pub relations: u64,
    pub rules: u64,
    pub actions: u64,
}

#[derive(Debug, Error)]
pub enum IngestError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("graph: {0}")]
    Graph(#[from] ontology_graph::GraphError),
    #[error("store: {0}")]
    Store(#[from] ontology_storage::StoreError),
    #[error("source error: {0}")]
    Source(String),
    #[error("unknown concept name `{name}` of type `{concept_type}`")]
    UnknownNamed { concept_type: String, name: String },
    #[error(
        "prune refused: {stale} of {total} `{concept_type}` sheets were not re-emitted — \
         more than the allowed share; the import may use other identities (another root?); \
         raise the share to force"
    )]
    PruneRefused {
        concept_type: String,
        stale: usize,
        total: usize,
    },
}

/// A pull-based async record source. Returns `Ok(None)` to signal end of stream.
#[async_trait]
pub trait Source: Send + Sync {
    async fn next(&mut self) -> Result<Option<Record>, IngestError>;
}

/// A push-based async record sink.
#[async_trait]
pub trait Sink: Send + Sync {
    async fn write(&mut self, record: &Record) -> Result<(), IngestError>;
    async fn finish(&mut self) -> Result<(), IngestError> {
        Ok(())
    }
}

/// Maximum number of consecutive concepts journaled under a single
/// durability barrier (`Store::append_batch`). A 10 000-row CSV costs ~40
/// syncs instead of 10 000 (`STORAGE.md` §7.2).
pub const INGEST_BATCH_SIZE: usize = 256;

/// Drains `source` into the graph, optionally journaling every applied
/// record to `store`. Maintains a name -> id mapping so `NamedRelation`
/// records can be resolved without imposing an ordering requirement on
/// the source — concepts can come before or after the relations that
/// reference them, as long as both arrive within the same call.
///
/// # Write-ahead ordering (`STORAGE.md` R8)
///
/// Every instance record is validated (`prepare_*`), **then** journaled,
/// **then** applied to the in-memory graph. If the store rejects a write the
/// graph is left exactly as it was, so memory never runs ahead of disk.
///
/// # Batching
///
/// Runs of consecutive `Concept` records are journaled in batches of
/// [`INGEST_BATCH_SIZE`] under one durability barrier. A concept is only
/// admitted to a batch if it is valid against the graph *and* against the
/// concepts already waiting in the batch (duplicate or disjoint names), so
/// replaying a durable prefix of a batch can never fail. Any other record
/// kind flushes the batch first, because it may depend on those concepts.
///
/// # Schema records
///
/// Type declarations (`ConceptTypeDecl`, …) are applied to the in-memory
/// ontology as they arrive but journaled as **one** `Ontology` record, just
/// before the first instance that could depend on them (and at the end).
/// This replaces the previous one-snapshot-per-declaration behaviour that
/// made the ontology ~95 % of a typical log. A declaration that changes
/// nothing (every text document re-declares its own type; a re-ingested
/// file repeats its `@concept_type` lines) is a no-op: it neither settles
/// the pending batch nor marks the schema dirty, so N documents of one type
/// cost one schema record and keep batching. The trade-off is explicit: a
/// store failure at that flush leaves schema *types* (never instances) in
/// memory that are not on disk; the ingest is aborted with the error.
pub async fn ingest_records<S: Source + ?Sized>(
    source: &mut S,
    graph: &Arc<OntologyGraph>,
    store: Option<&dyn Store>,
) -> Result<IngestStats, IngestError> {
    ingest_records_with(source, graph, store, IngestOptions::default()).await
}

/// How an ingest treats what is already in the graph.
#[derive(Debug, Clone, Copy)]
pub struct IngestOptions {
    /// A concept whose `(type, name)` exists is updated in place (same id,
    /// new description and properties); a `NamedRelation` whose endpoints
    /// and type exist has its weight and properties refreshed. Identical
    /// records journal nothing. Off, a duplicate name is an error — the
    /// right answer for a CSV loaded twice by mistake, the wrong one for
    /// a re-import after a recompile.
    pub upsert: bool,
    /// After the run (implies `upsert`): of the concept types the source
    /// declared, delete the sheets it did not re-emit; of the relation
    /// types it declared, delete the links leaving a re-emitted sheet that
    /// it did not re-emit. One rule — a re-emitted sheet's links are
    /// exactly what the source said — so a recompile that dropped a table
    /// access drops the link, and a program whose file disappeared goes
    /// with its links. Sheets the source still emits (a `missing` run
    /// target, say) stay without a special case.
    pub prune: bool,
    /// Upsert merges instead of replacing: the staged sheet keeps the
    /// properties it does not name and the description it leaves empty.
    /// For several sources writing one sheet — the cross-reference and
    /// the schema dump both describe a table — so neither erases the
    /// other's part. A property a source stopped emitting then lingers;
    /// the sources here always re-emit their full set.
    pub merge_properties: bool,
    /// Prune refuses to delete more than this share of a type's sheets
    /// (`PruneRefused`): a re-import under other identities (another
    /// `--xref-root`) would otherwise wipe and recreate everything. Types
    /// with fewer than [`PRUNE_GUARD_MIN_SHEETS`] sheets are not guarded:
    /// one of three modules going is a change, not a mismatch. A refused
    /// prune leaves the upserts that preceded it: nothing is deleted.
    pub prune_max_fraction: f32,
    /// Concept and relation types this import declares but shares with
    /// another source, so it never prunes them: the cross-reference and
    /// the schema dump both declare `Table` and `Field`, and a field no
    /// program touches is the dump's to keep. Names of either kind.
    pub prune_keep: &'static [&'static str],
    /// The layer the records belong to, stamped as `origin` on every sheet
    /// and link that has none; a fact origin replaces a model's guess.
    pub origin: Option<&'static str>,
}

/// Below this many sheets a type is too small for a share to mean
/// anything; the prune guard does not apply.
pub const PRUNE_GUARD_MIN_SHEETS: usize = 20;

impl IngestOptions {
    /// The software readers (cross-references, schema dump, sources,
    /// documents) are idempotent by construction: a recompile is a
    /// re-import that upserts and merges. With `prune` what the files no
    /// longer say is deleted too, at most a quarter of the sheets unless
    /// `prune_all`. A cross-reference prune keeps what the schema dump
    /// owns: the tables and fields no program touches.
    pub fn software(prune: bool, prune_all: bool, from_xref: bool) -> Self {
        Self {
            upsert: true,
            prune,
            merge_properties: true,
            prune_max_fraction: if prune_all { 1.0 } else { 0.25 },
            prune_keep: if from_xref {
                &[
                    "Database",
                    "Table",
                    "Field",
                    "has_field",
                    "in_database",
                    "fires_on",
                ]
            } else {
                &[]
            },
            origin: None,
        }
    }

    /// The same options, the records stamped with `origin`.
    pub fn with_origin(mut self, origin: &'static str) -> Self {
        self.origin = Some(origin);
        self
    }
}

/// `origin` on a sheet's or link's properties: set when absent; a fact
/// origin replaces a model's guess and drops its confidence.
fn stamp_origin(props: &mut ahash::AHashMap<String, PropertyValue>, origin: &'static str) {
    let guessed = matches!(props.get(ORIGIN), Some(PropertyValue::Text(t)) if t == ORIGIN_MODEL);
    if guessed && origin != ORIGIN_MODEL {
        props.remove(CONFIDENCE);
    }
    if guessed || !props.contains_key(ORIGIN) {
        props.insert(ORIGIN.into(), PropertyValue::Text(origin.into()));
    }
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            upsert: false,
            prune: false,
            merge_properties: false,
            prune_max_fraction: 0.25,
            prune_keep: &[],
            origin: None,
        }
    }
}

/// [`ingest_records`] with options.
pub async fn ingest_records_with<S: Source + ?Sized>(
    source: &mut S,
    graph: &Arc<OntologyGraph>,
    store: Option<&dyn Store>,
    opts: IngestOptions,
) -> Result<IngestStats, IngestError> {
    let opts = IngestOptions {
        upsert: opts.upsert || opts.prune,
        ..opts
    };
    let mut ing = Ingester::new(graph, store, opts);
    let outcome = ing.run(source).await;
    if outcome.is_err() {
        // Whatever failed, the live ontology must not keep type declarations
        // the store never saw (R8 for the schema): a later record of such a
        // type would be accepted by the graph, journaled, and refused on
        // replay because its type is not on disk.
        ing.rollback_schema();
    }
    outcome.map(|()| ing.stats)
}

/// Streaming state of one `ingest_records` call: the concept batch waiting
/// for its durability barrier, and whether schema changes await journaling.
struct Ingester<'a> {
    graph: &'a Arc<OntologyGraph>,
    store: Option<&'a dyn Store>,
    stats: IngestStats,
    /// Concepts already validated and id-allocated (`prepare_concept`), not
    /// yet journaled nor applied.
    pending: Vec<Concept>,
    /// `(concept_type, lowercase name)` → id for every pending concept, so
    /// intra-batch duplicates are caught before anything hits the disk.
    pending_names: HashMap<(String, String), ConceptId>,
    /// Relations validated and id-allocated (`prepare_relation`), not yet
    /// journaled nor applied. A run of relations costs one barrier per
    /// `INGEST_BATCH_SIZE`, like a run of concepts (`STORAGE.md` §7.2).
    pending_relations: Vec<Relation>,
    /// Existing relations with a new weight or properties (upsert), not
    /// yet journaled nor applied; batched like the additions.
    pending_updates: Vec<Relation>,
    /// How many of `pending` are upserts of existing sheets (counted as
    /// `updated`, not as added concepts).
    pending_updated: u64,
    /// `(limits_out, limits_in, symmetric)` per relation type, memoised
    /// until the schema changes.
    type_limits: HashMap<String, (bool, bool, bool)>,
    /// Prune bookkeeping: the types the source declared, the sheets and
    /// links it emitted (edge types interned).
    declared_types: BTreeSet<String>,
    declared_relation_types: BTreeSet<String>,
    seen_concepts: AHashSet<ConceptId>,
    seen_edges: AHashSet<(ConceptId, ConceptId, u32)>,
    edge_type_idx: HashMap<String, u32>,
    opts: IngestOptions,
    /// The in-memory ontology has type declarations not yet journaled.
    schema_dirty: bool,
    /// The ontology as it was before the first un-journaled declaration;
    /// restored if the ingest fails before the schema is flushed.
    schema_baseline: Option<Ontology>,
}

impl<'a> Ingester<'a> {
    fn new(
        graph: &'a Arc<OntologyGraph>,
        store: Option<&'a dyn Store>,
        opts: IngestOptions,
    ) -> Self {
        Self {
            graph,
            store,
            stats: IngestStats::default(),
            pending: Vec::new(),
            pending_names: HashMap::new(),
            pending_relations: Vec::new(),
            pending_updates: Vec::new(),
            pending_updated: 0,
            type_limits: HashMap::new(),
            declared_types: BTreeSet::new(),
            declared_relation_types: BTreeSet::new(),
            seen_concepts: AHashSet::new(),
            seen_edges: AHashSet::new(),
            edge_type_idx: HashMap::new(),
            opts,
            schema_dirty: false,
            schema_baseline: None,
        }
    }

    /// Drain the source, then the deferred records, flushing at the end.
    async fn run<S: Source + ?Sized>(&mut self, source: &mut S) -> Result<(), IngestError> {
        // Buffer NamedRelations (and other dependent records) whose
        // prerequisites haven't shown up yet.
        let mut deferred: Vec<Record> = Vec::new();
        while let Some(rec) = source.next().await? {
            if !self.apply(&rec).await? {
                deferred.push(rec);
            }
        }
        self.flush().await?;
        // Retry deferred records once both endpoints should now exist.
        for rec in deferred {
            if !self.apply(&rec).await? {
                if let Some(err) = self.unresolved_error(&rec) {
                    return Err(err);
                }
                // A type declaration whose prerequisites never came (a
                // `@relation_type` naming an undeclared type, …) is dropped:
                // the extractor is lenient by contract, and no instance can
                // depend on a type that was never registered.
            }
        }
        self.flush().await?;
        if self.opts.prune {
            self.prune().await?;
        }
        Ok(())
    }

    /// Prune bookkeeping: a link the source emitted.
    fn note_edge(&mut self, s: ConceptId, t: ConceptId, relation_type: &str) {
        if !self.opts.prune {
            return;
        }
        let next = self.edge_type_idx.len() as u32;
        let idx = *self
            .edge_type_idx
            .entry(relation_type.to_string())
            .or_insert(next);
        self.seen_edges.insert((s, t, idx));
    }

    /// Delete what the source no longer says (see [`IngestOptions::prune`]):
    /// the cascade is journaled before the graph changes, concepts first.
    async fn prune(&mut self) -> Result<(), IngestError> {
        let mut stale_concepts: Vec<ConceptId> = Vec::new();
        for ty in &self.declared_types {
            let all = self.graph.concepts_of_type(ty, false);
            let stale: Vec<ConceptId> = all
                .iter()
                .filter(|c| !self.seen_concepts.contains(&c.id))
                .map(|c| c.id)
                .collect();
            if all.len() >= PRUNE_GUARD_MIN_SHEETS
                && stale.len() as f32 > self.opts.prune_max_fraction * all.len() as f32
            {
                return Err(IngestError::PruneRefused {
                    concept_type: ty.clone(),
                    stale: stale.len(),
                    total: all.len(),
                });
            }
            stale_concepts.extend(stale);
        }
        let report = delete_concepts(self.graph, self.store, &stale_concepts).await?;
        self.stats.pruned_concepts += report.deleted as u64;
        self.stats.pruned_relations += report.relations as u64;

        // Links of the declared types leaving a re-emitted sheet that were
        // not re-emitted. A symmetric link counts in either orientation,
        // and goes with its materialised inverse.
        let types: Vec<String> = self.declared_relation_types.iter().cloned().collect();
        let seen: Vec<ConceptId> = self.seen_concepts.iter().copied().collect();
        let mut stale: Vec<(RelationId, String)> = Vec::new();
        let mut stale_ids: AHashSet<RelationId> = AHashSet::new();
        for s in seen {
            for rel in self.graph.outgoing_typed(s, &types) {
                let (_, _, symmetric) = self.type_limits(&rel.relation_type);
                let emitted = self
                    .edge_type_idx
                    .get(&rel.relation_type)
                    .is_some_and(|&idx| {
                        self.seen_edges.contains(&(s, rel.target, idx))
                            || (symmetric && self.seen_edges.contains(&(rel.target, s, idx)))
                    });
                if emitted {
                    continue;
                }
                if stale_ids.insert(rel.id) {
                    stale.push((rel.id, rel.relation_type.clone()));
                }
                if symmetric {
                    if let Some(inv) =
                        self.graph
                            .relation_between(rel.target, s, &rel.relation_type)
                    {
                        if stale_ids.insert(inv) {
                            stale.push((inv, rel.relation_type.clone()));
                        }
                    }
                }
            }
        }
        if stale.is_empty() {
            return Ok(());
        }
        if let Some(store) = self.store {
            let records: Vec<LogRecord> = stale
                .iter()
                .map(|(id, ty)| LogRecord::delete_relation(*id, ty.clone()))
                .collect();
            store.append_batch(&records).await?;
        }
        for (id, _) in stale {
            self.graph.remove_relation(id)?;
            self.stats.pruned_relations += 1;
        }
        Ok(())
    }

    /// The error for an *instance* record that still cannot be applied after
    /// the retry pass. Instances are never dropped silently: the stats would
    /// otherwise claim less than the source contained without saying so.
    /// `None` for dependent type declarations, which are dropped.
    fn unresolved_error(&self, rec: &Record) -> Option<IngestError> {
        match rec {
            Record::NamedRelation {
                source_type,
                source_name,
                target_type,
                target_name,
                ..
            } => {
                // Name the endpoint that is actually missing.
                let (concept_type, name) =
                    if self.graph.find_by_name(source_type, source_name).is_none() {
                        (source_type, source_name)
                    } else {
                        (target_type, target_name)
                    };
                Some(IngestError::UnknownNamed {
                    concept_type: concept_type.clone(),
                    name: name.clone(),
                })
            }
            Record::Rule(rule) => {
                let missing = rule
                    .applies_to
                    .iter()
                    .find(|cid| self.graph.get_concept(**cid).is_err());
                Some(match missing {
                    Some(cid) => GraphError::UnknownConcept(*cid).into(),
                    None => GraphError::UnknownRelationType(rule.rule_type.clone()).into(),
                })
            }
            Record::Action(action) => {
                let missing = std::iter::once(action.subject)
                    .chain(action.object)
                    .find(|cid| self.graph.get_concept(*cid).is_err());
                Some(match missing {
                    Some(cid) => GraphError::UnknownConcept(cid).into(),
                    None => GraphError::UnknownRelationType(action.action_type.clone()).into(),
                })
            }
            _ => None,
        }
    }

    /// Remember the schema before the first un-journaled declaration.
    fn begin_schema_change(&mut self) {
        self.type_limits.clear();
        if self.schema_baseline.is_none() {
            self.schema_baseline = Some(self.graph.ontology());
        }
    }

    /// `(limits_out, limits_in, symmetric)` of a relation type.
    fn type_limits(&mut self, relation_type: &str) -> (bool, bool, bool) {
        if let Some(l) = self.type_limits.get(relation_type) {
            return *l;
        }
        let l = self.graph.with_ontology(|o| {
            o.relation_types
                .get(relation_type)
                .map_or((false, false, false), |rt| {
                    let (out, inn) = rt.limits();
                    (out, inn, rt.symmetric)
                })
        });
        self.type_limits.insert(relation_type.to_string(), l);
        l
    }

    /// Put the live ontology back to what it was before the declarations
    /// that were never journaled. No instance of those types can exist:
    /// instances are only applied after the schema is flushed.
    fn rollback_schema(&mut self) {
        if !self.schema_dirty {
            return;
        }
        if let Some(baseline) = self.schema_baseline.take() {
            // Restoring a previously valid schema cannot be refused: no
            // instance of the withdrawn types exists yet.
            let _ = self.graph.extend_ontology(|o| {
                *o = baseline;
                Ok(())
            });
        }
        self.schema_dirty = false;
    }

    /// Journal the ontology if type declarations are waiting. Must precede
    /// any instance record that may reference the new types.
    async fn flush_schema(&mut self) -> Result<(), IngestError> {
        if !self.schema_dirty {
            return Ok(());
        }
        if let Some(s) = self.store {
            s.append(&LogRecord::ontology(self.graph.ontology()))
                .await?;
        }
        self.schema_dirty = false;
        self.schema_baseline = None;
        Ok(())
    }

    /// Settle the concept batch if there is one (schema first, as always).
    /// A no-op when nothing is pending, so a run of type declarations does
    /// not journal the ontology once per declaration.
    async fn settle_pending(&mut self) -> Result<(), IngestError> {
        if self.pending.is_empty()
            && self.pending_relations.is_empty()
            && self.pending_updates.is_empty()
        {
            return Ok(());
        }
        self.flush().await
    }

    /// Durability barrier: journal pending schema, concepts and relations,
    /// then apply them to the graph. On store failure nothing is applied
    /// and the batch is dropped (its ids stay burnt — harmless).
    async fn flush(&mut self) -> Result<(), IngestError> {
        self.settle_concepts().await?;
        self.flush_relations().await?;
        self.flush_updates().await
    }

    /// Journal the relation updates under one barrier, then apply them.
    async fn flush_updates(&mut self) -> Result<(), IngestError> {
        if self.pending_updates.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending_updates);
        if let Some(s) = self.store {
            let records: Vec<LogRecord> = batch
                .iter()
                .cloned()
                .map(LogRecord::update_relation)
                .collect();
            s.append_batch(&records).await?;
        }
        for r in batch {
            self.graph.apply_relation_update(r)?;
            self.stats.updated += 1;
        }
        Ok(())
    }

    /// Journal pending schema and concepts, then apply the concepts. The
    /// relation batch is left alone: relations only need their endpoints
    /// applied, and settling them here would cost a barrier per relation.
    async fn settle_concepts(&mut self) -> Result<(), IngestError> {
        self.flush_schema().await?;
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        let updated = std::mem::take(&mut self.pending_updated);
        self.pending_names.clear();
        if let Some(s) = self.store {
            let records: Vec<LogRecord> = batch.iter().cloned().map(LogRecord::concept).collect();
            s.append_batch(&records).await?;
        }
        self.stats.concepts += batch.len() as u64 - updated;
        for c in batch {
            // Cannot fail semantically: prepare_concept + the pending checks
            // already rejected everything apply would.
            self.graph.apply_prepared_concept(c)?;
        }
        Ok(())
    }

    /// Journal the relation batch under one barrier, then apply it.
    async fn flush_relations(&mut self) -> Result<(), IngestError> {
        if self.pending_relations.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending_relations);
        if let Some(s) = self.store {
            let records: Vec<LogRecord> = batch.iter().cloned().map(LogRecord::relation).collect();
            s.append_batch(&records).await?;
        }
        for r in batch {
            self.graph.apply_prepared_relation(r)?;
            self.stats.relations += 1;
        }
        Ok(())
    }

    /// Journal one non-concept instance record, after the barrier.
    async fn journal(&mut self, record: LogRecord) -> Result<(), IngestError> {
        self.flush().await?;
        if let Some(s) = self.store {
            s.append(&record).await?;
        }
        Ok(())
    }

    /// Reject a concept that collides with one already waiting in the batch
    /// — the graph cannot see those yet, so `prepare_concept` alone would
    /// let the second one through and the *apply* would fail after the
    /// records are durable.
    fn check_pending_conflicts(&self, c: &Concept) -> Result<(), IngestError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let lname = c.name.to_lowercase();
        if let Some(existing) = self
            .pending_names
            .get(&(c.concept_type.clone(), lname.clone()))
        {
            if c.id.0 == 0 || *existing != c.id {
                return Err(
                    GraphError::DuplicateConcept(c.name.clone(), c.concept_type.clone()).into(),
                );
            }
        }
        let disjoint: Vec<String> = self.graph.with_ontology(|o| {
            o.concept_types
                .get(&c.concept_type)
                .map(|ct| ct.disjoint_with.clone())
                .unwrap_or_default()
        });
        for other in disjoint {
            if self
                .pending_names
                .contains_key(&(other.clone(), lname.clone()))
            {
                return Err(GraphError::DisjointTypeViolation {
                    type_a: c.concept_type.clone(),
                    type_b: other,
                }
                .into());
            }
        }
        Ok(())
    }

    async fn stage_concept(&mut self, mut c: Concept) -> Result<(), IngestError> {
        // Journal order is arrival order: a concept after a run of relations
        // settles them first, so an interleaved source costs no more barriers
        // than before relations were batched.
        self.flush_relations().await?;
        self.flush_updates().await?;
        // Upsert: the sheet with this name, if there is one, is the one
        // being staged.
        let existing = (self.opts.upsert && c.id.0 == 0)
            .then(|| self.graph.find_by_name(&c.concept_type, &c.name))
            .flatten();
        // An id that is already pending (the same entity twice in one batch:
        // a rename mid-export, a source naming a sheet twice) is settled
        // first, so the comparison below sees the latest version and the
        // last record wins.
        if let Some(id) = existing.or((c.id.0 != 0).then_some(c.id)) {
            if self.pending.iter().any(|p| p.id == id) {
                self.flush().await?;
            }
        }
        if let Some(id) = existing {
            if let Ok(prev) = self.graph.get_concept(id) {
                if self.opts.merge_properties {
                    let mut merged = prev.properties.clone();
                    merged.extend(std::mem::take(&mut c.properties));
                    c.properties = merged;
                    if c.description.is_empty() {
                        c.description = prev.description.clone();
                    }
                }
                if let Some(o) = self.opts.origin {
                    stamp_origin(&mut c.properties, o);
                }
                // The sheet already there, unchanged: nothing to journal.
                if prev.name == c.name
                    && prev.description == c.description
                    && prev.properties == c.properties
                {
                    self.stats.unchanged += 1;
                    if self.opts.prune {
                        self.seen_concepts.insert(id);
                    }
                    return Ok(());
                }
            }
            // An explicit id is an upsert for `prepare_concept`.
            tracing::debug!(
                concept_type = %c.concept_type,
                name = %c.name,
                "upsert: concept changed"
            );
            c.id = id;
            self.stats.updated += 1;
            self.pending_updated += 1;
        }
        if let Some(o) = self.opts.origin {
            stamp_origin(&mut c.properties, o);
        }
        self.check_pending_conflicts(&c)?;
        self.graph.prepare_concept(&mut c)?;
        if self.opts.prune {
            self.seen_concepts.insert(c.id);
        }
        self.pending_names
            .insert((c.concept_type.clone(), c.name.to_lowercase()), c.id);
        self.pending.push(c);
        if self.pending.len() >= INGEST_BATCH_SIZE {
            self.flush().await?;
        }
        Ok(())
    }

    async fn add_relation(&mut self, mut rel: Relation) -> Result<(), IngestError> {
        // Endpoints must be applied, so settle the concepts before validating.
        self.settle_concepts().await?;
        // An explicit id already pending (the same line twice; a hand-written
        // id colliding with one just allocated) is settled first, so
        // `prepare_relation` sees it and reassigns.
        if rel.id.0 != 0 && self.pending_relations.iter().any(|p| p.id == rel.id) {
            self.flush_relations().await?;
        }
        // Cardinality and `functional` are counted against applied edges. A
        // pending sibling on the limited side would slip through — for a
        // symmetric type, through its not-yet-materialised inverse — so the
        // batch is settled first; only then, so a run of `ManyToOne` edges
        // from distinct sources still costs one barrier per batch.
        let (limits_out, limits_in, symmetric) = self.type_limits(&rel.relation_type);
        let pending_sibling = (limits_out || limits_in)
            && self.pending_relations.iter().any(|p| {
                p.relation_type == rel.relation_type
                    && ((limits_out
                        && (p.source == rel.source || (symmetric && p.target == rel.source)))
                        || (limits_in
                            && (p.target == rel.target || (symmetric && p.source == rel.target))))
            });
        if pending_sibling {
            self.flush_relations().await?;
        }
        self.graph.prepare_relation(&mut rel)?;
        self.pending_relations.push(rel);
        if self.pending_relations.len() >= INGEST_BATCH_SIZE {
            self.flush_relations().await?;
        }
        Ok(())
    }

    /// Upsert: refresh the edge `s -[relation_type]-> t` if it exists —
    /// applied, or still pending in this batch — and say so; `false` when
    /// there is none and it must be added. For a symmetric type either
    /// orientation is the same edge. The last record wins.
    async fn upsert_relation(
        &mut self,
        s: ConceptId,
        t: ConceptId,
        relation_type: &str,
        weight: f32,
        properties: &ahash::AHashMap<String, PropertyValue>,
    ) -> Result<bool, IngestError> {
        let (_, _, symmetric) = self.type_limits(relation_type);
        let same = |r: &Relation| {
            r.relation_type == relation_type
                && ((r.source == s && r.target == t)
                    || (symmetric && r.source == t && r.target == s))
        };
        for pending in [&mut self.pending_relations, &mut self.pending_updates] {
            if let Some(p) = pending.iter_mut().find(|p| same(p)) {
                p.weight = weight;
                p.properties = properties.clone();
                return Ok(true);
            }
        }
        let found = self
            .graph
            .relation_between(s, t, relation_type)
            .or_else(|| {
                symmetric
                    .then(|| self.graph.relation_between(t, s, relation_type))
                    .flatten()
            });
        let Some(rid) = found else {
            return Ok(false);
        };
        let prev = self.graph.get_relation(rid)?;
        if prev.weight == weight && prev.properties == *properties {
            self.stats.unchanged += 1;
            return Ok(true);
        }
        tracing::debug!(
            relation_type,
            source = s.0,
            target = t.0,
            old_weight = prev.weight,
            new_weight = weight,
            "upsert: relation changed"
        );
        let mut updated = prev;
        updated.weight = weight;
        updated.properties = properties.clone();
        self.pending_updates.push(updated);
        if self.pending_updates.len() >= INGEST_BATCH_SIZE {
            self.flush_updates().await?;
        }
        Ok(true)
    }

    /// Returns `Ok(false)` when the record must be retried later.
    async fn apply(&mut self, rec: &Record) -> Result<bool, IngestError> {
        match rec {
            Record::Ontology(o) => {
                // Full schema replacement: validated, then durable, then
                // live. A schema the graph would refuse (it orphans instances,
                // `STORAGE.md` §10.10) must never reach the disk, or the next
                // replay fails on it.
                self.flush().await?;
                self.graph.check_ontology(o)?;
                if let Some(s) = self.store {
                    s.append(&LogRecord::ontology(o.clone())).await?;
                }
                self.graph.extend_ontology(|target| {
                    *target = o.clone();
                    Ok(())
                })?;
                self.type_limits.clear();
                self.schema_dirty = false;
                self.schema_baseline = None;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::Concept(c) => {
                self.stage_concept(c.clone()).await?;
                Ok(true)
            }
            Record::Relation(r) => {
                self.note_edge(r.source, r.target, &r.relation_type);
                let mut r = r.clone();
                if let Some(o) = self.opts.origin {
                    stamp_origin(&mut r.properties, o);
                }
                self.add_relation(r).await?;
                Ok(true)
            }
            Record::NamedRelation {
                relation_type,
                source_type,
                source_name,
                target_type,
                target_name,
                weight,
                properties,
            } => {
                let mut src = self.graph.find_by_name(source_type, source_name);
                let mut tgt = self.graph.find_by_name(target_type, target_name);
                if (src.is_none() || tgt.is_none()) && !self.pending.is_empty() {
                    // The endpoints may be sitting in the batch.
                    self.settle_concepts().await?;
                    src = self.graph.find_by_name(source_type, source_name);
                    tgt = self.graph.find_by_name(target_type, target_name);
                }
                match (src, tgt) {
                    (Some(s), Some(t)) => {
                        self.note_edge(s, t, relation_type);
                        let mut properties = properties.clone();
                        if let Some(o) = self.opts.origin {
                            stamp_origin(&mut properties, o);
                        }
                        let properties = &properties;
                        if self.opts.upsert
                            && self
                                .upsert_relation(s, t, relation_type, *weight, properties)
                                .await?
                        {
                            return Ok(true);
                        }
                        let mut rel =
                            Relation::new(Default::default(), relation_type.clone(), s, t);
                        rel.weight = *weight;
                        rel.properties = properties.clone();
                        self.add_relation(rel).await?;
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            }
            Record::ConceptTypeDecl(ct) => {
                if self.opts.prune && !self.opts.prune_keep.contains(&ct.name.as_str()) {
                    self.declared_types.insert(ct.name.clone());
                }
                // A declaration identical to the registered type (after the
                // merge below) changes nothing: no barrier, no schema record.
                let unchanged = self.graph.with_ontology(|o| {
                    o.concept_types.get(&ct.name) == Some(&o.merged_concept_type(ct.clone()))
                });
                if unchanged {
                    return Ok(true);
                }
                // Pending concepts were validated against the current schema;
                // settle them before it changes. The schema itself is only
                // journaled once, before the first instance that needs it.
                self.settle_pending().await?;
                self.begin_schema_change();
                // Refresh, never overwrite: a bare declaration keeps the
                // type's domain, parent and properties.
                self.graph.extend_ontology(|o| {
                    o.merge_concept_type(ct.clone());
                    Ok(())
                })?;
                self.schema_dirty = true;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::FragmentTypeDecl { document_type } => {
                // Needs the document type to exist (its domain is inherited);
                // deferred otherwise, like a relation type declaration.
                if !self
                    .graph
                    .with_ontology(|o| o.concept_types.contains_key(document_type))
                {
                    return Ok(false);
                }
                let ftype = crate::extract::fragment_type_name(document_type);
                let rel = crate::extract::fragment_relation_name(document_type);
                // Already declared (every chunked document of this type
                // repeats the declaration): nothing to journal.
                let present = self.graph.with_ontology(|o| {
                    o.concept_types.contains_key(&ftype) && o.relation_types.contains_key(&rel)
                });
                if present {
                    return Ok(true);
                }
                self.settle_pending().await?;
                self.begin_schema_change();
                let doc = document_type.clone();
                self.graph.extend_ontology(|o| {
                    let ns = o.ns_of_type(&doc).to_string();
                    if !o.concept_types.contains_key(&ftype) {
                        o.add_concept_type(ontology_graph::ConceptType {
                            name: ftype.clone(),
                            description: format!("fragment of a {doc} document"),
                            ns: Some(ns),
                            ..Default::default()
                        });
                    }
                    if !o.relation_types.contains_key(&rel) {
                        o.add_relation_type(ontology_graph::RelationType {
                            name: rel.clone(),
                            domain: ftype.clone(),
                            range: doc.clone(),
                            cardinality: ontology_graph::Cardinality::ManyToOne,
                            symmetric: false,
                            description: "a fragment belongs to exactly one document".into(),
                            ..Default::default()
                        })?;
                    }
                    Ok(())
                })?;
                self.schema_dirty = true;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::RelationTypeDecl(rt) => {
                if self.opts.prune && !self.opts.prune_keep.contains(&rt.name.as_str()) {
                    self.declared_relation_types.insert(rt.name.clone());
                }
                // Deferred if domain/range aren't known yet — let the retry pass
                // see the concept types first.
                let known = self.graph.with_ontology(|o| {
                    o.concept_types.contains_key(&rt.domain)
                        && o.concept_types.contains_key(&rt.range)
                });
                if !known {
                    return Ok(false);
                }
                if self
                    .graph
                    .with_ontology(|o| o.relation_types.get(&rt.name) == Some(rt))
                {
                    return Ok(true);
                }
                self.settle_pending().await?;
                self.begin_schema_change();
                self.graph
                    .extend_ontology(|o| o.add_relation_type(rt.clone()))?;
                self.schema_dirty = true;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::RuleTypeDecl(rule) => {
                let known = self.graph.with_ontology(|o| {
                    rule.applies_to
                        .iter()
                        .all(|t| o.concept_types.contains_key(t))
                });
                if !known {
                    return Ok(false);
                }
                if self
                    .graph
                    .with_ontology(|o| o.rule_type(&rule.name) == Some(rule))
                {
                    return Ok(true);
                }
                self.settle_pending().await?;
                self.begin_schema_change();
                self.graph
                    .extend_ontology(|o| o.add_rule_type(rule.clone()))?;
                self.schema_dirty = true;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::ActionTypeDecl(action) => {
                let known = self.graph.with_ontology(|o| {
                    o.concept_types.contains_key(&action.subject)
                        && action
                            .object
                            .as_ref()
                            .map(|t| o.concept_types.contains_key(t))
                            .unwrap_or(true)
                });
                if !known {
                    return Ok(false);
                }
                if self
                    .graph
                    .with_ontology(|o| o.action_type(&action.name) == Some(action))
                {
                    return Ok(true);
                }
                self.settle_pending().await?;
                self.begin_schema_change();
                self.graph
                    .extend_ontology(|o| o.add_action_type(action.clone()))?;
                self.schema_dirty = true;
                self.stats.ontology_updates += 1;
                Ok(true)
            }
            Record::Rule(rule) => {
                // Need the rule_type and all referenced concepts to exist —
                // including any still in the batch.
                self.flush().await?;
                let ready = self
                    .graph
                    .with_ontology(|o| o.rule_type(&rule.rule_type).is_some())
                    && rule
                        .applies_to
                        .iter()
                        .all(|cid| self.graph.get_concept(*cid).is_ok());
                if !ready {
                    return Ok(false);
                }
                let mut r = rule.clone();
                self.graph.prepare_rule(&mut r)?;
                self.journal(LogRecord::rule(r.clone())).await?;
                self.graph.apply_prepared_rule(r)?;
                self.stats.rules += 1;
                Ok(true)
            }
            Record::Action(action) => {
                self.flush().await?;
                let ready = self
                    .graph
                    .with_ontology(|o| o.action_type(&action.action_type).is_some())
                    && self.graph.get_concept(action.subject).is_ok()
                    && action
                        .object
                        .map(|cid| self.graph.get_concept(cid).is_ok())
                        .unwrap_or(true);
                if !ready {
                    return Ok(false);
                }
                let mut a = action.clone();
                self.graph.prepare_action(&mut a)?;
                self.journal(LogRecord::action(a.clone())).await?;
                self.graph.apply_prepared_action(a)?;
                self.stats.actions += 1;
                Ok(true)
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct IngestStats {
    pub concepts: u64,
    pub relations: u64,
    pub ontology_updates: u64,
    pub rules: u64,
    pub actions: u64,
    /// Upsert: sheets and links that existed and changed. `concepts` and
    /// `relations` count additions only.
    pub updated: u64,
    /// Upsert: records identical to what the graph had, journaled nowhere.
    pub unchanged: u64,
    /// Prune: sheets deleted because the source did not re-emit them.
    pub pruned_concepts: u64,
    /// Prune: links deleted (with the sheets' cascade, or on their own).
    pub pruned_relations: u64,
}

/// What [`delete_concepts`] removed.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeleteReport {
    pub deleted: usize,
    pub relations: usize,
}

/// Delete concepts and every relation incident to them: the cascade is
/// journaled under one barrier before anything leaves the graph (R8).
/// Unknown ids are skipped.
pub async fn delete_concepts(
    graph: &OntologyGraph,
    store: Option<&dyn Store>,
    ids: &[ConceptId],
) -> Result<DeleteReport, IngestError> {
    let mut records = Vec::new();
    let mut seen_relations = std::collections::HashSet::new();
    let mut targets = Vec::new();
    for &cid in ids {
        let Ok(concept) = graph.get_concept(cid) else {
            continue;
        };
        records.push(LogRecord::delete_concept(cid, concept.concept_type));
        for rid in graph.incident_relation_ids(cid)? {
            if seen_relations.insert(rid) {
                let relation_type = graph.get_relation(rid)?.relation_type;
                records.push(LogRecord::delete_relation(rid, relation_type));
            }
        }
        targets.push(cid);
    }
    if let Some(s) = store {
        if !records.is_empty() {
            s.append_batch(&records).await?;
        }
    }
    for cid in &targets {
        graph.remove_concept(*cid)?;
    }
    Ok(DeleteReport {
        deleted: targets.len(),
        relations: seen_relations.len(),
    })
}
