// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Modular data ingest / egress for the ontology graph.
//!
//! This crate exposes two trait-driven seams:
//!
//! * [`Source`] — produces a stream of [`Record`]s to import into the graph.
//! * [`Sink`]   — consumes records produced by export traversals.
//!
//! Built-in adapters: JSONL files, in-memory iterators, and a minimal
//! "subject / predicate / object" triple format. Users can plug in custom
//! sources (e.g. Kafka, S3) by implementing the trait.

pub mod abl;
pub mod charset;
pub mod connect;
pub mod csv;
pub mod df;
pub mod docs;
pub mod docx;
pub mod extract;
pub mod ingest;
pub mod jsonl;
pub mod lang;
pub mod mentions;
pub mod proposal;
pub mod record;
pub mod scan;
pub mod template;
pub mod text;
pub mod triples;
pub mod xlsx;
pub mod xref;

pub use abl::{
    scan_abl, scan_dir, strip_comments, AblFile, AblSource, JoinUse, ScannedDir, TableIndex,
};
pub use charset::{decode_to_utf8, looks_binary, DecodedText};
pub use connect::{
    ColumnInfo, ConnectError, Connector, CsvConnector, Mapping as RowMapping, MemoryConnector,
    Query as ConnectorQuery, RelationRule, ResultSet, RowSource, TableInfo,
};
pub use csv::CsvSource;
pub use df::{parse_df, parse_df_file, DfField, DfIndex, DfSource, DfTable};
pub use docs::{decode_entities, html_to_text, DocOptions, DocReport, DocSource};
pub use docx::{extract_docx_text, is_zip};
pub use extract::{
    chunk_text, extract_from_text, extract_from_text_chunked, fragment_relation_name,
    fragment_type_name, DEFAULT_CHUNK_CHARS, EXCERPT_CHARS, FRAGMENT_OF_PREFIX,
    MAX_FRAGMENTS_PER_DOCUMENT,
};
pub use ingest::{
    delete_concepts, export_graph, ingest_records, ingest_records_with, DeleteReport, ExportStats,
    IngestError, IngestOptions, IngestStats, Sink, Source, INGEST_BATCH_SIZE,
    PRUNE_GUARD_MIN_SHEETS,
};
pub use jsonl::{JsonlSink, JsonlSource};
pub use lang::{detect_language, LangTag};
pub use mentions::{mention_weight, MentionIndex, MentionReport, MentionSource};
pub use proposal::{
    ApplyDecision, ApplyOutcome, ApplyReport, ConflictInfo, ConflictKind, DecisionAction,
    OntologyProposal, ProposalAction, ProposalConcept, ProposalConceptType, ProposalRelation,
    ProposalRelationType, ProposalRule, ProposalSource,
};
pub use record::{Record, RecordPayload};
pub use template::{
    builtin_invoice_template, record_to_proposal, ExtractedArray, ExtractedField, ExtractedRecord,
    ExtractionTemplate, FieldType, TemplateField, TemplateMapping, TemplateUi,
};
pub use text::TextDocumentSource;
pub use triples::TripleSource;
pub use xlsx::{spreadsheet_to_text, XlsxSource};
pub use xref::{
    module_of, normalize_path, parse_dir, parse_xref, parse_xref_file, screen_code,
    xref_ontology_records, ParsedDir, ProgramKind, RunResolver, TableUse, XrefFile, XrefSource,
    XREF_NS,
};
