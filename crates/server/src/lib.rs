// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! HTTP front-end for the ontology + RAG stack.
//!
//! Exposes a small JSON API that mirrors the CLI:
//!
//! | Method | Path        | Body / Returns                                      |
//! |--------|-------------|------------------------------------------------------|
//! | GET    | `/healthz`  | `"ok"`                                                |
//! | GET    | `/readyz`   | `"ready"`; 503 while `serve` replays the store        |
//! | GET    | `/stats`    | counts of concepts, relations, types                  |
//! | POST   | `/concepts` | `Concept` JSON, returns the assigned `ConceptId`      |
//! | POST   | `/relations`| `Relation` JSON, returns the assigned `RelationId`    |
//! | DELETE | `/concepts/:id` | removes the concept and cascades                  |
//! | POST   | `/retrieve` | `RetrievalRequest`, returns ranked seeds + subgraph   |
//! | POST   | `/ask`      | `RetrievalRequest`, returns the full `RagAnswer`      |
//!
//! The router is constructed via [`build_router`] so callers can mount it
//! into a larger axum app or test it with `tower::ServiceExt`.

pub mod audit;
pub mod auth;
pub mod imports;
mod ingest_review;
pub mod jobs;
pub mod mcp;
pub mod oidc;
mod openapi;
pub mod quality;
pub mod secrets;
pub mod sources;
pub mod vectors;
pub mod writeback;

use axum::{
    extract::{Multipart, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post},
    Json, Router,
};
use futures::stream::StreamExt;
use ontology_graph::{
    Action, ActionId, ActionPatch, Concept, ConceptId, ConceptKey, ConceptPatch, Ontology,
    OntologyGraph, Path as GraphPath, Relation, RelationId, RelationPatch, Rule, RuleId, RulePatch,
    Subgraph, TraversalSpec, Visibility,
};
use ontology_index::{HybridIndex, RetrievalRequest, ScoredConcept};
use ontology_io::{
    export_graph, ingest_records_with, CsvSource, IngestOptions, IngestStats, JsonlSink,
    JsonlSource, TextDocumentSource, TripleSource, XlsxSource,
};

/// An uploaded file's records: a document the person handed over.
fn from_document() -> IngestOptions {
    IngestOptions {
        origin: Some("document"),
        ..Default::default()
    }
}
use ontology_rag::{
    infomaniak_base_url, v1_api_url, AnthropicModel, GeneratedRule, LanguageModel, LlmError,
    LlmRequest, LlmResponse, LlmStream, OntologyGenError, OpenAiModel, RagAnswer, RagPipeline,
    RagStreamEvent,
};
use ontology_storage::{LogRecord, Store};
use parking_lot::{Mutex as PlMutex, RwLock as PlRwLock};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc as StdArc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tower_http::cors::{Any, CorsLayer};
use tracing::warn;

/// Shared application state passed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub graph: Arc<OntologyGraph>,
    pub index: Arc<HybridIndex>,
    pub store: Arc<dyn Store>,
    pub pipeline: Arc<RagPipeline>,
    /// In-memory registry of files uploaded through `/upload`. Tracks
    /// metadata only — the raw bytes are streamed into the ingester and
    /// discarded. Resets on server restart.
    pub files: Arc<PlRwLock<FileRegistry>>,
    /// User-saved retrieval queries. In-memory; resets on restart.
    pub queries: Arc<PlRwLock<SavedQueryStore>>,
    /// Mutable user-facing settings (retrieval defaults, UI prefs).
    pub settings: Arc<PlRwLock<Settings>>,
    /// Ring buffer of recent `Stats` samples for sparklines & deltas.
    pub history: Arc<PlRwLock<StatsHistory>>,
    /// User-submitted feedback (bug reports, suggestions, …). In-memory only.
    pub feedbacks: Arc<PlRwLock<FeedbackStore>>,
    /// Server bind time — used by `/settings` for "uptime" display.
    pub started_at: SystemTime,
    /// Optional path to a JSON file used to persist `settings` across
    /// restarts. When `None`, settings remain in-memory only.
    pub settings_path: Option<PathBuf>,
    /// Serializes every graph-mutating request. The write-ahead sequence
    /// `prepare_* → store.append → apply_prepared_*` (`STORAGE.md` R8) is
    /// only sound if no other writer slips in between the validation and
    /// the apply; the store is single-writer by design (H17), so one
    /// process-wide async mutex is the natural fit. Readers never take it.
    pub writer: Arc<tokio::sync::Mutex<()>>,
    /// The startup memory decision (`ontology_storage::LoadPlan`) when the
    /// process was started with a persistent store; exposed by `/stats` and
    /// `/metrics` so an operator sees which domains are (not) in memory.
    pub memory_plan: Arc<PlRwLock<Option<ontology_storage::LoadPlan>>>,
    /// Where `POST /backup` copies the store (`serve --backup-dir`). The
    /// destination is the operator's, never the caller's: `None` refuses.
    pub backup_dir: Option<PathBuf>,
    /// Folders the web app may import a software's code from; none by
    /// default, so the server reads no file for a request.
    pub import_roots: Vec<PathBuf>,
    /// The `--data` folder: the embedding caches live under it
    /// (`embeddings/<model>.bin`). `None` in memory.
    pub data_dir: Option<PathBuf>,
    /// Hidden sheets per clearance set, per generation.
    pub visibility: Arc<VisibilityCache>,
    /// Background jobs (syncs, re-indexes): `jobs::Jobs::open` in
    /// `ontology serve`, in memory otherwise.
    pub jobs: Arc<jobs::Jobs>,
    /// The data sources and their mappings (`sources::SourceStore::open`
    /// in `ontology serve`, in memory otherwise).
    pub sources: Arc<sources::SourceStore>,
}

impl AppState {
    /// Construct a new application state with default-initialised in-memory
    /// stores for files, saved queries, settings and stats history.
    pub fn new(
        graph: Arc<OntologyGraph>,
        index: Arc<HybridIndex>,
        store: Arc<dyn Store>,
        pipeline: Arc<RagPipeline>,
    ) -> Self {
        Self {
            graph,
            index,
            store,
            pipeline,
            files: Arc::new(PlRwLock::new(FileRegistry::default())),
            queries: Arc::new(PlRwLock::new(SavedQueryStore::default())),
            settings: Arc::new(PlRwLock::new(Settings::default())),
            history: Arc::new(PlRwLock::new(StatsHistory::default())),
            feedbacks: Arc::new(PlRwLock::new(FeedbackStore::default())),
            started_at: SystemTime::now(),
            settings_path: None,
            writer: Arc::new(tokio::sync::Mutex::new(())),
            memory_plan: Arc::new(PlRwLock::new(None)),
            backup_dir: None,
            import_roots: Vec::new(),
            data_dir: None,
            visibility: Arc::new(VisibilityCache::default()),
            jobs: Arc::new(jobs::Jobs::in_memory()),
            sources: Arc::new(sources::SourceStore::in_memory()),
        }
    }

    /// Assemble the state so the pipeline can see the live settings store.
    ///
    /// `build_pipeline` receives the very handle the `/settings` handlers
    /// write to, which is what lets a [`SettingsRoutedModel`] inside the
    /// pipeline pick up an applied provider change with no restart. The
    /// settings file, when given, is loaded *before* `build_pipeline` runs, so
    /// the first request already uses the persisted provider.
    ///
    /// Prefer this over `new().with_settings_path(..)` whenever the pipeline
    /// needs the settings: it makes the only correct ordering the only
    /// available one.
    pub fn assemble(
        graph: Arc<OntologyGraph>,
        index: Arc<HybridIndex>,
        store: Arc<dyn Store>,
        settings_path: Option<PathBuf>,
        build_pipeline: impl FnOnce(Arc<PlRwLock<Settings>>) -> Arc<RagPipeline>,
    ) -> Self {
        let settings = Arc::new(PlRwLock::new(Settings::default()));
        if let Some(path) = settings_path.as_deref() {
            load_settings_into(&settings, path);
        }
        let pipeline = build_pipeline(settings.clone());
        let mut state = Self::new(graph, index, store, pipeline);
        state.settings = settings;
        state.settings_path = settings_path;
        state
    }

    /// Configure a JSON file to persist `settings` across restarts. If the
    /// file exists, its contents are loaded into the in-memory store; the
    /// path is then remembered so subsequent `PATCH /settings` calls write
    /// back to it. Failures are logged and swallowed — persistence is
    /// best-effort.
    pub fn with_settings_path(mut self, path: PathBuf) -> Self {
        load_settings_into(&self.settings, &path);
        self.settings_path = Some(path);
        self
    }

    /// Record the startup memory decision for `/stats` and `/metrics`.
    pub fn with_memory_plan(self, plan: Option<ontology_storage::LoadPlan>) -> Self {
        *self.memory_plan.write() = plan;
        self
    }
}

/// Read and migrate a settings file, or `None` when nothing usable is there.
///
/// A missing, unreadable or unparseable file is logged and swallowed: a bad
/// settings file must never stop the server (or a CLI command) from starting.
fn load_settings(path: &std::path::Path) -> Option<Settings> {
    match std::fs::read_to_string(path) {
        Ok(raw) => match parse_settings(path, &raw) {
            Ok(mut loaded) => {
                loaded.migrate();
                tracing::info!(path = %path.display(), "settings loaded");
                Some(loaded)
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    path = %path.display(),
                    "failed to parse settings file; using defaults"
                );
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(path = %path.display(), "no settings file yet; using defaults");
            None
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                path = %path.display(),
                "failed to read settings file; using defaults"
            );
            None
        }
    }
}

/// Parse a settings file, opening its sealed secrets with the master key
/// of `path` (see [`secrets`]). A secret the key does not open is cleared
/// and logged, never a reason to refuse the file.
fn parse_settings(path: &std::path::Path, raw: &str) -> Result<Settings, String> {
    let mut v: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let key = secrets::MasterKey::for_settings(path).map_err(|e| format!("master key: {e}"))?;
    let failed = secrets::open_fields(&mut v, &key, &is_secret_field);
    if failed > 0 {
        tracing::warn!(
            failed,
            path = %path.display(),
            "secrets sealed with another master key were cleared; enter them again"
        );
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

fn load_settings_into(settings: &Arc<PlRwLock<Settings>>, path: &std::path::Path) {
    if let Some(loaded) = load_settings(path) {
        *settings.write() = loaded;
    }
}

/// Persist the given settings to disk as JSON, secrets included — with no
/// environment variables left in the picture, this file *is* the credential
/// store. `Settings` serializes completely and redaction happens only at
/// the HTTP boundary ([`settings_view`]), so a secret field added later can
/// no longer be silently dropped on restart; every secret field is sealed
/// with the master key of `path` ([`secrets`]), so the file alone reveals
/// none of them.
///
/// On Unix the file is created with mode 0600. An already-existing file keeps
/// its current mode, and Windows ACLs are not touched — the file inherits the
/// data directory, so keep that directory out of shared locations.
fn persist_settings(path: &std::path::Path, s: &Settings) -> std::io::Result<()> {
    persist_settings_with(path, s, &secrets::MasterKey::for_settings(path)?)
}

fn persist_settings_with(
    path: &std::path::Path,
    s: &Settings,
    key: &secrets::MasterKey,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut v = serde_json::to_value(s).map_err(std::io::Error::other)?;
    secrets::seal_fields(&mut v, key, &is_secret_field);
    let json = serde_json::to_string_pretty(&v).map_err(std::io::Error::other)?;
    write_private(path, json.as_bytes())
}

/// Re-seal the settings of `settings_path` with a fresh master key and
/// replace the key file; returns the key file. Refused while
/// `ONTOLOGY_MASTER_KEY` is set (rotate the variable's value instead).
// shortcut: not atomic — a crash between the two writes leaves the secrets
// sealed with a key that is gone (they are cleared on load, re-enter
// them); back the data directory up first. Upgrade: write the new key to
// a sibling file first and rename it over the old one last.
pub fn rotate_master_key(settings_path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    if std::env::var_os(secrets::ENV_VAR).is_some() {
        return Err(std::io::Error::other(format!(
            "{} is set: unset it (or change its value and re-enter the secrets)",
            secrets::ENV_VAR
        )));
    }
    let current = load_settings(settings_path).unwrap_or_default();
    let file = secrets::MasterKey::file_for(settings_path);
    let key = secrets::MasterKey::generate();
    if file.exists() {
        std::fs::remove_file(&file)?;
    }
    key.write(&file)?;
    persist_settings_with(settings_path, &current, &key)?;
    Ok(file)
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// Field-name suffixes that mark a value as secret.
///
/// Redaction is pattern-based on purpose: a secret added to [`Settings`]
/// later is masked at the HTTP boundary without anyone having to remember to
/// update a list. Note that `max_tokens` and the `*_api_key_hint` fields do
/// not match — they are meant to reach the client.
const SECRET_FIELD_SUFFIXES: [&str; 4] = ["_api_key", "_secret", "_token", "password"];

pub(crate) fn is_secret_field(name: &str) -> bool {
    SECRET_FIELD_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// Recursively drop secret-looking fields from a JSON tree.
fn redact_secrets(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            map.retain(|k, _| !is_secret_field(k));
            for (_, child) in map.iter_mut() {
                redact_secrets(child);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_secrets(item);
            }
        }
        _ => {}
    }
}

/// [`Settings`] as the API returns them: the whole struct minus every secret
/// field. Raw keys never leave the process; the UI works off the
/// `*_api_key_hint` previews instead.
fn settings_view(s: &Settings) -> serde_json::Value {
    let mut v = serde_json::to_value(s).unwrap_or(serde_json::Value::Null);
    redact_secrets(&mut v);
    v
}

// ---------------------------------------------------------------------------
// New in-memory state types (files / queries / settings / history)
// ---------------------------------------------------------------------------

/// A record of an uploaded file. Persisted in memory only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub kind: String,
    pub status: String,
    pub uploaded_at: u64,
    pub concepts: u64,
    pub relations: u64,
    pub ontology_updates: u64,
    #[serde(default)]
    pub concept_type: Option<String>,
}

#[derive(Debug, Default)]
pub struct FileRegistry {
    next_id: u64,
    records: Vec<FileRecord>,
}

impl FileRegistry {
    fn insert(&mut self, mut rec: FileRecord) -> FileRecord {
        self.next_id += 1;
        rec.id = self.next_id;
        self.records.push(rec.clone());
        rec
    }
    fn list(&self) -> Vec<FileRecord> {
        let mut v = self.records.clone();
        v.sort_by_key(|a| std::cmp::Reverse(a.uploaded_at));
        v
    }
    fn get(&self, id: u64) -> Option<FileRecord> {
        self.records.iter().find(|r| r.id == id).cloned()
    }
    fn remove(&mut self, id: u64) -> bool {
        let len = self.records.len();
        self.records.retain(|r| r.id != id);
        self.records.len() != len
    }
}

/// A saved retrieval query (prompt + retrieval parameters).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedQuery {
    pub id: u64,
    pub name: String,
    pub query: String,
    #[serde(default = "default_query_top_k")]
    pub top_k: usize,
    #[serde(default = "default_query_lex_w")]
    pub lexical_weight: f32,
    #[serde(default)]
    pub concept_types: Vec<String>,
    #[serde(default = "default_query_depth")]
    pub expansion_depth: u32,
    pub created_at: u64,
    #[serde(default)]
    pub last_run_at: Option<u64>,
}

fn default_query_top_k() -> usize {
    8
}
fn default_query_lex_w() -> f32 {
    0.5
}
fn default_query_depth() -> u32 {
    2
}

/// Mutable fields a client may patch onto a saved query. All optional —
/// missing fields are left untouched.
#[derive(Debug, Default, Deserialize)]
pub struct SavedQueryPatch {
    pub name: Option<String>,
    pub query: Option<String>,
    pub top_k: Option<usize>,
    pub lexical_weight: Option<f32>,
    pub concept_types: Option<Vec<String>>,
    pub expansion_depth: Option<u32>,
}

#[derive(Debug, Default)]
pub struct SavedQueryStore {
    next_id: u64,
    records: Vec<SavedQuery>,
}

impl SavedQueryStore {
    fn insert(&mut self, mut q: SavedQuery) -> SavedQuery {
        self.next_id += 1;
        q.id = self.next_id;
        self.records.push(q.clone());
        q
    }
    fn list(&self) -> Vec<SavedQuery> {
        let mut v = self.records.clone();
        v.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        v
    }
    fn get(&self, id: u64) -> Option<SavedQuery> {
        self.records.iter().find(|q| q.id == id).cloned()
    }
    fn update(&mut self, id: u64, patch: SavedQueryPatch) -> Option<SavedQuery> {
        let rec = self.records.iter_mut().find(|q| q.id == id)?;
        if let Some(v) = patch.name {
            rec.name = v;
        }
        if let Some(v) = patch.query {
            rec.query = v;
        }
        if let Some(v) = patch.top_k {
            rec.top_k = v;
        }
        if let Some(v) = patch.lexical_weight {
            rec.lexical_weight = v;
        }
        if let Some(v) = patch.concept_types {
            rec.concept_types = v;
        }
        if let Some(v) = patch.expansion_depth {
            rec.expansion_depth = v;
        }
        Some(rec.clone())
    }
    fn touch_run(&mut self, id: u64) {
        if let Some(rec) = self.records.iter_mut().find(|q| q.id == id) {
            rec.last_run_at = Some(now_ts());
        }
    }
    fn remove(&mut self, id: u64) -> bool {
        let len = self.records.len();
        self.records.retain(|q| q.id != id);
        self.records.len() != len
    }
}

/// User-facing settings, patchable at runtime and persisted to disk.
///
/// `#[serde(default)]` on every settings struct is load-bearing: it makes a
/// file written by an older build (missing fields added since) deserialize
/// instead of being rejected wholesale, which would drop the user back to
/// defaults and wipe their stored credentials on upgrade.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub retrieval: RetrievalDefaults,
    /// The AI layer's switch (plan K): off, answers rest on facts only.
    pub ai: AiSettings,
    pub ui: UiPrefs,
    pub llm: LlmSettings,
    pub ocr: OcrSettings,
    pub signin: oidc::SigninSettings,
}

/// OCR engine configuration. The Google Cloud Vision API key is write-only
/// over the wire; `google_api_key_hint` exposes a masked preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrSettings {
    /// `"tesseract" | "google_vision"`.
    pub provider: String,
    /// If true, fall back to the other engine when the primary returns
    /// fewer than `min_text_threshold` characters or fails.
    pub auto_fallback: bool,
    /// Minimum number of OCR characters below which the fallback engine is
    /// triggered.
    pub min_text_threshold: u32,
    /// Tesseract language pack expression, e.g. `"fra+deu+eng"`.
    pub tesseract_languages: String,

    /// Serialized so the credential survives a restart; stripped from HTTP
    /// responses by [`settings_view`].
    pub google_api_key: String,
    pub google_api_key_hint: String,
}

impl Default for OcrSettings {
    fn default() -> Self {
        Self {
            provider: "tesseract".into(),
            auto_fallback: true,
            min_text_threshold: 50,
            tesseract_languages: "fra+deu+eng".into(),
            google_api_key: String::new(),
            google_api_key_hint: String::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct OcrSettingsPatch {
    pub provider: Option<String>,
    pub auto_fallback: Option<bool>,
    pub min_text_threshold: Option<u32>,
    pub tesseract_languages: Option<String>,
    pub google_api_key: Option<String>,
}

/// LLM provider configuration — the single source of truth for provider
/// credentials, entered through `PATCH /settings` and persisted to disk. No
/// environment variable feeds these fields.
///
/// Keys are write-only over the wire: they serialize (so they survive a
/// restart) but [`settings_view`] strips them from every HTTP response. The
/// matching `*_api_key_hint` exposes the first 3 + last 4 chars so the UI can
/// show "sk-...1XAA" without round-tripping the secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmSettings {
    /// `"default" | "openai" | "anthropic" | "infomaniak"`.
    pub active_provider: String,

    pub openai_api_key: String,
    pub openai_api_key_hint: String,
    pub openai_base_url: String,
    pub openai_model: String,

    pub anthropic_api_key: String,
    pub anthropic_api_key_hint: String,
    pub anthropic_base_url: String,
    pub anthropic_model: String,

    pub infomaniak_api_key: String,
    pub infomaniak_api_key_hint: String,
    /// Storage domains (`ns`) whose sheets must not leave the premises: a
    /// question whose context holds one is answered by
    /// `on_premises_provider` only.
    pub on_premises_domains: Vec<String>,
    /// The provider (`openai`, `anthropic`, `infomaniak`) whose endpoint
    /// is on the premises (a local server behind an OpenAI-compatible
    /// URL); empty: such questions are refused.
    pub on_premises_provider: String,
    /// AI Tools product id, from `GET https://api.infomaniak.com/1/ai`. The
    /// OpenAI-compatible base URL is derived from it, so this is the only
    /// Infomaniak-specific value a user supplies beyond the token.
    pub infomaniak_product_id: String,
    /// Advanced override for the derived base URL. Empty means "derive from
    /// `infomaniak_product_id`", which is what a normal setup wants.
    pub infomaniak_base_url: String,
    pub infomaniak_model: String,

    pub temperature: f32,
    pub max_tokens: u32,

    /// Provider of the retrieval embeddings: `"none"` (the built-in hashing
    /// embedder), `"openai"`, `"infomaniak"` — its key and base URL above
    /// are reused. Applied at the next start, with a full reindex.
    pub embedding_provider: String,
    pub embedding_model: String,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            active_provider: "default".into(),
            openai_api_key: String::new(),
            openai_api_key_hint: String::new(),
            openai_base_url: String::new(),
            openai_model: "gpt-4o".into(),
            anthropic_api_key: String::new(),
            anthropic_api_key_hint: String::new(),
            anthropic_base_url: String::new(),
            anthropic_model: "claude-sonnet-4-6".into(),
            infomaniak_api_key: String::new(),
            infomaniak_api_key_hint: String::new(),
            on_premises_domains: Vec::new(),
            on_premises_provider: String::new(),
            infomaniak_product_id: String::new(),
            infomaniak_base_url: String::new(),
            infomaniak_model: String::new(),
            temperature: 0.3,
            max_tokens: 1000,
            embedding_provider: "none".into(),
            embedding_model: String::new(),
        }
    }
}

impl LlmSettings {
    /// Recompute the masked hints from the live keys. Run after loading a
    /// settings file so a hand-edited key still reads as "configured" in the
    /// UI instead of showing a stale or blank hint.
    fn refresh_key_hints(&mut self) {
        self.openai_api_key_hint = key_hint(&self.openai_api_key);
        self.anthropic_api_key_hint = key_hint(&self.anthropic_api_key);
        self.infomaniak_api_key_hint = key_hint(&self.infomaniak_api_key);
    }
}

impl OcrSettings {
    fn refresh_key_hints(&mut self) {
        self.google_api_key_hint = key_hint(&self.google_api_key);
    }
}

impl Settings {
    /// Bring a settings file written by an older build up to date.
    ///
    /// Builds before Infomaniak became product-scoped stored
    /// `infomaniak_base_url = "https://api.infomaniak.com/1/ai"`. That URL
    /// cannot serve chat completions — the real root is
    /// `/2/ai/{product_id}/openai/v1` — and, being an explicit override, it
    /// would keep shadowing the derived URL forever. Clearing it hands
    /// control back to `infomaniak_product_id`. Only that exact value is
    /// touched: anything a user typed themselves is left alone.
    pub fn migrate(&mut self) {
        const DEAD_INFOMANIAK_BASE: &str = "https://api.infomaniak.com/1/ai";
        let base = self.llm.infomaniak_base_url.trim().trim_end_matches('/');
        if base == DEAD_INFOMANIAK_BASE {
            tracing::info!(
                "clearing obsolete infomaniak_base_url; it is now derived from the product id"
            );
            self.llm.infomaniak_base_url.clear();
        }
        self.llm.refresh_key_hints();
        self.ocr.refresh_key_hints();
        self.signin.refresh_hints();
    }

    /// Read a settings file, falling back to defaults when it is absent or
    /// unusable — the same tolerance the server applies at startup, so a CLI
    /// command and the server always agree on what the stored config is.
    pub fn load_or_default(path: &std::path::Path) -> Self {
        load_settings(path).unwrap_or_default()
    }
}

pub(crate) fn key_hint(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let prefix = k.chars().take(3).collect::<String>();
    let suffix: String = k
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{prefix}...{suffix}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RetrievalDefaults {
    pub top_k: usize,
    pub lexical_weight: f32,
    pub expansion_depth: u32,
}

/// « Utiliser les déductions de l'IA » — on by default; off, a model's
/// guesses (`origin=model`) leave every answer's context.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub use_inferences: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            use_inferences: true,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct AiSettingsPatch {
    pub use_inferences: Option<bool>,
}

impl Default for RetrievalDefaults {
    fn default() -> Self {
        Self {
            top_k: 8,
            lexical_weight: 0.5,
            expansion_depth: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub theme: String,
    pub graph_layout: String,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            graph_layout: "dagre".into(),
        }
    }
}

/// PATCH-style settings update. Every field is optional; missing fields are
/// preserved.
#[derive(Debug, Default, Deserialize)]
pub struct SettingsPatch {
    pub retrieval: Option<RetrievalDefaultsPatch>,
    pub ai: Option<AiSettingsPatch>,
    pub ui: Option<UiPrefsPatch>,
    pub llm: Option<LlmSettingsPatch>,
    pub ocr: Option<OcrSettingsPatch>,
    pub signin: Option<oidc::SigninPatch>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LlmSettingsPatch {
    pub active_provider: Option<String>,
    pub openai_api_key: Option<String>,
    pub openai_base_url: Option<String>,
    pub openai_model: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub anthropic_base_url: Option<String>,
    pub anthropic_model: Option<String>,
    pub infomaniak_api_key: Option<String>,
    pub on_premises_domains: Option<Vec<String>>,
    pub on_premises_provider: Option<String>,
    pub infomaniak_product_id: Option<String>,
    pub infomaniak_base_url: Option<String>,
    pub infomaniak_model: Option<String>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub embedding_provider: Option<String>,
    pub embedding_model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RetrievalDefaultsPatch {
    pub top_k: Option<usize>,
    pub lexical_weight: Option<f32>,
    pub expansion_depth: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
pub struct UiPrefsPatch {
    pub theme: Option<String>,
    pub graph_layout: Option<String>,
}

/// Bounded ring buffer of `Stats` samples — capacity ~7 days at 1h.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsSample {
    pub ts: u64,
    pub concepts: usize,
    pub relations: usize,
    pub concept_types: usize,
    pub relation_types: usize,
}

#[derive(Debug, Default)]
pub struct StatsHistory {
    samples: Vec<StatsSample>,
}

impl StatsHistory {
    const CAPACITY: usize = 200;
    /// Append a sample if the last one is older than 60s (or none yet).
    /// Keeps the buffer bounded and avoids spamming on every `/stats` call.
    fn record(&mut self, s: StatsSample) {
        if let Some(last) = self.samples.last() {
            if s.ts.saturating_sub(last.ts) < 60 {
                return;
            }
        }
        self.samples.push(s);
        let len = self.samples.len();
        if len > Self::CAPACITY {
            self.samples.drain(0..len - Self::CAPACITY);
        }
    }
    fn snapshot(&self) -> Vec<StatsSample> {
        self.samples.clone()
    }
    /// Percentage delta vs the oldest sample in the buffer. Used to power
    /// the "↑12% vs last run" pills on the dashboard.
    fn deltas_pct(&self, current: &StatsSample) -> StatsDeltas {
        let baseline = self.samples.first();
        let pct = |old: usize, new: usize| -> f32 {
            if old == 0 {
                if new == 0 {
                    0.0
                } else {
                    100.0
                }
            } else {
                ((new as f32 - old as f32) / old as f32) * 100.0
            }
        };
        match baseline {
            Some(b) => StatsDeltas {
                concepts_pct: pct(b.concepts, current.concepts),
                relations_pct: pct(b.relations, current.relations),
                concept_types_pct: pct(b.concept_types, current.concept_types),
                relation_types_pct: pct(b.relation_types, current.relation_types),
            },
            None => StatsDeltas::default(),
        }
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct StatsDeltas {
    pub concepts_pct: f32,
    pub relations_pct: f32,
    pub concept_types_pct: f32,
    pub relation_types_pct: f32,
}

// ---------------------------------------------------------------------------
// Feedback (in-memory store)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feedback {
    pub id: u64,
    pub created_at: u64,
    /// `"bug" | "error" | "evolution" | "improvement"`.
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Optional screenshot as a `data:image/png;base64,…` URL.
    #[serde(default)]
    pub screenshot: Option<String>,
    /// Browser-side console log dump (newest first), already truncated client-side.
    #[serde(default)]
    pub frontend_logs: String,
    /// Server-side log tail at submission time.
    #[serde(default)]
    pub backend_logs: String,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub reporter_email: Option<String>,
}

#[derive(Debug, Default)]
pub struct FeedbackStore {
    next_id: u64,
    records: Vec<Feedback>,
}

impl FeedbackStore {
    fn insert(&mut self, mut f: Feedback) -> Feedback {
        self.next_id += 1;
        f.id = self.next_id;
        f.created_at = now_ts();
        self.records.push(f.clone());
        f
    }
    fn list(&self) -> Vec<Feedback> {
        let mut v = self.records.clone();
        v.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        v
    }
    fn remove(&mut self, id: u64) -> bool {
        let len = self.records.len();
        self.records.retain(|f| f.id != id);
        self.records.len() != len
    }
}

// ---------------------------------------------------------------------------
// Recent-logs ring buffer (used by /logs/tail for feedback bundles)
// ---------------------------------------------------------------------------

const RECENT_LOGS_CAPACITY: usize = 500;
static RECENT_LOGS: PlMutex<VecDeque<String>> = PlMutex::new(VecDeque::new());

/// Append a one-line log entry to the recent-logs ring buffer. Called from
/// the access-log middleware so `/logs/tail` always has request history; can
/// also be called by external tracing layers.
pub fn push_recent_log(line: impl Into<String>) {
    let mut q = RECENT_LOGS.lock();
    if q.len() >= RECENT_LOGS_CAPACITY {
        q.pop_front();
    }
    q.push_back(line.into());
}

fn snapshot_recent_logs(limit: usize) -> Vec<String> {
    let q = RECENT_LOGS.lock();
    let n = q.len().min(limit);
    q.iter().skip(q.len() - n).cloned().collect()
}

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Tunables for the optional rate limiter / request-id middleware.
#[derive(Debug, Clone)]
pub struct RouterConfig {
    /// Static bearer token gate. Routes other than `/healthz` require
    /// `Authorization: Bearer <token>` when set. Kept for back-compat with
    /// machine-to-machine callers; for end users prefer [`Self::jwt`].
    pub bearer_token: Option<String>,
    /// JWT verification config. When set, requests must carry a valid
    /// `Authorization: Bearer <jwt>` signed with the same secret + issuer +
    /// audience as the companion `auth-server`. Validation is HS256 with
    /// `exp` enforced and ±60 s clock skew. If both `bearer_token` and `jwt`
    /// are set, either credential is accepted.
    pub jwt: Option<JwtAuth>,
    /// Per-IP request limit. `None` disables rate limiting.
    pub rate_limit: Option<RateLimit>,
    /// Audit log of the writes: every successful
    /// mutating request with its caller; read back by `GET /audit`.
    pub audit: Option<StdArc<audit::AuditLog>>,
    /// Built-in `/auth/*` (users file, sign-up policy); needs `jwt` to sign
    /// the tokens it issues.
    pub users: Option<auth::UserAuth>,
    /// Directory of the built web UI, served for every path no API route
    /// claims (`index.html` for the client-side routes).
    pub web_dir: Option<PathBuf>,
}

/// JWT verification parameters. Mirrors the Node `auth-server` defaults
/// (`iss=ai-ontology`, `aud=web`, HS256, `exp` required) so the same token
/// issued by the auth-server unlocks this Rust API.
#[derive(Debug, Clone)]
pub struct JwtAuth {
    /// HS256 shared secret. Must match `JWT_SECRET` of the auth-server.
    pub secret: Vec<u8>,
    /// Required `iss` claim, e.g. `"ai-ontology"`.
    pub issuer: Option<String>,
    /// Required `aud` claim, e.g. `"web"`.
    pub audience: Option<String>,
    /// Allowed clock skew when checking `exp` / `nbf` (default 60 s).
    pub leeway_secs: u64,
}

impl JwtAuth {
    /// Convenience constructor matching the auth-server defaults.
    pub fn from_secret(secret: impl Into<Vec<u8>>) -> Self {
        Self {
            secret: secret.into(),
            issuer: Some("ai-ontology".into()),
            audience: Some("web".into()),
            leeway_secs: 60,
        }
    }
}

/// Claims issued by the auth-server. We don't need every field — just the
/// ones we want to validate or surface to handlers via `AuthContext`.
#[derive(Debug, Clone, Deserialize)]
struct JwtClaims {
    sub: String,
    /// The session of a token the built-in login signed; a token signed
    /// elsewhere with the shared secret has none.
    #[serde(default)]
    sid: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// Authenticated principal attached to the request extensions when a JWT
/// (or static token) was accepted. Handlers can extract this with
/// `Extension<AuthContext>` to enforce per-user authorization.
#[derive(Debug, Clone)]
pub struct AuthContext {
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
    /// `true` when the caller authenticated with the static service token
    /// rather than a user JWT.
    pub service: bool,
    /// The sheet labels the caller may see; `None` sees everything
    /// (an administrator, the service token, an unscoped API key).
    pub clearances: Option<StdArc<Vec<String>>>,
    /// A read-only API key: every mutating request is refused.
    pub read_only: bool,
}

/// A valid security label or clearance: `[a-z0-9][a-z0-9_.-]{0,63}`.
pub fn valid_label(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-')
        })
}

/// The hidden sheets of every clearance set seen so far, per concept
/// generation (`PERFORMANCE.md` R5: invalidated by generation, no TTL).
/// A label change bumps the generation, so a stale set is never served.
#[derive(Default)]
pub struct VisibilityCache {
    entries: PlMutex<ahash::AHashMap<u64, (u64, HiddenSet)>>,
}

/// The ids a clearance set may not see.
type HiddenSet = StdArc<ahash::AHashSet<ConceptId>>;

impl VisibilityCache {
    /// The visibility of a reader with `clearances`.
    pub fn for_clearances(&self, graph: &OntologyGraph, clearances: &[String]) -> Visibility {
        use std::hash::{Hash, Hasher};
        let mut sorted: Vec<&String> = clearances.iter().collect();
        sorted.sort();
        sorted.dedup();
        let mut h = ahash::AHasher::default();
        sorted.hash(&mut h);
        let key = h.finish();
        let gen = graph.concepts_generation();
        let hidden = {
            let mut entries = self.entries.lock();
            match entries.get(&key) {
                Some((g, set)) if *g == gen => set.clone(),
                _ => {
                    let set: ahash::AHashSet<ConceptId> = graph
                        .labelled_concepts()
                        .into_iter()
                        .filter(|(_, labels)| !labels.iter().all(|l| sorted.contains(&l)))
                        .map(|(id, _)| id)
                        .collect();
                    let set = StdArc::new(set);
                    if entries.len() >= 256 {
                        entries.clear();
                    }
                    entries.insert(key, (gen, set.clone()));
                    set
                }
            }
        };
        // shortcut: a hash set of hidden ids, not a bitset — hidden sheets
        // are few; upgrade to a bitset when a tenant labels most of a
        // large store.
        Visibility::new(key, move |id| !hidden.contains(&id))
    }
}

/// The caller's visibility: `None` sees everything (no login configured,
/// an administrator, the service token, an API key).
pub(crate) fn visibility_for(s: &AppState, ctx: Option<&AuthContext>) -> Option<Visibility> {
    let clearances = ctx?.clearances.as_ref()?;
    Some(s.visibility.for_clearances(&s.graph, clearances))
}

/// A sheet the caller may not see does not exist for them: a 404, the
/// same answer as for an id that was never allocated.
pub(crate) fn ensure_visible(
    who: Option<&Visibility>,
    id: ConceptId,
    what: &str,
) -> Result<(), ApiError> {
    match who {
        Some(v) if !v.allows(id) => Err(ApiError::NotFound(format!("{what} {} not found", id.0))),
        _ => Ok(()),
    }
}

/// Labels a caller attaches must be valid and within their clearances:
/// nobody can hide a sheet from themselves, nor label beyond their reach.
fn ensure_labels_allowed(labels: &[String], ctx: Option<&AuthContext>) -> Result<(), ApiError> {
    if let Some(bad) = labels.iter().find(|l| !valid_label(l)) {
        return Err(ApiError::BadRequest(format!(
            "invalid label `{bad}`: lowercase letters, digits, `_ . -`, 64 at most"
        )));
    }
    if let Some(clearances) = ctx.and_then(|c| c.clearances.as_ref()) {
        if let Some(beyond) = labels.iter().find(|l| !clearances.contains(l)) {
            return Err(ApiError::Forbidden(format!(
                "label `{beyond}` is beyond your clearances"
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct RateLimit {
    /// Max requests allowed in `window`.
    pub max_requests: u32,
    /// Sliding window. Tokens refill linearly across this window.
    pub window: Duration,
}

impl RouterConfig {
    pub fn unprotected() -> Self {
        Self {
            bearer_token: None,
            jwt: None,
            rate_limit: None,
            users: None,
            web_dir: None,
            audit: None,
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    build_router_with_config(state, RouterConfig::unprotected())
}

/// Convenience for the common case: bearer token only, no rate limit.
pub fn build_router_with_auth(state: AppState, bearer_token: Option<String>) -> Router {
    build_router_with_config(
        state,
        RouterConfig {
            bearer_token,
            jwt: None,
            rate_limit: None,
            users: None,
            web_dir: None,
            audit: None,
        },
    )
}

/// Convenience for the typical SPA setup: validate JWTs issued by the
/// companion auth-server with the shared secret.
pub fn build_router_with_jwt(state: AppState, jwt: JwtAuth) -> Router {
    build_router_with_config(
        state,
        RouterConfig {
            bearer_token: None,
            jwt: Some(jwt),
            rate_limit: None,
            users: None,
            web_dir: None,
            audit: None,
        },
    )
}

/// Full-featured constructor. Adds (in this order, outer-to-inner):
/// 1. request-id insertion (always on),
/// 2. optional rate-limit by client IP,
/// 3. optional bearer-token / JWT check.
pub fn build_router_with_config(state: AppState, cfg: RouterConfig) -> Router {
    build_router_inner(state, cfg)
}

fn build_router_inner(state: AppState, cfg: RouterConfig) -> Router {
    // Read later by the header and CORS layers, after `state` has moved.
    let settings_handle = state.settings.clone();
    let settings_jobs = state.jobs.clone();
    let state_for_sources = state.clone();
    let RouterConfig {
        bearer_token,
        jwt,
        rate_limit,
        users,
        web_dir,
        audit,
    } = cfg;
    let mut healthz_router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/openapi.json", get(openapi::openapi_spec))
        .route("/docs", get(openapi::swagger_ui));

    // Built-in auth: the public half next to /healthz,
    // behind its own rate limit (credential guessing), the private half
    // inside the protected router below.
    let auth_state = match (&users, &jwt) {
        (Some(u), Some(j)) => Some(auth::AuthState {
            store: u.store.clone(),
            signer: StdArc::new(auth::Signer::new(j)),
            allow_signup: u.allow_signup,
            settings: state.settings.clone(),
            oidc: StdArc::new(oidc::Oidc::new(&j.secret)),
            audit: audit.clone(),
        }),
        (Some(_), None) => panic!("built-in auth needs a JWT secret to sign tokens"),
        _ => None,
    };
    if let Some(a) = &auth_state {
        let limiter = StdArc::new(RateLimiter::new(RateLimit {
            max_requests: 30,
            window: Duration::from_secs(60),
        }));
        let public = auth::public_routes(a.clone()).layer(middleware::from_fn(move |req, next| {
            let limiter = limiter.clone();
            async move { rate_limit_layer(req, next, limiter).await }
        }));
        healthz_router = healthz_router.merge(public);
    }

    let protected = Router::new()
        .route("/stats", get(stats))
        .route("/stats/history", get(stats_history))
        .route("/quality", get(quality::latest))
        .route("/quality/places", post(quality::places))
        .route("/mcp", post(mcp::handle))
        .route("/metrics", get(metrics))
        .route("/ontology", get(get_ontology).put(put_ontology))
        .route("/ontology/generate", post(generate_ontology_handler))
        .route("/concepts", get(list_concepts).post(create_concept))
        .route("/concepts/delete", post(delete_concepts))
        .route(
            "/concepts/:id",
            get(get_concept)
                .patch(update_concept)
                .delete(delete_concept),
        )
        .route("/relations", get(list_relations).post(create_relation))
        .route(
            "/relations/:id",
            get(get_relation_handler)
                .patch(update_relation_handler)
                .delete(delete_relation_handler),
        )
        .route("/rules", get(list_rules).post(create_rule))
        .route("/rules/generate", post(generate_rule_handler))
        .route(
            "/rules/:id",
            get(get_rule_handler)
                .patch(update_rule_handler)
                .delete(delete_rule_handler),
        )
        .route("/actions", get(list_actions).post(create_action))
        .route(
            "/actions/:id",
            get(get_action_handler)
                .patch(update_action_handler)
                .delete(delete_action_handler),
        )
        .route("/retrieve", post(retrieve))
        .route("/subgraph", post(subgraph_handler))
        .route("/ask", post(ask))
        .route("/ask/stream", post(ask_stream))
        .route("/path", post(path))
        .route("/compact", post(compact))
        .route("/backup", post(backup))
        .route("/reset", post(reset_all))
        .route(
            "/upload",
            post(upload).layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT_UPLOAD)),
        )
        .route(
            "/ingest/analyze",
            post(ingest_review::analyze)
                .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT_INGEST)),
        )
        .route(
            "/ingest/apply",
            post(ingest_review::apply)
                .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT_INGEST)),
        )
        .route("/export", get(export_handler))
        .route("/files", get(list_files))
        .route("/files/:id", get(get_file).delete(delete_file))
        .route("/queries", get(list_queries).post(create_query))
        .route(
            "/queries/:id",
            get(get_query).patch(update_query).delete(delete_query),
        )
        .route("/queries/:id/run", post(run_query))
        .route("/settings", get(get_settings).patch(patch_settings))
        .route("/settings/llm/test", post(test_llm_connection))
        .route(
            "/settings/llm/models",
            get(list_llm_models).post(list_llm_models_with_overrides),
        )
        .route(
            "/settings/llm/infomaniak/products",
            post(list_infomaniak_products),
        )
        .route("/settings/ocr/status", get(get_ocr_status))
        .route("/feedbacks", get(list_feedbacks).post(create_feedback))
        .route("/feedbacks/:id", delete(delete_feedback))
        .route("/logs/tail", get(logs_tail))
        .with_state(state);
    let protected = match &auth_state {
        Some(a) => protected.merge(auth::protected_routes(a.clone())),
        None => protected,
    };
    // The audit log: written inside the auth layer (the caller is known),
    // read by administrators (anyone, without the built-in login). The
    // route is always there and answers 400 without a log, like /backup.
    let reader = Router::new()
        .route("/audit", get(audit_tail))
        .with_state((audit.clone(), auth_state.as_ref().map(|a| a.store.clone())));
    let protected = protected.merge(reader);
    let protected = protected.merge(jobs::routes(settings_jobs.clone()));
    let protected = protected.merge(sources::routes(state_for_sources.clone()));
    let protected = protected.merge(imports::routes(state_for_sources.clone()));
    let protected = protected.merge(vectors::routes(state_for_sources.clone()));
    let protected = protected.merge(writeback::routes(state_for_sources.clone()));
    let protected = match &audit {
        Some(log) => {
            let log = log.clone();
            protected.layer(middleware::from_fn(move |req, next| {
                let log = log.clone();
                async move { audit::audit_layer(req, next, log).await }
            }))
        }
        None => protected,
    };

    let protected = if bearer_token.is_some() || jwt.is_some() {
        let static_token = bearer_token.map(StdArc::new);
        let jwt_cfg = jwt.map(|j| StdArc::new(BuiltJwt::new(j)));
        // With the built-in login on, a token must also name an account that
        // still exists: deleting a user revokes their tokens at once.
        let accounts = auth_state.as_ref().map(|a| a.store.clone());
        protected.layer(middleware::from_fn(move |req, next| {
            let static_token = static_token.clone();
            let jwt_cfg = jwt_cfg.clone();
            let accounts = accounts.clone();
            async move { require_auth(req, next, static_token, jwt_cfg, accounts).await }
        }))
    } else {
        protected
    };

    let mut app = healthz_router.merge(protected);

    // The web UI: files under `web_dir`, and `index.html`
    // for any other path so the client-side router owns it. API routes are
    // matched first; six UI pages share a path with a GET API route
    // (`/concepts`, `/files`, …), so a browser *navigation* to one of them
    // (a reload, a bookmark: `Accept: text/html`) is answered with
    // `index.html` before routing, while API clients (`application/json`,
    // `*/*`) reach the API as before.
    if let Some(dir) = web_dir {
        let index = tower_http::services::ServeFile::new(dir.join("index.html"));
        let index_for_nav = index.clone();
        app = app.layer(middleware::from_fn(
            move |req: Request<axum::body::Body>, next: Next| {
                let index = index_for_nav.clone();
                async move {
                    let path = req.uri().path();
                    let api_only = path.starts_with("/auth/")
                        || path == "/healthz"
                        || path == "/readyz"
                        || path == "/docs"
                        || path == "/openapi.json";
                    let wants_html = req
                        .headers()
                        .get(axum::http::header::ACCEPT)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|a| a.contains("text/html"));
                    if req.method() == axum::http::Method::GET && wants_html && !api_only {
                        let mut svc = index;
                        return tower::ServiceExt::oneshot(&mut svc, req)
                            .await
                            .map(|r| r.into_response())
                            .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response());
                    }
                    next.run(req).await
                }
            },
        ));
        // `fallback`, not `not_found_service`: a client-side route must get
        // `index.html` with a 200, the browser then renders it.
        app = app.fallback_service(tower_http::services::ServeDir::new(dir).fallback(index));
    }

    if let Some(rl) = rate_limit {
        let limiter = StdArc::new(RateLimiter::new(rl));
        app = app.layer(middleware::from_fn(move |req, next| {
            let limiter = limiter.clone();
            async move { rate_limit_layer(req, next, limiter).await }
        }));
    }

    // Route layers above set larger limits; everything else is capped here.
    app = app.layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT_DEFAULT));

    // Outermost — every response gets an X-Request-Id and every span gets one.
    app = app.layer(middleware::from_fn(request_id_layer));

    // The browser-side headers on every response; HSTS once the public
    // URL says the server is reached over HTTPS.
    let settings_for_headers = settings_handle.clone();
    app = app.layer(middleware::from_fn(move |req, next| {
        let settings = settings_for_headers.clone();
        async move { security_headers_layer(req, next, settings).await }
    }));

    // CORS: any origin until a public URL is configured (the demo, the
    // local React dev server), then that origin only. Cookies are never
    // sent cross-origin (no `allow_credentials`): the API is bearer-token.
    let settings_for_cors = settings_handle.clone();
    app = app.layer(
        CorsLayer::new()
            .allow_origin(tower_http::cors::AllowOrigin::predicate(
                move |origin: &HeaderValue, _| {
                    let public = settings_for_cors.read().signin.public_url.clone();
                    public.is_empty() || origin.as_bytes() == public.as_bytes()
                },
            ))
            .allow_methods(Any)
            .allow_headers(Any),
    );

    app
}

/// Request bodies: 8 MB unless a route says otherwise (uploads and the
/// import assistant carry files and extracted text).
const BODY_LIMIT_DEFAULT: usize = 8 * 1024 * 1024;
pub(crate) const BODY_LIMIT_UPLOAD: usize = 512 * 1024 * 1024;
const BODY_LIMIT_INGEST: usize = 64 * 1024 * 1024;

/// What every response carries so a browser does not sniff, frame or
/// leak: `nosniff`, no framing, a strict referrer, no object or base
/// injection; and HSTS when the operator says the server is behind HTTPS.
async fn security_headers_layer(
    req: Request<axum::body::Body>,
    next: Next,
    settings: Arc<PlRwLock<Settings>>,
) -> Response {
    let https = settings.read().signin.public_url.starts_with("https://");
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    let set = |h: &mut HeaderMap, name: &'static str, value: &'static str| {
        h.entry(name).or_insert(HeaderValue::from_static(value));
    };
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "strict-origin-when-cross-origin");
    set(
        h,
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()",
    );
    // shortcut: no script-src/connect-src — the UI reads PDFs and OCRs
    // images in the browser with workers and language data whose origins
    // the operator would have to list; upgrade to a full policy once
    // those assets are served by the binary.
    set(
        h,
        "content-security-policy",
        "frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'",
    );
    if https {
        set(
            h,
            "strict-transport-security",
            "max-age=31536000; includeSubDomains",
        );
    }
    resp
}

/// Token-bucket-ish rate limiter keyed by remote IP. Uses `parking_lot::Mutex`
/// because the critical section is microseconds; contention is rare.
#[derive(Debug)]
struct RateLimiter {
    cfg: RateLimit,
    state: PlMutex<ahash::AHashMap<std::net::IpAddr, BucketState>>,
}

#[derive(Debug, Clone, Copy)]
struct BucketState {
    /// Number of tokens currently in the bucket.
    tokens: f64,
    /// Last time we refilled.
    last: Instant,
}

impl RateLimiter {
    fn new(cfg: RateLimit) -> Self {
        Self {
            cfg,
            state: PlMutex::new(ahash::AHashMap::new()),
        }
    }

    fn allow(&self, ip: std::net::IpAddr) -> bool {
        let max = self.cfg.max_requests as f64;
        let refill_per_sec = max / self.cfg.window.as_secs_f64().max(0.001);
        let now = Instant::now();
        let mut buckets = self.state.lock();
        let bucket = buckets.entry(ip).or_insert(BucketState {
            tokens: max,
            last: now,
        });
        let elapsed = now.duration_since(bucket.last).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * refill_per_sec).min(max);
        bucket.last = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

async fn rate_limit_layer(
    req: Request<axum::body::Body>,
    next: Next,
    limiter: StdArc<RateLimiter>,
) -> Result<Response, StatusCode> {
    // Extract client IP from the `connect_info` extension (set by axum's
    // `IntoMakeServiceWithConnectInfo`) or fall back to a sentinel that
    // groups all anonymous callers into one bucket — fail-closed on the
    // shared bucket, not fail-open per request.
    let ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip())
        .unwrap_or_else(|| std::net::IpAddr::V4(std::net::Ipv4Addr::new(0, 0, 0, 0)));
    if !limiter.allow(ip) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    Ok(next.run(req).await)
}

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

async fn request_id_layer(mut req: Request<axum::body::Body>, next: Next) -> Response {
    // Honor an inbound X-Request-Id, otherwise mint one.
    let inbound = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let id = inbound.unwrap_or_else(|| {
        let n = REQUEST_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(n);
        format!("req-{nanos:x}-{n:x}")
    });
    req.extensions_mut().insert(RequestId(id.clone()));

    // Access log — captured before the body is consumed downstream.
    let method = req.method().clone();
    let uri = req.uri().clone();
    let path = uri.path().to_string();
    let query = uri.query().map(|q| q.to_string());
    let started = std::time::Instant::now();
    // Probes and metrics scrapes are noisy — log them at trace level only.
    let noisy = matches!(path.as_str(), "/healthz" | "/readyz" | "/metrics");
    if !noisy {
        match &query {
            Some(q) => tracing::info!(
                target: "http",
                req_id = %id,
                method = %method,
                path = %path,
                query = %q,
                "→ request"
            ),
            None => tracing::info!(
                target: "http",
                req_id = %id,
                method = %method,
                path = %path,
                "→ request"
            ),
        }
    }

    let mut resp = next.run(req).await;
    if let Ok(value) = HeaderValue::from_str(&id) {
        resp.headers_mut().insert("x-request-id", value);
    }

    let status = resp.status();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let code = status.as_u16();
    if !noisy {
        let q = query
            .as_deref()
            .map(|s| format!("?{s}"))
            .unwrap_or_default();
        push_recent_log(format!(
            "{} {} {}{} {} {}ms",
            now_ts(),
            method,
            path,
            q,
            code,
            elapsed_ms
        ));
    }
    if code >= 500 {
        tracing::error!(
            target: "http",
            req_id = %id,
            method = %method,
            path = %path,
            status = code,
            elapsed_ms = elapsed_ms,
            "← response (server error)"
        );
    } else if code >= 400 {
        tracing::warn!(
            target: "http",
            req_id = %id,
            method = %method,
            path = %path,
            status = code,
            elapsed_ms = elapsed_ms,
            "← response (client error)"
        );
    } else if !noisy {
        tracing::info!(
            target: "http",
            req_id = %id,
            method = %method,
            path = %path,
            status = code,
            elapsed_ms = elapsed_ms,
            "← response"
        );
    }

    resp
}

/// Extension type holding the request id — extract via `Extension<RequestId>`
/// from a handler if you want to log or surface it.
#[derive(Debug, Clone)]
pub struct RequestId(pub String);

/// Pre-built decoding key + validation so we don't reallocate per request.
struct BuiltJwt {
    decoding: jsonwebtoken::DecodingKey,
    validation: jsonwebtoken::Validation,
}

impl std::fmt::Debug for BuiltJwt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltJwt").finish_non_exhaustive()
    }
}

impl BuiltJwt {
    fn new(cfg: JwtAuth) -> Self {
        let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
        validation.leeway = cfg.leeway_secs;
        validation.validate_exp = true;
        if let Some(iss) = cfg.issuer.as_ref() {
            validation.set_issuer(&[iss.as_str()]);
        }
        if let Some(aud) = cfg.audience.as_ref() {
            validation.set_audience(&[aud.as_str()]);
        } else {
            // jsonwebtoken validates `aud` by default; disable when not pinned.
            validation.validate_aud = false;
        }
        Self {
            decoding: jsonwebtoken::DecodingKey::from_secret(&cfg.secret),
            validation,
        }
    }

    fn verify(&self, token: &str) -> Result<JwtClaims, jsonwebtoken::errors::Error> {
        jsonwebtoken::decode::<JwtClaims>(token, &self.decoding, &self.validation)
            .map(|data| data.claims)
    }
}

fn extract_bearer(req: &Request<axum::body::Body>) -> Option<String> {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v: &HeaderValue| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

async fn require_auth(
    mut req: Request<axum::body::Body>,
    next: Next,
    static_token: Option<StdArc<String>>,
    jwt: Option<StdArc<BuiltJwt>>,
    accounts: Option<StdArc<auth::UserStore>>,
) -> Result<Response, StatusCode> {
    let provided = extract_bearer(&req).ok_or(StatusCode::UNAUTHORIZED)?;

    // A named API key: a machine caller of the tenant, within its scope.
    if provided.starts_with(auth::API_KEY_PREFIX) && accounts.is_some() {
        if let Some(key) = accounts.as_ref().and_then(|s| s.key_by_secret(&provided)) {
            if key.read_only && audit::is_mutating(req.method(), req.uri().path()) {
                return Err(StatusCode::FORBIDDEN);
            }
            req.extensions_mut().insert(AuthContext {
                subject: format!("key:{}", key.id),
                email: None,
                name: Some(key.name),
                service: true,
                clearances: key.clearances.map(StdArc::new),
                read_only: key.read_only,
            });
            return Ok(next.run(req).await);
        }
        return Err(StatusCode::UNAUTHORIZED);
    }

    // Try JWT first (user credentials), then fall back to the static
    // service token. Both paths attach an `AuthContext` extension so
    // downstream handlers can identify the caller.
    if let Some(jwt) = jwt.as_ref() {
        match jwt.verify(&provided) {
            Ok(claims) => {
                let mut clearances = None;
                if let Some(store) = accounts.as_ref() {
                    let Some((admin, mine)) = store.access_of(&claims.sub) else {
                        return Err(StatusCode::UNAUTHORIZED);
                    };
                    // A logout ends the session: its tokens die with it.
                    if claims
                        .sid
                        .as_deref()
                        .is_some_and(|sid| !store.session_alive(sid))
                    {
                        return Err(StatusCode::UNAUTHORIZED);
                    }
                    if !admin {
                        clearances = Some(StdArc::new(mine));
                    }
                }
                req.extensions_mut().insert(AuthContext {
                    subject: claims.sub,
                    email: claims.email,
                    name: claims.name,
                    service: false,
                    clearances,
                    read_only: false,
                });
                return Ok(next.run(req).await);
            }
            Err(err) => {
                tracing::debug!(?err, "jwt verification failed");
                // fall through to static-token check
            }
        }
    }

    if let Some(expected) = static_token.as_ref() {
        if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            req.extensions_mut().insert(AuthContext {
                subject: "service".into(),
                email: None,
                name: None,
                service: true,
                clearances: None,
                read_only: false,
            });
            return Ok(next.run(req).await);
        }
    }

    Err(StatusCode::UNAUTHORIZED)
}

#[derive(Deserialize)]
struct PathRequest {
    from_type: String,
    from_name: String,
    to_type: String,
    to_name: String,
    #[serde(default = "default_path_depth")]
    max_depth: u32,
}

fn default_path_depth() -> u32 {
    6
}

#[derive(Serialize)]
struct PathResponse {
    found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<GraphPath>,
}

async fn path(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<PathRequest>,
) -> Result<Json<PathResponse>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let src = s
        .graph
        .find_by_name(&req.from_type, &req.from_name)
        .ok_or_else(|| {
            ApiError::BadRequest(format!("no concept ({}) {}", req.from_type, req.from_name,))
        })?;
    let tgt = s
        .graph
        .find_by_name(&req.to_type, &req.to_name)
        .ok_or_else(|| {
            ApiError::BadRequest(format!("no concept ({}) {}", req.to_type, req.to_name,))
        })?;
    let p = s
        .graph
        .shortest_path_where(src, tgt, req.max_depth, who.as_ref())?;
    Ok(Json(PathResponse {
        found: p.is_some(),
        path: p,
    }))
}

/// Ingest failures: a store error is a server fault (500); anything else is
/// the caller's input (400).
fn ingest_api_error(e: ontology_io::IngestError) -> ApiError {
    match e {
        ontology_io::IngestError::Store(inner) => ApiError::Store(inner.to_string()),
        ontology_io::IngestError::Graph(inner) => ApiError::Graph(inner),
        other => ApiError::BadRequest(other.to_string()),
    }
}

/// A path id that resolves to nothing is a 404. The graph reports the miss
/// as a `GraphError` — which maps to 400 like every other graph refusal —
/// so every handler that addresses an entity by its path id funnels the
/// lookup through here first. Any other failure of a `get_*` (P1: the
/// payload could not be read back from disk) keeps its own status.
fn lookup<T>(
    found: Result<T, ontology_graph::GraphError>,
    what: &str,
    id: u64,
) -> Result<T, ApiError> {
    use ontology_graph::GraphError as G;
    found.map_err(|e| match e {
        // Rules and actions report a miss as `UnknownRelationType("rule N")`
        // (their own miss variant never existed).
        G::UnknownConcept(_) | G::UnknownRelation(_) | G::UnknownRelationType(_) => {
            ApiError::NotFound(format!("{what} {id}"))
        }
        other => ApiError::Graph(other),
    })
}

/// Copy the store to the configured backup directory:
/// sealed partitions already there are skipped, so a daily call costs
/// what changed. No writer runs during the copy.
/// A named API key is an integration, not an operator: it may write the
/// data, never wipe the tenant or run its backup.
fn not_a_key(ctx: &Option<axum::Extension<AuthContext>>) -> Result<(), ApiError> {
    match ctx {
        Some(c) if c.service && c.subject.starts_with("key:") => Err(ApiError::Forbidden(
            "an API key cannot do this; sign in as an administrator".into(),
        )),
        _ => Ok(()),
    }
}

async fn backup(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
) -> Result<Json<ontology_storage::BackupReport>, ApiError> {
    not_a_key(&ctx)?;
    let dest = s.backup_dir.clone().ok_or_else(|| {
        ApiError::BadRequest("no backup directory configured (serve --backup-dir)".into())
    })?;
    let _w = s.writer.lock().await;
    let report = s
        .store
        .backup(&dest)
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(Json(report))
}

#[derive(Deserialize)]
struct AuditQuery {
    limit: Option<usize>,
    /// Only the entries of this caller (exact).
    who: Option<String>,
    /// Only the entries whose path starts with this.
    path: Option<String>,
    /// Only the entries at or after this RFC 3339 UTC instant.
    since: Option<String>,
}

/// `GET /audit?limit=N`: the last N audit entries (100 by default, 1000 at
/// most). With the built-in login on, administrators only.
/// What `GET /audit` needs: the log, and the accounts to tell an administrator.
type AuditReader = (
    Option<StdArc<audit::AuditLog>>,
    Option<StdArc<auth::UserStore>>,
);

async fn audit_tail(
    State((log, accounts)): State<AuditReader>,
    ctx: Option<axum::Extension<AuthContext>>,
    Query(q): Query<AuditQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let log = log.ok_or_else(|| {
        ApiError::BadRequest("no audit log configured (serve --audit-log)".into())
    })?;
    if let Some(store) = accounts {
        let admin = ctx
            .as_ref()
            .map(|c| !c.service && store.is_admin(&c.subject))
            .unwrap_or(false);
        if !admin {
            return Err(ApiError::Forbidden("Administrator only".into()));
        }
    }
    let n = q.limit.unwrap_or(100).clamp(1, 1000);
    let filter = audit::AuditFilter {
        who: q.who,
        path: q.path,
        since: q.since,
    };
    let entries = tokio::task::spawn_blocking(move || log.tail_where(n, &filter))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?
        .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(Json(serde_json::json!({ "entries": entries })))
}

async fn compact(State(s): State<AppState>) -> Result<StatusCode, ApiError> {
    // No mutation may land between the snapshot and the truncation.
    let _w = s.writer.lock().await;
    s.store
        .compact(&s.graph)
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz() -> &'static str {
    "ready"
}

/// What `serve` answers from the moment the port is open: until the
/// application is handed over (the store replayed, the graph seeded),
/// `/healthz` says the process is alive and every other route — `/readyz`
/// first — is a 503 with `Retry-After`; afterwards every request goes to
/// the application.
#[derive(Clone, Default)]
pub struct Startup(Arc<std::sync::OnceLock<Router>>);

impl Startup {
    pub fn router(&self) -> Router {
        Router::new().fallback(starting).with_state(self.clone())
    }

    /// Hand the application over: from now on it answers.
    pub fn ready(&self, app: Router) {
        let _ = self.0.set(app);
    }
}

async fn starting(State(s): State<Startup>, req: Request<axum::body::Body>) -> Response {
    match s.0.get() {
        Some(app) => tower::ServiceExt::oneshot(app.clone(), req)
            .await
            .unwrap_or_else(|never| match never {}),
        None if req.uri().path() == "/healthz" => "ok".into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(axum::http::header::RETRY_AFTER, "5")],
            "starting: the store is being replayed",
        )
            .into_response(),
    }
}

#[derive(Serialize)]
struct Stats {
    concepts: usize,
    relations: usize,
    rules: usize,
    actions: usize,
    concept_types: usize,
    relation_types: usize,
    rule_types: usize,
    action_types: usize,
}

/// Prometheus-compatible plain-text metrics. Plays nicely with any
/// scraper that speaks the 0.0.4 exposition format. Counts are gauges
/// (instantaneous), not counters.
async fn metrics(State(s): State<AppState>) -> ([(String, String); 1], String) {
    let onto = s.graph.ontology();
    let body = format!(
        "# HELP ontology_concepts Number of concepts in the graph.\n\
         # TYPE ontology_concepts gauge\n\
         ontology_concepts {}\n\
         # HELP ontology_relations Number of relations in the graph.\n\
         # TYPE ontology_relations gauge\n\
         ontology_relations {}\n\
         # HELP ontology_concept_types Number of concept types in the ontology.\n\
         # TYPE ontology_concept_types gauge\n\
         ontology_concept_types {}\n\
         # HELP ontology_relation_types Number of relation types in the ontology.\n\
         # TYPE ontology_relation_types gauge\n\
         ontology_relation_types {}\n\
         # HELP ontology_rule_types Number of rule types declared in the ontology.\n\
         # TYPE ontology_rule_types gauge\n\
         ontology_rule_types {}\n\
         # HELP ontology_action_types Number of action types declared in the ontology.\n\
         # TYPE ontology_action_types gauge\n\
         ontology_action_types {}\n\
         # HELP ontology_rules Number of rule instances in the graph.\n\
         # TYPE ontology_rules gauge\n\
         ontology_rules {}\n\
         # HELP ontology_actions Number of action instances in the graph.\n\
         # TYPE ontology_actions gauge\n\
         ontology_actions {}\n",
        s.graph.concept_count(),
        s.graph.relation_count(),
        onto.concept_types.len(),
        onto.relation_types.len(),
        onto.rule_types.len(),
        onto.action_types.len(),
        s.graph.rule_count(),
        s.graph.action_count(),
    );
    let mut body = body;
    if let Some(rss) = process_rss_bytes() {
        body.push_str(&format!(
            "# HELP ontology_process_rss_bytes Resident set size of the process.\n\
             # TYPE ontology_process_rss_bytes gauge\n\
             ontology_process_rss_bytes {rss}\n"
        ));
    }
    if let Some(plan) = s.memory_plan.read().as_ref() {
        let m = memory_stats(plan, &s.graph);
        body.push_str(&format!(
            "# HELP ontology_memory_budget_known 1 when a memory budget could be determined.\n\
             # TYPE ontology_memory_budget_known gauge\n\
             ontology_memory_budget_known {}\n\
             # HELP ontology_memory_budget_bytes Heap budget of the graph (0 when unknown).\n\
             # TYPE ontology_memory_budget_bytes gauge\n\
             ontology_memory_budget_bytes {}\n\
             # HELP ontology_memory_estimate_bytes Estimated P0 heap of the whole store.\n\
             # TYPE ontology_memory_estimate_bytes gauge\n\
             ontology_memory_estimate_bytes {}\n\
             # HELP ontology_memory_loaded_estimate_bytes Estimated P0 heap of the loaded domains.\n\
             # TYPE ontology_memory_loaded_estimate_bytes gauge\n\
             ontology_memory_loaded_estimate_bytes {}\n\
             # HELP ontology_domains_loaded Storage domains held in memory.\n\
             # TYPE ontology_domains_loaded gauge\n\
             ontology_domains_loaded {}\n\
             # HELP ontology_domains_skipped Storage domains left out of memory by the plan.\n\
             # TYPE ontology_domains_skipped gauge\n\
             ontology_domains_skipped {}\n\
             # HELP ontology_memory_partial 1 when at least one domain is not in memory.\n\
             # TYPE ontology_memory_partial gauge\n\
             ontology_memory_partial {}\n\
             # HELP ontology_memory_over_budget 1 when everything was loaded although the estimate exceeds a soft budget.\n\
             # TYPE ontology_memory_over_budget gauge\n\
             ontology_memory_over_budget {}\n\
             # HELP ontology_domains_p1 Storage domains whose concept payloads stay on disk.\n\
             # TYPE ontology_domains_p1 gauge\n\
             ontology_domains_p1 {}\n\
             # HELP ontology_resident_payloads Concepts whose payload is held in memory.\n\
             # TYPE ontology_resident_payloads gauge\n\
             ontology_resident_payloads {}\n",
            u8::from(plan.budget.budget_bytes.is_some()),
            plan.budget.budget_bytes.unwrap_or(0),
            plan.estimated_total_bytes,
            plan.estimated_loaded_bytes,
            m.domains_loaded.len(),
            m.domains_skipped.len(),
            u8::from(m.partial),
            u8::from(m.over_budget),
            m.p1_domains.len(),
            m.resident_payloads,
        ));
    }
    body.push_str(&s.sources.metrics());
    // The store lock may be held by a compaction: never wait for it on a
    // runtime worker.
    let store = s.store.clone();
    if let Some(st) = tokio::task::spawn_blocking(move || store.store_stats())
        .await
        .ok()
        .flatten()
    {
        body.push_str(&stream_metrics(&st));
    }
    (
        [(
            axum::http::header::CONTENT_TYPE.to_string(),
            "text/plain; version=0.0.4".to_string(),
        )],
        body,
    )
}

/// Per-stream gauges: one series per domain,
/// labelled `ns`, plus the store-wide sequence, sync count and last
/// compaction. Absent on stores without streams.
fn stream_metrics(st: &ontology_storage::StoreStats) -> String {
    fn label(s: &str) -> String {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    }
    let mut out = format!(
        "# HELP ontology_store_next_seq Next global sequence number of the store.\n\
         # TYPE ontology_store_next_seq gauge\n\
         ontology_store_next_seq {}\n\
         # HELP ontology_store_syncs Data-file syncs issued since the store was opened.\n\
         # TYPE ontology_store_syncs gauge\n\
         ontology_store_syncs {}\n",
        st.next_seq, st.syncs
    );
    if let Some(c) = &st.last_compaction {
        out.push_str(&format!(
            "# HELP ontology_store_last_compaction_seconds Duration of the last compaction since open.\n\
             # TYPE ontology_store_last_compaction_seconds gauge\n\
             ontology_store_last_compaction_seconds {:.3}\n\
             # HELP ontology_store_last_compaction_timestamp_seconds Unix time when the last compaction finished.\n\
             # TYPE ontology_store_last_compaction_timestamp_seconds gauge\n\
             ontology_store_last_compaction_timestamp_seconds {}\n\
             # HELP ontology_store_last_compaction_partitions_removed Partitions removed by the last compaction.\n\
             # TYPE ontology_store_last_compaction_partitions_removed gauge\n\
             ontology_store_last_compaction_partitions_removed {}\n",
            c.duration_secs, c.finished_unix_secs, c.report.partitions_removed
        ));
    }
    type Gauge = fn(&ontology_storage::StreamStats) -> u64;
    let gauges: [(&str, &str, Gauge); 5] = [
        (
            "ontology_stream_sealed_segments",
            "Sealed segments of the stream.",
            |s| s.sealed_segments as u64,
        ),
        (
            "ontology_stream_data_bytes",
            "Bytes of .data files of the stream, sealed and active.",
            |s| s.data_bytes,
        ),
        (
            "ontology_stream_records",
            "Records in the stream, sealed and active.",
            |s| s.records,
        ),
        (
            "ontology_stream_last_seq",
            "Sequence number of the last record of the stream (0 when empty).",
            |s| s.last_seq.unwrap_or(0),
        ),
        (
            "ontology_stream_syncs",
            "Data-file syncs issued on the stream since the store was opened.",
            |s| s.syncs,
        ),
    ];
    for (name, help, f) in gauges {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} gauge\n"));
        for s in &st.streams {
            out.push_str(&format!("{name}{{ns=\"{}\"}} {}\n", label(&s.ns), f(s)));
        }
    }
    out.push_str("# HELP ontology_domain_tier 1 on the memory tier of the domain (p0: everything in memory, p1: payloads on disk).\n# TYPE ontology_domain_tier gauge\n");
    for s in st.streams.iter().filter(|s| s.tier != "meta") {
        out.push_str(&format!(
            "ontology_domain_tier{{ns=\"{}\",tier=\"{}\"}} 1\n",
            label(&s.ns),
            s.tier
        ));
    }
    out
}

async fn stats(State(s): State<AppState>) -> Json<StatsResponse> {
    let onto = s.graph.ontology();
    let core = Stats {
        concepts: s.graph.concept_count(),
        relations: s.graph.relation_count(),
        rules: s.graph.rule_count(),
        actions: s.graph.action_count(),
        concept_types: onto.concept_types.len(),
        relation_types: onto.relation_types.len(),
        rule_types: onto.rule_types.len(),
        action_types: onto.action_types.len(),
    };
    let sample = StatsSample {
        ts: now_ts(),
        concepts: core.concepts,
        relations: core.relations,
        concept_types: core.concept_types,
        relation_types: core.relation_types,
    };
    let deltas = {
        let mut h = s.history.write();
        let d = h.deltas_pct(&sample);
        h.record(sample);
        d
    };
    let memory = s
        .memory_plan
        .read()
        .as_ref()
        .map(|p| memory_stats(p, &s.graph));
    Json(StatsResponse {
        core,
        deltas,
        memory,
    })
}

#[derive(Serialize)]
struct StatsResponse {
    #[serde(flatten)]
    core: Stats,
    deltas: StatsDeltas,
    /// Memory socle (STORAGE.md §8.1): budget, estimate and what is loaded.
    /// `None` for an in-memory store (no plan was made).
    memory: Option<MemoryStats>,
}

/// The startup memory decision, as the API shows it.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct MemoryStats {
    pub mode: String,
    /// Where the available-memory figure came from.
    pub budget_source: String,
    pub budget_mib: Option<u64>,
    pub available_mib: Option<u64>,
    pub estimate_mib: u64,
    pub loaded_estimate_mib: u64,
    /// `true` when at least one domain was left out of memory.
    pub partial: bool,
    /// `true` when everything was loaded although the estimate exceeds a
    /// budget derived from free memory (adaptive mode, soft source).
    pub over_budget: bool,
    pub domains_loaded: Vec<String>,
    pub domains_skipped: Vec<String>,
    /// Resident set of the process right now, when the platform reports it.
    pub rss_mib: Option<u64>,
    /// Domains whose concept payloads stay on disk (P1, STORAGE.md §8.2).
    pub p1_domains: Vec<String>,
    /// Concepts whose payload is held in memory right now.
    pub resident_payloads: usize,
}

fn memory_stats(plan: &ontology_storage::LoadPlan, graph: &OntologyGraph) -> MemoryStats {
    let mib = |b: u64| b / (1024 * 1024);
    let loaded: Vec<String> = match &plan.domains {
        Some(d) => d.clone(),
        None => plan.estimates.iter().map(|e| e.ns.clone()).collect(),
    };
    MemoryStats {
        mode: plan.mode.to_string(),
        budget_source: plan.budget.source.to_string(),
        budget_mib: plan.budget.budget_bytes.map(mib),
        available_mib: plan.budget.available_bytes.map(mib),
        estimate_mib: mib(plan.estimated_total_bytes),
        loaded_estimate_mib: mib(plan.estimated_loaded_bytes),
        partial: plan.is_partial(),
        over_budget: plan.over_budget,
        domains_loaded: loaded,
        domains_skipped: plan.skipped.iter().map(|s| s.ns.clone()).collect(),
        rss_mib: process_rss_bytes().map(mib),
        p1_domains: plan.p1_domains.clone(),
        resident_payloads: graph.resident_payloads(),
    }
}

/// Resident set size of this process, when the platform reports it.
pub fn process_rss_bytes() -> Option<u64> {
    memory_stats::memory_stats().map(|m| m.physical_mem as u64)
}

#[derive(Serialize)]
struct CreatedConcept {
    id: ConceptId,
}

// Every mutating handler below follows the same write-ahead sequence
// (`STORAGE.md` R8): take the writer lock, validate and allocate with
// `prepare_*` / `preview_*`, append the record to the store, and only then
// apply the change to the in-memory graph. A store failure therefore leaves
// the graph exactly as it was — no phantom entity the disk knows nothing of.

async fn create_concept(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(mut concept): Json<Concept>,
) -> Result<Json<CreatedConcept>, ApiError> {
    ensure_labels_allowed(&concept.labels, ctx.as_deref())?;
    let _w = s.writer.lock().await;
    s.graph.prepare_concept(&mut concept)?;
    if let Err(e) = s.store.append(&LogRecord::concept(concept.clone())).await {
        warn!(error=%e, "wal append failed");
        return Err(ApiError::Store(e.to_string()));
    }
    let id = s.graph.apply_prepared_concept(concept)?;
    s.index.index_concept(id)?;
    Ok(Json(CreatedConcept { id }))
}

async fn get_concept(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
) -> Result<Json<Concept>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    ensure_visible(who.as_ref(), ConceptId(id), "concept")?;
    let c = lookup(s.graph.get_concept(ConceptId(id)), "concept", id)?;
    Ok(Json(c))
}

#[derive(Deserialize, Default)]
struct ListConceptsQuery {
    /// Filter by concept type (exact match).
    #[serde(rename = "type")]
    concept_type: Option<String>,
    /// Case-insensitive substring match on the concept name.
    q: Option<String>,
    /// Maximum number of concepts to return. Defaults to 200, capped at 5_000
    /// to keep the JSON payload bounded.
    limit: Option<usize>,
    /// Number of matching concepts to skip before returning results.
    #[serde(default)]
    offset: usize,
    /// When false, stop scanning as soon as the page is full and report
    /// `total = offset + page.len()` (a lower bound). Default true to keep
    /// the legacy exact-count behavior.
    #[serde(default = "default_true")]
    track_total: bool,
    /// When true, a `type=X` filter also returns instances of subtypes of `X`.
    #[serde(default = "default_true")]
    include_subtypes: bool,
    /// Opaque cursor copied from a previous response's `next_cursor`
    /// (T1): the page starts strictly after it, in the same order and with
    /// the same filters. `offset` and `track_total` are then ignored and
    /// `total` is `null` — a cursor page costs O(log N + page) whatever
    /// its position, which is the point. `offset` is kept for
    /// compatibility and deprecated.
    cursor: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize)]
struct ListConceptsResponse {
    /// Total number of concepts matching the filter (before `limit`/`offset`);
    /// `null` on a cursor page.
    total: Option<usize>,
    concepts: Vec<Concept>,
    /// Cursor of the next page, `null` when this page is the last. Present
    /// on offset pages too, so a client can start at `offset=0` and walk on.
    next_cursor: Option<String>,
}

/// Cursors are the listing's sort key, JSON-encoded then base64url without
/// padding: opaque to clients, self-contained for the server (a deleted
/// concept does not invalidate the cursor that named it), safe in a URL.
fn encode_cursor<T: Serialize>(key: &T) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(key).unwrap_or_default())
}

fn decode_cursor<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, ApiError> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s.trim())
        .map_err(|e| ApiError::BadRequest(format!("invalid cursor: {e}")))?;
    serde_json::from_slice(&bytes).map_err(|e| ApiError::BadRequest(format!("invalid cursor: {e}")))
}

/// `GET /concepts?type=&q=&limit=&cursor=` (or the deprecated `offset=`) —
/// paginated browse of every node in the graph. Sorted by
/// `(concept_type, name)` so the response is stable across calls.
async fn list_concepts(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    headers: HeaderMap,
    Query(q): Query<ListConceptsQuery>,
) -> Result<Response, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    // ETag = generation tag. The cache key for the client is the full URL
    // (query string included), so the ETag only needs to vary on the
    // underlying data version: as long as no concept has been written, the
    // representation the client already has for this exact URL is still
    // valid.
    let gen = s.graph.concepts_generation();
    let etag = format!("W/\"c{gen}\"");
    if let Some(if_match) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if if_match == etag {
            return Ok(StatusCode::NOT_MODIFIED.into_response());
        }
    }

    let needle = q.q.as_ref().map(|s| s.to_lowercase());
    let limit = q.limit.unwrap_or(200).min(5_000);
    let cursor = q.cursor.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let (total, concepts, next) = match cursor {
        Some(c) => {
            let after: ConceptKey = decode_cursor(c)?;
            let (page, next) = s.graph.try_list_concepts_after_for(
                q.concept_type.as_deref(),
                needle.as_deref(),
                Some(&after),
                limit,
                q.include_subtypes,
                who.as_ref(),
            )?;
            (None, page, next)
        }
        None => {
            let (total, page) = s.graph.try_list_concepts_page_for(
                q.concept_type.as_deref(),
                needle.as_deref(),
                q.offset,
                limit,
                q.track_total,
                q.include_subtypes,
                who.as_ref(),
            )?;
            let next = page
                .last()
                .filter(|_| page.len() == limit)
                .map(|c| (c.concept_type.clone(), c.name.clone(), c.id));
            (Some(total), page, next)
        }
    };
    let mut resp = Json(ListConceptsResponse {
        total,
        concepts,
        next_cursor: next.map(|k| encode_cursor(&k)),
    })
    .into_response();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    Ok(resp)
}

/// `GET /ontology` — the concept-type and relation-type schema, served
/// verbatim. Useful for clients that want to render type-aware UIs.
async fn get_ontology(State(s): State<AppState>) -> Json<Ontology> {
    Json(s.graph.ontology())
}

async fn update_concept(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
    Json(patch): Json<ConceptPatch>,
) -> Result<Json<Concept>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    ensure_visible(who.as_ref(), ConceptId(id), "concept")?;
    if let Some(labels) = &patch.labels {
        ensure_labels_allowed(labels, ctx.as_deref())?;
    }
    let _w = s.writer.lock().await;
    lookup(s.graph.get_concept(ConceptId(id)), "concept", id)?;
    let updated = s.graph.preview_concept_update(ConceptId(id), &patch)?;
    s.store
        .append(&LogRecord::update_concept(updated.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let updated = s.graph.apply_concept_update(updated)?;
    s.index.index_concept(ConceptId(id))?;
    Ok(Json(updated))
}

async fn delete_concept(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    ensure_visible(who.as_ref(), ConceptId(id), "concept")?;
    let _w = s.writer.lock().await;
    let cid = ConceptId(id);
    // Journal the whole cascade under one durability barrier: the concept
    // and every incident relation go together, and a replay of any prefix
    // is harmless (deletes are idempotent).
    let concept_type = lookup(s.graph.get_concept(cid), "concept", id)?.concept_type;
    let cascade = s.graph.incident_relation_ids(cid)?;
    let mut records = Vec::with_capacity(1 + cascade.len());
    records.push(LogRecord::delete_concept(cid, concept_type));
    for rid in cascade {
        let relation_type = s.graph.get_relation(rid)?.relation_type;
        records.push(LogRecord::delete_relation(rid, relation_type));
    }
    s.store
        .append_batch(&records)
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.remove_concept(cid)?;
    s.index.forget(cid);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct DeleteConceptsRequest {
    ids: Vec<u64>,
    /// Besides the ids: every sheet the caller may see that matches.
    #[serde(default)]
    filter: Option<DeleteFilter>,
    /// Count what would go, delete nothing.
    #[serde(default)]
    dry_run: bool,
}

/// What a filter deletion matches: a type (with its subtypes), a name
/// substring, a `source` property (a mapping's sheets) — at least one.
#[derive(Deserialize, Default)]
#[serde(default)]
struct DeleteFilter {
    concept_type: Option<String>,
    q: Option<String>,
    source: Option<String>,
}

#[derive(Serialize)]
struct DeleteConceptsResponse {
    /// Concepts the request named or matched (and may see).
    matched: usize,
    /// Concepts actually removed.
    deleted: usize,
    /// Distinct incident relations removed with them.
    relations: usize,
    /// Ids that did not exist (a stale selection is not an error).
    missing: Vec<u64>,
}

/// `POST /concepts/delete` — delete many concepts under **one** durability
/// barrier: every concept and every incident relation, each relation
/// journaled once even when it joins two deleted concepts. Replay of any
/// prefix is harmless (deletes are idempotent), like the single delete.
async fn delete_concepts(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<DeleteConceptsRequest>,
) -> Result<Json<DeleteConceptsResponse>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let _w = s.writer.lock().await;
    let mut ids = req.ids;
    if let Some(f) = &req.filter {
        let concept_type = f.concept_type.as_deref().filter(|t| !t.trim().is_empty());
        let q =
            f.q.as_deref()
                .map(|q| q.trim().to_lowercase())
                .filter(|q| !q.is_empty());
        let source = f.source.as_deref().filter(|x| !x.trim().is_empty());
        if concept_type.is_none() && q.is_none() && source.is_none() {
            return Err(ApiError::BadRequest(
                "a filter needs a type, a name or a source".into(),
            ));
        }
        // Only what this caller sees: a hidden sheet is not matched.
        let (_, page) = s.graph.try_list_concepts_page_for(
            concept_type,
            q.as_deref(),
            0,
            usize::MAX,
            false,
            true,
            who.as_ref(),
        )?;
        ids.extend(
            page.iter()
                .filter(|c| {
                    source.is_none_or(|tag| {
                        c.properties.get("source")
                            == Some(&ontology_graph::PropertyValue::Text(tag.into()))
                    })
                })
                .map(|c| c.id.0),
        );
    }
    ids.sort_unstable();
    ids.dedup();
    let mut targets = Vec::new();
    let mut missing = Vec::new();
    for id in ids {
        let cid = ConceptId(id);
        // A hidden sheet is "missing" for this caller.
        if who.as_ref().is_none_or(|v| v.allows(cid)) && s.graph.get_concept(cid).is_ok() {
            targets.push(cid);
        } else {
            missing.push(id);
        }
    }
    if req.dry_run {
        return Ok(Json(DeleteConceptsResponse {
            matched: targets.len(),
            deleted: 0,
            relations: 0,
            missing,
        }));
    }
    let report = ontology_io::delete_concepts(&s.graph, Some(s.store.as_ref()), &targets)
        .await
        .map_err(ingest_api_error)?;
    for cid in &targets {
        s.index.forget(*cid);
    }
    Ok(Json(DeleteConceptsResponse {
        matched: targets.len(),
        deleted: report.deleted,
        relations: report.relations,
        missing,
    }))
}

/// `POST /reset` — start over: the store first (disk before memory, R8),
/// then the live graph, its schema, the retrieval index, the uploaded-file
/// registry and the stats history. Irreversible; server settings are kept.
async fn reset_all(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
) -> Result<StatusCode, ApiError> {
    not_a_key(&ctx)?;
    let _w = s.writer.lock().await;
    s.store
        .reset()
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.clear_instances();
    // No instance is left, so the schema guards cannot refuse this.
    s.graph.extend_ontology(|o| {
        *o = Ontology::new();
        Ok(())
    })?;
    s.index.reindex_all();
    *s.files.write() = FileRegistry::default();
    *s.history.write() = StatsHistory::default();
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct CreatedRelation {
    id: RelationId,
}

async fn create_relation(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(mut rel): Json<Relation>,
) -> Result<Json<CreatedRelation>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    ensure_visible(who.as_ref(), rel.source, "concept")?;
    ensure_visible(who.as_ref(), rel.target, "concept")?;
    let _w = s.writer.lock().await;
    s.graph.prepare_relation(&mut rel)?;
    s.store
        .append(&LogRecord::relation(rel.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let id = s.graph.apply_prepared_relation(rel)?;
    Ok(Json(CreatedRelation { id }))
}

#[derive(Deserialize, Default)]
struct ListRelationsQuery {
    #[serde(default)]
    source: Option<u64>,
    #[serde(default)]
    target: Option<u64>,
    #[serde(default, rename = "type")]
    relation_type: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    /// Deprecated in favour of `cursor` (T1).
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default = "default_true")]
    track_total: bool,
    /// Opaque cursor from a previous `next_cursor`; see `ListConceptsQuery`.
    cursor: Option<String>,
}

#[derive(Serialize)]
struct ListRelationsResponse {
    /// `null` on a cursor page.
    total: Option<usize>,
    relations: Vec<Relation>,
    next_cursor: Option<String>,
}

async fn list_relations(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    headers: HeaderMap,
    Query(q): Query<ListRelationsQuery>,
) -> Result<Response, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let gen = s.graph.relations_generation();
    let etag = format!("W/\"r{gen}\"");
    if let Some(if_match) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if if_match == etag {
            return Ok(StatusCode::NOT_MODIFIED.into_response());
        }
    }

    let limit = q.limit.unwrap_or(100).min(1000);
    let (source, target) = (q.source.map(ConceptId), q.target.map(ConceptId));
    let cursor = q.cursor.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let (total, relations, next) = match cursor {
        Some(c) => {
            let after: RelationId = decode_cursor(c)?;
            let (page, next) = s.graph.list_relations_after_for(
                source,
                target,
                q.relation_type.as_deref(),
                Some(after),
                limit,
                who.as_ref(),
            );
            (None, page, next)
        }
        None => {
            let (total, page) = s.graph.list_relations_page_for(
                source,
                target,
                q.relation_type.as_deref(),
                q.offset.unwrap_or(0),
                limit,
                q.track_total,
                who.as_ref(),
            );
            let next = page.last().filter(|_| page.len() == limit).map(|r| r.id);
            (Some(total), page, next)
        }
    };
    let mut resp = Json(ListRelationsResponse {
        total,
        relations,
        next_cursor: next.map(|k| encode_cursor(&k)),
    })
    .into_response();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    Ok(resp)
}

/// A link with a hidden end does not exist for the caller.
fn visible_relation(s: &AppState, who: Option<&Visibility>, id: u64) -> Result<Relation, ApiError> {
    let rel = lookup(s.graph.get_relation(RelationId(id)), "relation", id)?;
    if who.is_some_and(|v| !v.allows(rel.source) || !v.allows(rel.target)) {
        return Err(ApiError::NotFound(format!("relation {id} not found")));
    }
    Ok(rel)
}

async fn get_relation_handler(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
) -> Result<Json<Relation>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    Ok(Json(visible_relation(&s, who.as_ref(), id)?))
}

async fn update_relation_handler(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
    Json(patch): Json<RelationPatch>,
) -> Result<Json<Relation>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let _w = s.writer.lock().await;
    visible_relation(&s, who.as_ref(), id)?;
    let updated = s.graph.preview_relation_update(RelationId(id), &patch)?;
    s.store
        .append(&LogRecord::update_relation(updated.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let updated = s.graph.apply_relation_update(updated)?;
    Ok(Json(updated))
}

async fn delete_relation_handler(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let _w = s.writer.lock().await;
    let rid = RelationId(id);
    // 404 before touching the log; the type routes the tombstone.
    let relation_type = visible_relation(&s, who.as_ref(), id)?.relation_type;
    s.store
        .append(&LogRecord::delete_relation(rid, relation_type))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.remove_relation(rid)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct CreatedRule {
    id: RuleId,
}

async fn list_rules(State(s): State<AppState>) -> Json<Vec<Rule>> {
    let mut all = s.graph.all_rules();
    all.sort_by(|a, b| {
        a.rule_type
            .cmp(&b.rule_type)
            .then_with(|| a.name.cmp(&b.name))
    });
    Json(all)
}

async fn create_rule(
    State(s): State<AppState>,
    Json(mut rule): Json<Rule>,
) -> Result<Json<CreatedRule>, ApiError> {
    let _w = s.writer.lock().await;
    s.graph.prepare_rule(&mut rule)?;
    s.store
        .append(&LogRecord::rule(rule.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let id = s.graph.apply_prepared_rule(rule)?;
    Ok(Json(CreatedRule { id }))
}

async fn get_rule_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<Rule>, ApiError> {
    let r = lookup(s.graph.get_rule(RuleId(id)), "rule", id)?;
    Ok(Json(r))
}

async fn delete_rule_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    let _w = s.writer.lock().await;
    let rid = RuleId(id);
    lookup(s.graph.get_rule(rid), "rule", id)?;
    s.store
        .append(&LogRecord::delete_rule(rid))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.remove_rule(rid)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_rule_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
    Json(patch): Json<RulePatch>,
) -> Result<Json<Rule>, ApiError> {
    let _w = s.writer.lock().await;
    lookup(s.graph.get_rule(RuleId(id)), "rule", id)?;
    let updated = s.graph.preview_rule_update(RuleId(id), &patch)?;
    s.store
        .append(&LogRecord::rule(updated.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let updated = s.graph.apply_rule_update(updated)?;
    Ok(Json(updated))
}

#[derive(Serialize)]
struct CreatedAction {
    id: ActionId,
}

async fn list_actions(State(s): State<AppState>) -> Json<Vec<Action>> {
    let mut all = s.graph.all_actions();
    all.sort_by(|a, b| {
        a.action_type
            .cmp(&b.action_type)
            .then_with(|| a.name.cmp(&b.name))
    });
    Json(all)
}

async fn create_action(
    State(s): State<AppState>,
    Json(mut action): Json<Action>,
) -> Result<Json<CreatedAction>, ApiError> {
    let _w = s.writer.lock().await;
    s.graph.prepare_action(&mut action)?;
    s.store
        .append(&LogRecord::action(action.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let id = s.graph.apply_prepared_action(action)?;
    Ok(Json(CreatedAction { id }))
}

async fn get_action_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<Action>, ApiError> {
    let a = lookup(s.graph.get_action(ActionId(id)), "action", id)?;
    Ok(Json(a))
}

async fn delete_action_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    let _w = s.writer.lock().await;
    let aid = ActionId(id);
    lookup(s.graph.get_action(aid), "action", id)?;
    s.store
        .append(&LogRecord::delete_action(aid))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.remove_action(aid)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_action_handler(
    State(s): State<AppState>,
    Path(id): Path<u64>,
    Json(patch): Json<ActionPatch>,
) -> Result<Json<Action>, ApiError> {
    let _w = s.writer.lock().await;
    lookup(s.graph.get_action(ActionId(id)), "action", id)?;
    let updated = s.graph.preview_action_update(ActionId(id), &patch)?;
    s.store
        .append(&LogRecord::action(updated.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    let updated = s.graph.apply_action_update(updated)?;
    Ok(Json(updated))
}

#[derive(Serialize)]
struct RetrieveResponse {
    scored: Vec<ScoredConcept>,
    subgraph: ontology_graph::Subgraph,
}

async fn retrieve(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(mut req): Json<RetrievalRequest>,
) -> Response {
    req.visible = visibility_for(&s, ctx.as_deref());
    let question = req.query.clone();
    let (scored, subgraph) = s.index.retrieve(&req);
    let domains = domains_of(
        &s,
        subgraph.concepts.iter().map(|c| c.concept_type.as_str()),
    );
    let mut resp = Json(RetrieveResponse { scored, subgraph }).into_response();
    resp.extensions_mut()
        .insert(audit::AuditNote::ask(&question, &domains));
    resp
}

/// What the live sources add to a question: the rows of the named query
/// the question triggers, then the detail rows of the sheets about to be
/// cited — the top seeds whose mapping has a detail query. The seeds are
/// ranked here as the pipeline will rank them (same request, same index).
async fn live_context(
    s: &AppState,
    req: &ontology_index::RetrievalRequest,
    lookup: Option<String>,
) -> Option<String> {
    let seeds: Vec<ontology_graph::ConceptId> = s.index.rank(req).iter().map(|x| x.id).collect();
    let mut parts: Vec<String> = lookup.into_iter().collect();
    parts.extend(sources::details(s, &seeds).await);
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// A question answered as `/ask` answers it — the caller's visibility,
/// the on-premises rule, the AI switch, the live rows, the model — with
/// the storage domains it touched, for the audit. The web route and the
/// MCP `ask` tool both go through here.
pub(crate) async fn answer_question(
    s: &AppState,
    ctx: Option<&AuthContext>,
    mut req: ontology_rag::AskRequest,
) -> Result<(ontology_rag::RagAnswer, Vec<String>), ApiError> {
    req.retrieval.visible = visibility_for(s, ctx);
    req.retrieval.on_premises_domains = on_premises_policy(s);
    req.retrieval.exclude_inferences = !s.settings.read().ai.use_inferences;
    let question = req.retrieval.query.clone();
    let unrestricted = req.retrieval.visible.is_none();
    let lookup = sources::lookup(s, &question, unrestricted).await;
    req.retrieval.extra_context = live_context(
        s,
        &req.retrieval,
        lookup.as_ref().map(|l| l.context.clone()),
    )
    .await;
    let ans = s
        .pipeline
        .answer_in_conversation(req.retrieval, &req.history)
        .await
        .map_err(|e| ApiError::Llm(e.to_string()))?;
    let mut domains = domains_of(
        s,
        ans.subgraph
            .concepts
            .iter()
            .map(|c| c.concept_type.as_str()),
    );
    if let Some(l) = &lookup {
        domains.push(format!("lookup:{}", l.query));
    }
    Ok((ans, domains))
}

async fn ask(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<ontology_rag::AskRequest>,
) -> Result<Response, ApiError> {
    let question = req.retrieval.query.clone();
    let (ans, domains) = answer_question(&s, ctx.as_deref(), req).await?;
    let mut resp = Json(ans).into_response();
    resp.extensions_mut()
        .insert(audit::AuditNote::ask(&question, &domains));
    Ok(resp)
}

/// The on-premises domains, when any are declared.
fn on_premises_policy(s: &AppState) -> Option<StdArc<Vec<String>>> {
    let d = &s.settings.read().llm.on_premises_domains;
    (!d.is_empty()).then(|| StdArc::new(d.clone()))
}

/// The storage domains the given concept types belong to, sorted, unique.
pub(crate) fn domains_of<'a>(s: &AppState, types: impl Iterator<Item = &'a str>) -> Vec<String> {
    let onto = s.graph.ontology();
    let mut out: Vec<String> = types.map(|t| onto.ns_of_type(t).to_string()).collect();
    out.sort();
    out.dedup();
    out
}

/// Server-Sent Events flavor of `/ask`. Each event is one
/// [`RagStreamEvent`] serialized as JSON. Order:
///
/// 1. `event: retrieved` — grounding subgraph.
/// 2. `event: token`     — zero or more text deltas.
/// 3. `event: end`       — final usage/stop reason. Stream closes after.
/// 4. `event: error`     — any LLM error; stream closes after.
async fn ask_stream(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(mut req): Json<ontology_rag::AskRequest>,
) -> Result<Sse<futures::stream::BoxStream<'static, Result<Event, Infallible>>>, ApiError> {
    req.retrieval.visible = visibility_for(&s, ctx.as_deref());
    req.retrieval.on_premises_domains = on_premises_policy(&s);
    req.retrieval.exclude_inferences = !s.settings.read().ai.use_inferences;
    let unrestricted = req.retrieval.visible.is_none();
    let lookup = sources::lookup(&s, &req.retrieval.query, unrestricted)
        .await
        .map(|l| l.context);
    req.retrieval.extra_context = live_context(&s, &req.retrieval, lookup).await;
    let inner = s
        .pipeline
        .answer_stream_in_conversation(req.retrieval, &req.history)
        .await
        .map_err(|e| ApiError::Llm(e.to_string()))?;

    let events = inner.map(|item| {
        let event = match &item {
            Ok(RagStreamEvent::Retrieved { .. }) => Event::default().event("retrieved"),
            Ok(RagStreamEvent::Token { .. }) => Event::default().event("token"),
            Ok(RagStreamEvent::End { .. }) => Event::default().event("end"),
            Err(_) => Event::default().event("error"),
        };
        let payload = match item {
            Ok(ev) => serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into()),
            Err(e) => serde_json::to_string(&serde_json::json!({"message": e.to_string()}))
                .unwrap_or_else(|_| "{}".into()),
        };
        Ok::<_, Infallible>(event.data(payload))
    });

    Ok(Sse::new(events.boxed()).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

/// Multipart-upload ingest. The form must carry exactly one `file` part
/// (the bytes) and a `kind` field selecting the adapter:
///
/// | `kind`      | semantics                                                         |
/// |-------------|-------------------------------------------------------------------|
/// | `ontology`  | JSON `Ontology` definition. Replaces the current schema in place. |
/// | `jsonl`     | Tagged Records (Concept / Relation / Ontology / NamedRelation).   |
/// | `triples`   | `Type:Name predicate Type:Name` lines.                            |
/// | `csv`       | One concept per row; needs a `concept_type` form field.           |
/// | `xlsx`      | Same as CSV but for spreadsheets; needs `concept_type`.           |
/// | `text`      | The whole upload becomes one Concept whose description is the     |
/// |             | text body; needs `concept_type` (and uses the `name` form field   |
/// |             | if present, otherwise the uploaded filename's stem).              |
///
/// Files are buffered to a tempfile so the existing path-based adapters
/// (`CsvSource`, `XlsxSource`, ...) work unchanged. Returns
/// `{ ingested: { concepts, relations, ontology_updates } }`.
async fn upload(
    State(s): State<AppState>,
    mut form: Multipart,
) -> Result<Json<UploadResponse>, ApiError> {
    let mut kind: Option<String> = None;
    let mut concept_type: Option<String> = None;
    let mut name_override: Option<String> = None;
    let mut filename: Option<String> = None;
    let mut bytes: Option<Vec<u8>> = None;

    while let Some(field) = form.next_field().await? {
        match field.name().unwrap_or("") {
            "kind" => {
                kind = Some(field.text().await?);
            }
            "concept_type" => {
                concept_type = Some(field.text().await?);
            }
            "name" => {
                name_override = Some(field.text().await?);
            }
            "file" => {
                filename = field.file_name().map(|s| s.to_string());
                bytes = Some(field.bytes().await?.to_vec());
            }
            _ => {} // ignore unknown form fields
        }
    }

    let kind = kind.ok_or_else(|| ApiError::BadRequest("missing `kind`".into()))?;
    let bytes = bytes.ok_or_else(|| ApiError::BadRequest("missing `file`".into()))?;
    // Snapshot for the file registry — the match below consumes `concept_type`.
    let concept_type_for_record = concept_type.clone();

    // The whole ingest is one write transaction from the graph's point of
    // view; other writers wait (single-writer store, H17).
    let _w = s.writer.lock().await;
    let stats = match kind.as_str() {
        "ontology" => {
            let onto: Ontology = serde_json::from_slice(&bytes)
                .map_err(|e| ApiError::BadRequest(format!("ontology: {e}")))?;
            s.graph.check_ontology(&onto)?;
            s.store
                .append(&LogRecord::ontology(onto.clone()))
                .await
                .map_err(|e| ApiError::Store(e.to_string()))?;
            s.graph.extend_ontology(|target| {
                *target = onto;
                Ok(())
            })?;
            IngestStats {
                ontology_updates: 1,
                ..Default::default()
            }
        }
        "jsonl" | "ndjson" => {
            let tmp = persist_temp(&bytes, "jsonl").await?;
            let mut src = JsonlSource::open(tmp.path())
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            ingest_records_with(&mut src, &s.graph, Some(s.store.as_ref()), from_document())
                .await
                .map_err(ingest_api_error)?
        }
        "triples" => {
            let tmp = persist_temp(&bytes, "triples").await?;
            let mut src = TripleSource::open(tmp.path())
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            ingest_records_with(&mut src, &s.graph, Some(s.store.as_ref()), from_document())
                .await
                .map_err(ingest_api_error)?
        }
        "csv" => {
            let ty = concept_type
                .ok_or_else(|| ApiError::BadRequest("csv requires concept_type".into()))?;
            let tmp = persist_temp(&bytes, "csv").await?;
            let mut src = CsvSource::open(tmp.path(), ty)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            ingest_records_with(&mut src, &s.graph, Some(s.store.as_ref()), from_document())
                .await
                .map_err(ingest_api_error)?
        }
        "xlsx" => {
            let ty = concept_type
                .ok_or_else(|| ApiError::BadRequest("xlsx requires concept_type".into()))?;
            let tmp = persist_temp(&bytes, "xlsx").await?;
            let mut src = XlsxSource::open(tmp.path(), ty)
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            ingest_records_with(&mut src, &s.graph, Some(s.store.as_ref()), from_document())
                .await
                .map_err(ingest_api_error)?
        }
        "text" => {
            let ty = concept_type
                .ok_or_else(|| ApiError::BadRequest("text requires concept_type".into()))?;
            let stem = name_override.unwrap_or_else(|| {
                filename
                    .as_deref()
                    .map(std::path::Path::new)
                    .and_then(|p| p.file_stem().and_then(|s| s.to_str()))
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "uploaded".into())
            });
            // Buffer to a tempfile + reuse TextDocumentSource so we go through
            // exactly the same code path as the CLI.
            let dir = tempfile::tempdir().map_err(|e| ApiError::Store(e.to_string()))?;
            // Preserve the original extension so binary formats like .docx
            // are routed through their dedicated extractor in
            // TextDocumentSource instead of being decoded as raw bytes.
            let ext = filename
                .as_deref()
                .map(std::path::Path::new)
                .and_then(|p| p.extension().and_then(|e| e.to_str()))
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "txt".into());
            let path = dir.path().join(format!("{stem}.{ext}"));
            tokio::fs::write(&path, &bytes)
                .await
                .map_err(|e| ApiError::Store(e.to_string()))?;
            let mut src = TextDocumentSource::from_files(ty, [path]);
            ingest_records_with(&mut src, &s.graph, Some(s.store.as_ref()), from_document())
                .await
                .map_err(ingest_api_error)?
        }
        other => return Err(ApiError::BadRequest(format!("unknown kind: {other}"))),
    };

    s.index.reindex_all();

    let display_name = filename.clone().unwrap_or_else(|| format!("upload.{kind}"));
    let size = bytes.len() as u64;
    let rec = FileRecord {
        id: 0,
        name: display_name,
        size,
        kind: kind.clone(),
        status: "processed".into(),
        uploaded_at: now_ts(),
        concepts: stats.concepts,
        relations: stats.relations,
        ontology_updates: stats.ontology_updates,
        concept_type: concept_type_for_record,
    };
    let file = s.files.write().insert(rec);

    Ok(Json(UploadResponse {
        file_id: file.id,
        ingested: IngestSummary {
            concepts: stats.concepts,
            relations: stats.relations,
            ontology_updates: stats.ontology_updates,
        },
    }))
}

async fn persist_temp(bytes: &[u8], ext: &str) -> Result<tempfile::NamedTempFile, ApiError> {
    let tmp = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile()
        .map_err(|e| ApiError::Store(e.to_string()))?;
    tokio::fs::write(tmp.path(), bytes)
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(tmp)
}

#[derive(Serialize)]
struct UploadResponse {
    file_id: u64,
    ingested: IngestSummary,
}

#[derive(Serialize)]
struct IngestSummary {
    concepts: u64,
    relations: u64,
    ontology_updates: u64,
}

// ---------------------------------------------------------------------------
// New handlers: history / ontology gen / subgraph / export / files / queries
// / settings
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct StatsHistoryResponse {
    samples: Vec<StatsSample>,
}

async fn stats_history(State(s): State<AppState>) -> Json<StatsHistoryResponse> {
    Json(StatsHistoryResponse {
        samples: s.history.read().snapshot(),
    })
}

#[derive(Deserialize)]
struct GenerateOntologyRequest {
    description: String,
}

#[derive(Serialize)]
struct GenerateOntologyResponse {
    ontology: Ontology,
    model: String,
}

/// `POST /ontology/generate` — natural-language → ontology schema. The body
/// is `{description: "…"}`. The LLM selected in the settings store renders a
/// strict JSON document; this handler parses it. Malformed JSON surfaces a
/// 422 with the raw response so the UI can show it to the user.
async fn generate_ontology_handler(
    State(s): State<AppState>,
    Json(req): Json<GenerateOntologyRequest>,
) -> Result<Json<GenerateOntologyResponse>, ApiError> {
    if req.description.trim().is_empty() {
        return Err(ApiError::BadRequest("description must not be empty".into()));
    }
    let onto = s
        .pipeline
        .generate_ontology(&req.description)
        .await
        .map_err(|e| match e {
            OntologyGenError::Llm(e) => ApiError::Llm(e.to_string()),
            OntologyGenError::Parse { raw, error } => {
                ApiError::Unprocessable(format!("ontology JSON parse failed: {error}\nraw:\n{raw}"))
            }
        })?;
    Ok(Json(GenerateOntologyResponse {
        ontology: onto,
        model: "configured-llm".into(),
    }))
}

#[derive(Deserialize)]
struct GenerateRuleRequest {
    description: String,
    rule_type: String,
    #[serde(default)]
    applies_to: Vec<u64>,
}

#[derive(Serialize)]
struct GenerateRuleResponse {
    name: String,
    when: String,
    then: String,
    description: String,
    strict: bool,
}

/// `POST /rules/generate` — natural-language → rule fields. The caller
/// supplies the prompt, the rule type and the concept ids the rule will
/// scope to. The handler resolves those ids to concept names, invokes the
/// configured LLM, and returns the generated `name`/`when`/`then`/
/// `description`/`strict` fields. Malformed JSON surfaces a 422 with the
/// raw response so the UI can show it to the user.
async fn generate_rule_handler(
    State(s): State<AppState>,
    Json(req): Json<GenerateRuleRequest>,
) -> Result<Json<GenerateRuleResponse>, ApiError> {
    if req.description.trim().is_empty() {
        return Err(ApiError::BadRequest("description must not be empty".into()));
    }
    if req.rule_type.trim().is_empty() {
        return Err(ApiError::BadRequest("rule_type must not be empty".into()));
    }
    if req.applies_to.is_empty() {
        return Err(ApiError::BadRequest(
            "applies_to must contain at least one concept id".into(),
        ));
    }
    let mut concept_names = Vec::with_capacity(req.applies_to.len());
    for cid in &req.applies_to {
        let c = s.graph.get_concept(ConceptId(*cid))?;
        concept_names.push(c.name);
    }
    let generated: GeneratedRule = s
        .pipeline
        .generate_rule(&req.description, &req.rule_type, &concept_names)
        .await
        .map_err(|e| match e {
            OntologyGenError::Llm(e) => ApiError::Llm(e.to_string()),
            OntologyGenError::Parse { raw, error } => {
                ApiError::Unprocessable(format!("rule JSON parse failed: {error}\nraw:\n{raw}"))
            }
        })?;
    Ok(Json(GenerateRuleResponse {
        name: generated.name,
        when: generated.when,
        then: generated.then,
        description: generated.description,
        strict: generated.strict,
    }))
}

/// `PUT /ontology` — replace the ontology schema in place. The request body
/// is the full [`Ontology`] JSON. Useful after `/ontology/generate` accepts
/// the LLM output. Concepts and relations already in the graph are *not*
/// modified — validation will trip on any future edges incompatible with
/// the new schema.
async fn put_ontology(
    State(s): State<AppState>,
    Json(onto): Json<Ontology>,
) -> Result<Json<Ontology>, ApiError> {
    let _w = s.writer.lock().await;
    // Validate before journaling: a refused schema must never reach the
    // store, or the next replay fails on it.
    s.graph.check_ontology(&onto)?;
    s.store
        .append(&LogRecord::ontology(onto.clone()))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    s.graph.extend_ontology(|target| {
        *target = onto.clone();
        Ok(())
    })?;
    Ok(Json(onto))
}

#[derive(Deserialize, Default)]
struct SubgraphRequest {
    #[serde(default)]
    seed_concept_ids: Vec<u64>,
    #[serde(default)]
    seed_query: Option<String>,
    #[serde(default)]
    seed_concept_types: Vec<String>,
    #[serde(default = "default_subgraph_limit")]
    limit: usize,
    #[serde(default = "default_query_depth")]
    expansion_depth: u32,
    /// Link types to follow; empty = all but the excluded ones.
    #[serde(default)]
    relation_types: Vec<String>,
    /// Link types never followed (the page's "detail" links, by default).
    #[serde(default)]
    exclude_relation_types: Vec<String>,
    /// Cap on links, strongest first: what a page can draw.
    #[serde(default = "default_subgraph_max_edges")]
    max_edges: usize,
}

fn default_subgraph_limit() -> usize {
    200
}

fn default_subgraph_max_edges() -> usize {
    1_000
}

#[derive(Serialize)]
struct SubgraphResponse {
    subgraph: Subgraph,
}

/// `POST /subgraph` — fetch a bounded subgraph for the Graph View page.
///
/// Seeds can be supplied three ways (any combination):
/// * `seed_concept_ids` — explicit ConceptId list,
/// * `seed_query` — runs hybrid retrieval to find seeds (top-k = 8),
/// * `seed_concept_types` — pulls every concept of the given types
///   (capped at `limit`).
///
/// If no seeds are supplied, returns the first `limit` concepts in the
/// graph so the Graph View has something to render on first load.
async fn subgraph_handler(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<SubgraphRequest>,
) -> Result<Json<SubgraphResponse>, ApiError> {
    let who = visibility_for(&s, ctx.as_deref());
    let limit = req.limit.clamp(1, 2_000);

    // 1. Collect seed concept ids.
    let mut seeds: Vec<ConceptId> = req.seed_concept_ids.into_iter().map(ConceptId).collect();

    if let Some(q) = req.seed_query.as_ref().filter(|q| !q.trim().is_empty()) {
        let req = RetrievalRequest {
            visible: who.clone(),
            on_premises_domains: None,
            extra_context: None,
            client: None,
            before: None,
            exclude_inferences: false,
            query: q.clone(),
            top_k: 8,
            lexical_weight: 0.5,
            concept_types: req.seed_concept_types.clone(),
            expansion: TraversalSpec {
                max_depth: 0,
                max_nodes: 8,
                ..Default::default()
            },
        };
        let (scored, _) = s.index.retrieve(&req);
        for sc in scored {
            if !seeds.contains(&sc.id) {
                seeds.push(sc.id);
            }
        }
    }

    if seeds.is_empty() {
        // Use the per-type label index when types are constrained, otherwise
        // pull the first `limit` concepts from the global ordered index. In
        // both cases we never materialize the whole graph.
        if req.seed_concept_types.is_empty() {
            let (_, page) = s.graph.try_list_concepts_page_for(
                None,
                None,
                0,
                limit,
                false,
                true,
                who.as_ref(),
            )?;
            for c in page {
                seeds.push(c.id);
            }
        } else {
            // An equal share per type: ten types chosen show ten types,
            // not the first one filling the whole budget.
            let share = (limit / req.seed_concept_types.len()).max(1);
            'outer: for t in &req.seed_concept_types {
                let (_, page) = s.graph.try_list_concepts_page(
                    Some(t),
                    None,
                    0,
                    share.min(limit - seeds.len()),
                    false,
                    true,
                )?;
                for c in page {
                    seeds.push(c.id);
                    if seeds.len() >= limit {
                        break 'outer;
                    }
                }
            }
        }
    }

    let spec = TraversalSpec {
        max_depth: req.expansion_depth,
        concept_types: req.seed_concept_types,
        relation_types: req.relation_types,
        exclude_relation_types: req.exclude_relation_types,
        max_nodes: limit,
        max_edges: req.max_edges.clamp(1, 10_000),
        visible: who.clone(),
        ..Default::default()
    };
    let subgraph = s.graph.expand(&seeds, &spec);
    Ok(Json(SubgraphResponse { subgraph }))
}

/// `GET /export?format=jsonl` — stream the entire graph as newline-
/// delimited JSON records (`Ontology`, then every `Concept`, then every
/// `Relation`). Round-trips through `/upload kind=jsonl`. The response is
/// returned as `application/x-ndjson` so curl / fetch can dump it
/// straight to a file.
#[derive(Deserialize)]
struct ExportQuery {
    #[serde(default = "default_export_format")]
    format: String,
}

fn default_export_format() -> String {
    "jsonl".into()
}

async fn export_handler(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Query(q): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    // The export is the whole graph: for those who see the whole graph.
    if visibility_for(&s, ctx.as_deref()).is_some() {
        return Err(ApiError::Forbidden(
            "the export is for administrators".into(),
        ));
    }
    match q.format.as_str() {
        "jsonl" | "ndjson" => {
            // Write through a tempfile so we reuse the existing `JsonlSink`
            // adapter without duplicating its formatting logic.
            let tmp = tempfile::Builder::new()
                .suffix(".jsonl")
                .tempfile()
                .map_err(|e| ApiError::Store(e.to_string()))?;
            let mut sink = JsonlSink::create(tmp.path())
                .await
                .map_err(|e| ApiError::Store(e.to_string()))?;
            export_graph(&s.graph, &mut sink)
                .await
                .map_err(|e| ApiError::Store(e.to_string()))?;
            let bytes = tokio::fs::read(tmp.path())
                .await
                .map_err(|e| ApiError::Store(e.to_string()))?;
            let mut resp = (
                StatusCode::OK,
                [(
                    axum::http::header::CONTENT_TYPE.to_string(),
                    "application/x-ndjson".to_string(),
                )],
                bytes,
            )
                .into_response();
            resp.headers_mut().insert(
                axum::http::header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"ontology.jsonl\""),
            );
            Ok(resp)
        }
        "json" => {
            // Compact JSON snapshot: ontology + concepts + relations.
            let body = serde_json::json!({
                "ontology": s.graph.ontology(),
                "concepts": s.graph.try_all_concepts()?,
                "relations": s.graph.all_relations(),
            });
            Ok(Json(body).into_response())
        }
        other => Err(ApiError::BadRequest(format!("unknown format: {other}"))),
    }
}

// ---- Files registry --------------------------------------------------------

#[derive(Serialize)]
struct ListFilesResponse {
    files: Vec<FileRecord>,
}

async fn list_files(State(s): State<AppState>) -> Json<ListFilesResponse> {
    Json(ListFilesResponse {
        files: s.files.read().list(),
    })
}

async fn get_file(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<FileRecord>, ApiError> {
    s.files
        .read()
        .get(id)
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("file {id}")))
}

async fn delete_file(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    if s.files.write().remove(id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("file {id}")))
    }
}

// ---- Saved queries ---------------------------------------------------------

#[derive(Deserialize)]
struct CreateQueryRequest {
    name: String,
    query: String,
    #[serde(default = "default_query_top_k")]
    top_k: usize,
    #[serde(default = "default_query_lex_w")]
    lexical_weight: f32,
    #[serde(default)]
    concept_types: Vec<String>,
    #[serde(default = "default_query_depth")]
    expansion_depth: u32,
}

#[derive(Serialize)]
struct ListQueriesResponse {
    queries: Vec<SavedQuery>,
}

async fn list_queries(State(s): State<AppState>) -> Json<ListQueriesResponse> {
    Json(ListQueriesResponse {
        queries: s.queries.read().list(),
    })
}

async fn create_query(
    State(s): State<AppState>,
    Json(req): Json<CreateQueryRequest>,
) -> Result<Json<SavedQuery>, ApiError> {
    if req.name.trim().is_empty() {
        return Err(ApiError::BadRequest("query name is required".into()));
    }
    let q = SavedQuery {
        id: 0,
        name: req.name,
        query: req.query,
        top_k: req.top_k,
        lexical_weight: req.lexical_weight,
        concept_types: req.concept_types,
        expansion_depth: req.expansion_depth,
        created_at: now_ts(),
        last_run_at: None,
    };
    Ok(Json(s.queries.write().insert(q)))
}

async fn get_query(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<SavedQuery>, ApiError> {
    s.queries
        .read()
        .get(id)
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("query {id}")))
}

async fn update_query(
    State(s): State<AppState>,
    Path(id): Path<u64>,
    Json(patch): Json<SavedQueryPatch>,
) -> Result<Json<SavedQuery>, ApiError> {
    s.queries
        .write()
        .update(id, patch)
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("query {id}")))
}

async fn delete_query(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    if s.queries.write().remove(id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("query {id}")))
    }
}

/// `POST /queries/:id/run` — execute the saved query through the same
/// RAG pipeline `/ask` uses and return the full answer. Updates the
/// `last_run_at` timestamp as a side effect.
async fn run_query(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<RagAnswer>, ApiError> {
    let q = s
        .queries
        .read()
        .get(id)
        .ok_or_else(|| ApiError::NotFound(format!("query {id}")))?;
    let req = RetrievalRequest {
        visible: None,
        on_premises_domains: None,
        extra_context: None,
        client: None,
        before: None,
        exclude_inferences: !s.settings.read().ai.use_inferences,
        query: q.query.clone(),
        top_k: q.top_k,
        lexical_weight: q.lexical_weight,
        concept_types: q.concept_types.clone(),
        expansion: TraversalSpec {
            max_depth: q.expansion_depth,
            ..Default::default()
        },
    };
    let ans = s
        .pipeline
        .answer_with(req)
        .await
        .map_err(|e| ApiError::Llm(e.to_string()))?;
    s.queries.write().touch_run(id);
    Ok(Json(ans))
}

// ---- Settings --------------------------------------------------------------

async fn get_settings(State(s): State<AppState>) -> Json<serde_json::Value> {
    Json(settings_view(&s.settings.read()))
}

async fn patch_settings(State(s): State<AppState>, Json(patch): Json<SettingsPatch>) -> Response {
    let mut current = s.settings.write();
    if let Some(sg) = patch.signin {
        if let Err(message) = current.signin.apply(sg) {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": message })),
            )
                .into_response();
        }
    }
    if let Some(r) = patch.retrieval {
        if let Some(v) = r.top_k {
            current.retrieval.top_k = v;
        }
        if let Some(v) = r.lexical_weight {
            current.retrieval.lexical_weight = v;
        }
        if let Some(v) = r.expansion_depth {
            current.retrieval.expansion_depth = v;
        }
    }
    if let Some(a) = patch.ai {
        if let Some(v) = a.use_inferences {
            current.ai.use_inferences = v;
        }
    }
    if let Some(u) = patch.ui {
        if let Some(v) = u.theme {
            current.ui.theme = v;
        }
        if let Some(v) = u.graph_layout {
            current.ui.graph_layout = v;
        }
    }
    if let Some(l) = patch.llm {
        let llm = &mut current.llm;
        if let Some(v) = l.active_provider {
            llm.active_provider = v;
        }
        if let Some(v) = l.on_premises_domains {
            llm.on_premises_domains = v
                .into_iter()
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty())
                .collect();
        }
        if let Some(v) = l.on_premises_provider {
            llm.on_premises_provider = v.trim().to_string();
        }
        if let Some(v) = l.openai_api_key {
            llm.openai_api_key_hint = key_hint(&v);
            llm.openai_api_key = v;
        }
        if let Some(v) = l.openai_base_url {
            llm.openai_base_url = v;
        }
        if let Some(v) = l.openai_model {
            llm.openai_model = v;
        }
        if let Some(v) = l.anthropic_api_key {
            llm.anthropic_api_key_hint = key_hint(&v);
            llm.anthropic_api_key = v;
        }
        if let Some(v) = l.anthropic_base_url {
            llm.anthropic_base_url = v;
        }
        if let Some(v) = l.anthropic_model {
            llm.anthropic_model = v;
        }
        if let Some(v) = l.infomaniak_api_key {
            llm.infomaniak_api_key_hint = key_hint(&v);
            llm.infomaniak_api_key = v;
        }
        if let Some(v) = l.infomaniak_product_id {
            llm.infomaniak_product_id = v.trim().to_string();
        }
        if let Some(v) = l.infomaniak_base_url {
            llm.infomaniak_base_url = v.trim().to_string();
        }
        if let Some(v) = l.infomaniak_model {
            llm.infomaniak_model = v;
        }
        if let Some(v) = l.temperature {
            llm.temperature = v;
        }
        if let Some(v) = l.embedding_provider {
            llm.embedding_provider = v.trim().to_string();
        }
        if let Some(v) = l.embedding_model {
            llm.embedding_model = v.trim().to_string();
        }
        if let Some(v) = l.max_tokens {
            llm.max_tokens = v;
        }
    }
    if let Some(o) = patch.ocr {
        let ocr = &mut current.ocr;
        if let Some(v) = o.provider {
            ocr.provider = v;
        }
        if let Some(v) = o.auto_fallback {
            ocr.auto_fallback = v;
        }
        if let Some(v) = o.min_text_threshold {
            ocr.min_text_threshold = v;
        }
        if let Some(v) = o.tesseract_languages {
            ocr.tesseract_languages = v;
        }
        if let Some(v) = o.google_api_key {
            ocr.google_api_key_hint = key_hint(&v);
            ocr.google_api_key = v;
        }
    }
    let snapshot = current.clone();
    drop(current);
    if let Some(path) = s.settings_path.as_ref() {
        if let Err(e) = persist_settings(path, &snapshot) {
            tracing::warn!(error = %e, path = %path.display(), "failed to persist settings");
        }
    }
    Json(settings_view(&snapshot)).into_response()
}

// ---- OCR engine status ----------------------------------------------------

#[derive(Debug, Serialize)]
struct OcrEngineProbe {
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    ocrmypdf_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tesseract_version: Option<String>,
    ghostscript_available: bool,
}

#[derive(Debug, Serialize)]
struct GoogleVisionProbe {
    configured: bool,
    auth: &'static str,
}

#[derive(Debug, Serialize)]
struct OcrStatusResponse {
    tesseract: OcrEngineProbe,
    google_vision: GoogleVisionProbe,
}

fn probe_version(cmd: &str, arg: &str) -> Option<String> {
    let out = std::process::Command::new(cmd).arg(arg).output().ok()?;
    if !out.status.success() && out.stdout.is_empty() && out.stderr.is_empty() {
        return None;
    }
    let combined = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).to_string()
    } else {
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    let first = combined.lines().next().unwrap_or("").trim().to_string();
    // Strip a leading binary name to keep just the version token.
    let v = first
        .split_whitespace()
        .find(|t| {
            t.chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        })
        .map(|s| s.to_string())
        .unwrap_or(first);
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

fn probe_ghostscript() -> bool {
    let candidates = if cfg!(windows) {
        &["gswin64c", "gswin32c", "gs"][..]
    } else {
        &["gs"][..]
    };
    candidates
        .iter()
        .any(|c| probe_version(c, "--version").is_some())
}

async fn get_ocr_status(State(s): State<AppState>) -> Json<OcrStatusResponse> {
    let ocrmypdf_version = probe_version("ocrmypdf", "--version");
    let tesseract_version = probe_version("tesseract", "--version");
    let ghostscript_available = probe_ghostscript();
    let tesseract_available = tesseract_version.is_some();
    let google_configured = !s.settings.read().ocr.google_api_key.is_empty();
    Json(OcrStatusResponse {
        tesseract: OcrEngineProbe {
            available: tesseract_available,
            ocrmypdf_version,
            tesseract_version,
            ghostscript_available,
        },
        google_vision: GoogleVisionProbe {
            configured: google_configured,
            auth: "API key",
        },
    })
}

// ---- LLM provider resolution, connection test & model discovery ----------

/// Wire dialect spoken by a provider endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderKind {
    /// OpenAI `chat/completions` shape — OpenAI, Infomaniak AI Tools, and any
    /// other OpenAI-compatible gateway.
    OpenAiCompatible,
    /// Anthropic Messages API.
    Anthropic,
}

/// Everything needed to reach one provider, after the stored settings and the
/// per-request overrides have been merged.
#[derive(Debug, Clone)]
pub(crate) struct ProviderCreds {
    pub(crate) api_key: String,
    /// API root, already product-scoped for Infomaniak. Combine with
    /// [`v1_api_url`] to build a concrete endpoint.
    pub(crate) base_url: String,
    /// Selected model. Empty is legal here — listing the catalogue is how a
    /// user finds a model to select — but not in [`model_for`].
    pub(crate) model: String,
    pub(crate) kind: ProviderKind,
    /// Resolved provider name, for responses and error messages.
    pub(crate) provider: String,
}

impl ProviderCreds {
    /// Hash of the fields that shape a client, so [`SettingsRoutedModel`] can
    /// tell "same configuration" from "reconfigured" without keeping its own
    /// copy of the API key around.
    fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.provider.hash(&mut h);
        self.base_url.hash(&mut h);
        self.model.hash(&mut h);
        self.api_key.hash(&mut h);
        h.finish()
    }
}

/// Per-request provider overrides, merged over the stored settings and
/// **never persisted**.
///
/// This is what lets the UI test a key, discover a product id or list models
/// before the user commits to saving anything; without it the frontend had to
/// PATCH a half-filled form first, quietly making unvalidated config live.
#[derive(Debug, Default, Deserialize)]
pub struct LlmOverrides {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// Provider actually in force: an explicit override wins over
/// `settings.llm.active_provider`, and both fall back to `"default"` — the
/// LLM the server booted with.
pub(crate) fn effective_provider(llm: &LlmSettings, ov: &LlmOverrides) -> String {
    let explicit = ov.provider.as_deref().unwrap_or_default().trim();
    if !explicit.is_empty() && explicit != "default" {
        return explicit.to_string();
    }
    let active = llm.active_provider.trim();
    if active.is_empty() {
        "default".to_string()
    } else {
        active.to_string()
    }
}

/// Take the override when it carries a value, else the stored setting. Both
/// sides are trimmed, so a field holding only spaces counts as unset.
fn pick(stored: &str, override_value: &Option<String>) -> String {
    override_value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(stored.trim())
        .to_string()
}

pub(crate) fn resolve_provider_creds(
    llm: &LlmSettings,
    ov: &LlmOverrides,
) -> Result<ProviderCreds, String> {
    let provider = effective_provider(llm, ov);
    match provider.as_str() {
        "openai" => {
            let api_key = pick(&llm.openai_api_key, &ov.api_key);
            if api_key.is_empty() {
                return Err("Clé API OpenAI manquante — saisissez-la dans Settings.".into());
            }
            let mut base_url = pick(&llm.openai_base_url, &ov.base_url);
            if base_url.is_empty() {
                base_url = "https://api.openai.com".to_string();
            }
            Ok(ProviderCreds {
                api_key,
                base_url,
                model: pick(&llm.openai_model, &ov.model),
                kind: ProviderKind::OpenAiCompatible,
                provider,
            })
        }
        "anthropic" => {
            let api_key = pick(&llm.anthropic_api_key, &ov.api_key);
            if api_key.is_empty() {
                return Err("Clé API Anthropic manquante — saisissez-la dans Settings.".into());
            }
            let mut base_url = pick(&llm.anthropic_base_url, &ov.base_url);
            if base_url.is_empty() {
                base_url = "https://api.anthropic.com".to_string();
            }
            Ok(ProviderCreds {
                api_key,
                base_url,
                model: pick(&llm.anthropic_model, &ov.model),
                kind: ProviderKind::Anthropic,
                provider,
            })
        }
        "infomaniak" => {
            let api_key = pick(&llm.infomaniak_api_key, &ov.api_key);
            if api_key.is_empty() {
                return Err("Clé API Infomaniak manquante — saisissez-la dans Settings.".into());
            }
            // The root is derived from the product id. An explicit base URL
            // stays available as an escape hatch (staging hosts, proxies).
            let mut base_url = pick(&llm.infomaniak_base_url, &ov.base_url);
            if base_url.is_empty() {
                let product_id = pick(&llm.infomaniak_product_id, &ov.product_id);
                if product_id.is_empty() {
                    return Err(
                        "Product ID Infomaniak manquant — utilisez « Détecter » pour le récupérer."
                            .into(),
                    );
                }
                base_url = infomaniak_base_url(&product_id);
            }
            Ok(ProviderCreds {
                api_key,
                base_url,
                model: pick(&llm.infomaniak_model, &ov.model),
                kind: ProviderKind::OpenAiCompatible,
                provider,
            })
        }
        "default" => Err(
            "Aucun fournisseur LLM actif — choisissez-en un dans Settings puis appliquez.".into(),
        ),
        other => Err(format!("Fournisseur inconnu : {other}")),
    }
}

/// Build a live LLM client from the stored settings plus per-request
/// overrides.
///
/// The only place that turns configuration into a client: `/ask`,
/// `/ask/stream` and `/ingest/analyze` all route through it, so applying a
/// provider/model in the UI takes effect everywhere at once, without a
/// restart.
pub(crate) fn model_for(
    llm: &LlmSettings,
    ov: &LlmOverrides,
) -> Result<Arc<dyn LanguageModel>, String> {
    client_from_creds(resolve_provider_creds(llm, ov)?)
}

/// Instantiate the client for already-resolved credentials.
///
/// A model name is mandatory here even though it is optional in
/// [`resolve_provider_creds`]: listing a catalogue legitimately happens before
/// a model is chosen, but generating without one would send `"model": ""`
/// upstream and come back as an opaque provider error.
fn client_from_creds(creds: ProviderCreds) -> Result<Arc<dyn LanguageModel>, String> {
    if creds.model.is_empty() {
        return Err(format!(
            "Aucun modèle sélectionné pour {} — chargez la liste des modèles et choisissez-en un.",
            creds.provider
        ));
    }
    match creds.kind {
        ProviderKind::Anthropic => Ok(Arc::new(
            AnthropicModel::new(creds.api_key)
                .with_base_url(creds.base_url)
                .with_model(creds.model),
        )),
        ProviderKind::OpenAiCompatible => Ok(Arc::new(
            OpenAiModel::new(creds.api_key)
                .with_base_url(creds.base_url)
                .with_model(creds.model),
        )),
    }
}

/// A [`LanguageModel`] that resolves the provider from the live settings on
/// **every call**, falling back to `fallback` while the active provider is
/// `"default"`.
///
/// This is what makes "Apply" in the UI reach `/ask` and `/ask/stream`:
/// [`RagPipeline`] holds one `Arc<dyn LanguageModel>` bound at startup, so
/// without this indirection a provider or model change stayed invisible until
/// the process restarted.
///
/// The built client is cached behind its config fingerprint. Rebuilding per
/// call would hand every question a fresh `reqwest` connection pool — a new
/// TLS handshake each time — while never rebuilding would defeat the point.
pub struct SettingsRoutedModel {
    settings: Arc<PlRwLock<Settings>>,
    fallback: Arc<dyn LanguageModel>,
    /// Two slots: the configured provider and the on-premises one.
    cached: PlMutex<[CachedModel; 2]>,
}

/// A built client behind its configuration fingerprint.
type CachedModel = Option<(u64, Arc<dyn LanguageModel>)>;

impl SettingsRoutedModel {
    /// `settings` must be the same handle the `/settings` handlers write to —
    /// [`AppState::assemble`] hands it over for exactly this.
    ///
    /// `fallback` serves requests while no provider is configured; `ontology
    /// serve` passes `EchoModel` so an unconfigured server still answers
    /// deterministically instead of erroring.
    pub fn new(settings: Arc<PlRwLock<Settings>>, fallback: Arc<dyn LanguageModel>) -> Self {
        Self {
            settings,
            fallback,
            cached: PlMutex::new([None, None]),
        }
    }

    /// Client for the configuration in force right now; for a question
    /// that must stay on the premises, the on-premises provider or a
    /// refusal — never the configured one.
    fn current(&self, on_premises_only: bool) -> Result<Arc<dyn LanguageModel>, LlmError> {
        let llm = self.settings.read().llm.clone();
        let mut ov = LlmOverrides::default();
        if on_premises_only {
            if llm.on_premises_provider.trim().is_empty() {
                return Err(LlmError::Config(
                    "this question touches a domain that must not leave the premises and no on-premises provider is configured (Settings → on_premises_provider)".into(),
                ));
            }
            ov.provider = Some(llm.on_premises_provider.trim().to_string());
        } else if effective_provider(&llm, &ov) == "default" {
            return Ok(self.fallback.clone());
        }
        let creds = resolve_provider_creds(&llm, &ov).map_err(LlmError::Config)?;
        let fingerprint = creds.fingerprint();

        let mut cached = self.cached.lock();
        let slot = &mut cached[usize::from(on_premises_only)];
        if let Some((known, model)) = slot.as_ref() {
            if *known == fingerprint {
                return Ok(model.clone());
            }
        }
        let model = client_from_creds(creds).map_err(LlmError::Config)?;
        *slot = Some((fingerprint, model.clone()));
        Ok(model)
    }
}

#[async_trait::async_trait]
impl LanguageModel for SettingsRoutedModel {
    async fn generate(&self, req: &LlmRequest) -> Result<LlmResponse, LlmError> {
        self.current(req.on_premises_only)?.generate(req).await
    }

    async fn generate_stream(&self, req: &LlmRequest) -> Result<LlmStream, LlmError> {
        self.current(req.on_premises_only)?
            .generate_stream(req)
            .await
    }
}

/// Outcome of resolving the persisted provider configuration.
///
/// Three-way on purpose: "nothing configured" is a normal state whose answer
/// is caller-specific — the server keeps its boot-time fallback, the CLI uses
/// `EchoModel` — whereas "configured but unusable" is a user error worth
/// reporting instead of silently downgrading to an echo.
pub enum ConfiguredModel {
    /// No provider selected; the caller's own fallback applies.
    NotConfigured,
    /// Client built from the stored credentials.
    Ready(Arc<dyn LanguageModel>),
    /// A provider is selected but its configuration is incomplete. The
    /// payload is a message meant for the user.
    Invalid(String),
}

/// The embedding provider of the settings as credentials, without a
/// request: `Err` when none is chosen, no model is named, the key is
/// missing, or the provider has no embeddings API. `ov` lets a probe use
/// values not saved yet (the form's provider and model).
pub(crate) fn embedding_creds(
    llm: &LlmSettings,
    ov: Option<&LlmOverrides>,
) -> Result<ProviderCreds, String> {
    let provider = ov
        .and_then(|o| o.provider.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| llm.embedding_provider.trim());
    if provider.is_empty() || provider == "none" {
        return Err("embeddings: no provider chosen (Réglages › Vecteurs de recherche)".into());
    }
    let model = ov
        .and_then(|o| o.model.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| llm.embedding_model.trim());
    if model.is_empty() {
        return Err(format!("embeddings: no model chosen for {provider}"));
    }
    let ov = LlmOverrides {
        provider: Some(provider.to_string()),
        model: Some(model.to_string()),
        api_key: ov.and_then(|o| o.api_key.clone()),
        base_url: ov.and_then(|o| o.base_url.clone()),
        product_id: ov.and_then(|o| o.product_id.clone()),
    };
    let creds = resolve_provider_creds(llm, &ov).map_err(|e| format!("embeddings: {e}"))?;
    if !matches!(creds.kind, ProviderKind::OpenAiCompatible) {
        return Err(format!(
            "embeddings: {} has no embeddings API",
            creds.provider
        ));
    }
    Ok(creds)
}

/// Where the vectors of the embedder called `name` are cached:
/// `<data>/embeddings/<name>.bin`, the system's temporary folder without
/// a data folder.
pub(crate) fn embedding_cache_path(data_dir: Option<&std::path::Path>, name: &str) -> PathBuf {
    let file: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    data_dir
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("ontology"))
        .join("embeddings")
        .join(format!("{file}.bin"))
}

/// The embedder the settings select, as a start may have it without a
/// request: `None` for the built-in one; otherwise the provider's client
/// over the cache its vectors were written to, batches offline — a sheet
/// the cache does not know scores by its words until Réglages ›
/// « Calculer les vecteurs » (`POST /index/vectors`). `Err` when the
/// settings name a provider but no vectors were computed yet, or the
/// configuration is incomplete: said at start, and the built-in one serves.
pub fn configured_embedder(
    settings: &Settings,
    data_dir: Option<&std::path::Path>,
) -> Result<Option<Arc<dyn ontology_index::Embedder>>, String> {
    let llm = &settings.llm;
    let provider = llm.embedding_provider.trim();
    if provider.is_empty() || provider == "none" {
        return Ok(None);
    }
    let creds = embedding_creds(llm, None)?;
    let name = ontology_rag::RemoteEmbedder::name_for(&creds.model, &creds.base_url);
    let path = embedding_cache_path(data_dir, &name);
    let Some((_, dim)) = ontology_index::CachedEmbedder::header(&path) else {
        return Err(format!(
            "embeddings: no vectors computed yet for {name} — Réglages › Vecteurs de recherche › Calculer les vecteurs"
        ));
    };
    let remote =
        ontology_rag::RemoteEmbedder::lazy(creds.api_key, creds.base_url, creds.model, dim)
            .map_err(|e| e.to_string())?;
    let cached = ontology_index::CachedEmbedder::open(Arc::new(remote), path);
    cached.set_batches_online(false);
    Ok(Some(Arc::new(cached)))
}

fn prune_embedding_caches(keep: &std::path::Path) {
    let Some(dir) = keep.parent() else {
        return;
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for p in rd.filter_map(Result::ok).map(|e| e.path()) {
        if p != keep && p.extension().is_some_and(|x| x == "bin") {
            match std::fs::remove_file(&p) {
                Ok(()) => {
                    tracing::info!(file = %p.display(), "removed the embedding cache of another model")
                }
                Err(e) => {
                    tracing::warn!(file = %p.display(), error = %e, "embedding cache not removed")
                }
            }
        }
    }
}

/// Resolve the LLM the given settings select, for callers outside the HTTP
/// layer. `ov` applies per-invocation overrides (the CLI's `--model`) and is
/// never persisted.
pub fn configured_model(settings: &Settings, ov: &LlmOverrides) -> ConfiguredModel {
    if effective_provider(&settings.llm, ov) == "default" {
        return ConfiguredModel::NotConfigured;
    }
    match model_for(&settings.llm, ov) {
        Ok(model) => ConfiguredModel::Ready(model),
        Err(message) => ConfiguredModel::Invalid(message),
    }
}

/// Short-timeout client for the control-plane calls below (model catalogue,
/// connection test, product discovery). Completions go through the clients in
/// `ontology-rag`, which carry their own retry policy.
fn control_plane_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// GET `url` with the auth headers `kind` expects, returning decoded JSON or
/// a message fit to show a user.
async fn get_provider_json(
    url: &str,
    api_key: &str,
    kind: ProviderKind,
) -> Result<serde_json::Value, String> {
    let client = control_plane_client();
    let req = match kind {
        ProviderKind::Anthropic => client
            .get(url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01"),
        ProviderKind::OpenAiCompatible => client.get(url).bearer_auth(api_key),
    };
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "HTTP {status}: {}",
            body.chars().take(200).collect::<String>()
        ));
    }
    resp.json().await.map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
struct LlmTestResponse {
    ok: bool,
    /// Provider actually tested, once overrides and settings are resolved.
    provider: String,
    /// Endpoint that was called. Echoed back so a 404 or 401 is diagnosable
    /// from the UI alone; it carries no secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// `POST /settings/llm/test` — probe the provider's model catalogue with the
/// merged config. Credentials in the body are used as-is and never persisted.
async fn test_llm_connection(
    State(s): State<AppState>,
    Json(ov): Json<LlmOverrides>,
) -> Json<LlmTestResponse> {
    let llm = s.settings.read().llm.clone();
    let creds = match resolve_provider_creds(&llm, &ov) {
        Ok(c) => c,
        Err(error) => {
            return Json(LlmTestResponse {
                ok: false,
                provider: effective_provider(&llm, &ov),
                endpoint: None,
                model: None,
                error: Some(error),
            })
        }
    };
    let endpoint = v1_api_url(&creds.base_url, "models");
    match get_provider_json(&endpoint, &creds.api_key, creds.kind).await {
        Ok(_) => Json(LlmTestResponse {
            ok: true,
            provider: creds.provider,
            endpoint: Some(endpoint),
            model: if creds.model.is_empty() {
                None
            } else {
                Some(creds.model)
            },
            error: None,
        }),
        Err(error) => Json(LlmTestResponse {
            ok: false,
            provider: creds.provider,
            endpoint: Some(endpoint),
            model: None,
            error: Some(error),
        }),
    }
}

/// One entry of a provider's model catalogue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LlmModelInfo {
    /// Value to send as `model` in a completion request.
    pub id: String,
    /// Display label; equals `id` unless the provider ships a nicer name.
    pub label: String,
    /// Context window advertised by the provider, when it advertises one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u32>,
    /// Provider-declared family, passed through verbatim — Infomaniak uses it
    /// to separate `llm` from image/audio products. Deliberately not filtered
    /// server-side: a kind we have never seen must not silently vanish.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Provider flagged the model as beta.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub beta: bool,
}

/// Parse a model catalogue from either wire shape.
///
/// * OpenAI-compatible (`GET {base}/v1/models`):
///   `{"data":[{"id":"gpt-4o","object":"model"}]}` — `id` is the string a
///   completion request expects.
/// * Infomaniak's account catalogue (`GET /1/ai/models`):
///   `{"result":"success","data":[{"id":57064,"name":"mixtral","type":"llm",
///   "max_token_input":32000,"meta":{"is_beta":false}}]}` — there `id` is a
///   numeric database key and **`name`** is the value to send, so reading
///   `id` as a string (what this endpoint used to do) returns an empty list.
///
/// Rows with no usable name are skipped, duplicate ids collapse, and the
/// result is sorted by label so the picker order is stable across calls.
fn parse_model_catalogue(v: &serde_json::Value) -> Vec<LlmModelInfo> {
    let rows = match v.get("data").and_then(|d| d.as_array()) {
        Some(rows) => rows,
        None => return Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let id = match row
            .get("id")
            .and_then(|i| i.as_str())
            .or_else(|| row.get("name").and_then(|n| n.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => id.to_string(),
            None => continue,
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let label = row
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|n| !n.is_empty() && *n != id.as_str())
            .map(|n| format!("{n} ({id})"))
            .unwrap_or_else(|| id.clone());
        let max_input_tokens = ["max_token_input", "max_input_tokens", "context_length"]
            .iter()
            .find_map(|k| row.get(*k).and_then(|v| v.as_u64()))
            .and_then(|v| u32::try_from(v).ok());
        let kind = row
            .get("type")
            .and_then(|t| t.as_str())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let beta = row
            .get("meta")
            .and_then(|m| m.get("is_beta"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        out.push(LlmModelInfo {
            id,
            label,
            max_input_tokens,
            kind,
            beta,
        });
    }
    out.sort_by_key(|m| m.label.to_lowercase());
    out
}

#[derive(Debug, Deserialize)]
struct LlmModelsQuery {
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Serialize)]
struct LlmModelsResponse {
    models: Vec<LlmModelInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// `GET /settings/llm/models?provider=…` — catalogue for the stored config.
async fn list_llm_models(
    State(s): State<AppState>,
    Query(q): Query<LlmModelsQuery>,
) -> Json<LlmModelsResponse> {
    let ov = LlmOverrides {
        provider: q.provider,
        ..Default::default()
    };
    Json(fetch_models(&s, &ov).await)
}

/// `POST /settings/llm/models` — same, but with unsaved credentials in the
/// body so the picker can be populated before anything is stored.
async fn list_llm_models_with_overrides(
    State(s): State<AppState>,
    Json(ov): Json<LlmOverrides>,
) -> Json<LlmModelsResponse> {
    Json(fetch_models(&s, &ov).await)
}

async fn fetch_models(s: &AppState, ov: &LlmOverrides) -> LlmModelsResponse {
    let llm = s.settings.read().llm.clone();
    let creds = match resolve_provider_creds(&llm, ov) {
        Ok(c) => c,
        Err(error) => {
            return LlmModelsResponse {
                models: Vec::new(),
                endpoint: None,
                error: Some(error),
            }
        }
    };
    let endpoint = v1_api_url(&creds.base_url, "models");
    match get_provider_json(&endpoint, &creds.api_key, creds.kind).await {
        Ok(v) => LlmModelsResponse {
            models: parse_model_catalogue(&v),
            endpoint: Some(endpoint),
            error: None,
        },
        Err(error) => LlmModelsResponse {
            models: Vec::new(),
            endpoint: Some(endpoint),
            error: Some(error),
        },
    }
}

/// Account-level AI Tools endpoint listing the products a token can reach.
/// Not product-scoped, so it cannot be derived from the provider base URL.
const INFOMANIAK_PRODUCTS_URL: &str = "https://api.infomaniak.com/1/ai";

#[derive(Debug, Default, Deserialize)]
pub struct InfomaniakProductsRequest {
    /// Token to probe with; falls back to the stored Infomaniak key. Carried
    /// in the body, never in a query string, so it stays out of access logs.
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InfomaniakProduct {
    pub product_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Serialize)]
struct InfomaniakProductsResponse {
    products: Vec<InfomaniakProduct>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Parse `GET /1/ai`. Rows carry the id under `product_id` or `id`, as a
/// number or a string depending on the endpoint version, so both are read.
fn parse_infomaniak_products(v: &serde_json::Value) -> Vec<InfomaniakProduct> {
    let rows = match v.get("data").and_then(|d| d.as_array()) {
        Some(rows) => rows,
        None => return Vec::new(),
    };
    rows.iter()
        .filter_map(|row| {
            let product_id = ["product_id", "id"]
                .iter()
                .find_map(|k| match row.get(*k) {
                    Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                        Some(s.trim().to_string())
                    }
                    Some(serde_json::Value::Number(n)) => Some(n.to_string()),
                    _ => None,
                })?;
            let name = ["name", "customer_name", "label"]
                .iter()
                .find_map(|k| row.get(*k).and_then(|n| n.as_str()))
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_string);
            Some(InfomaniakProduct { product_id, name })
        })
        .collect()
}

/// `POST /settings/llm/infomaniak/products` — resolve the AI Tools product
/// id(s) a token can reach, so nobody has to hunt for it in the Infomaniak
/// manager and paste it by hand.
async fn list_infomaniak_products(
    State(s): State<AppState>,
    Json(req): Json<InfomaniakProductsRequest>,
) -> Json<InfomaniakProductsResponse> {
    let stored = s.settings.read().llm.infomaniak_api_key.clone();
    let api_key = pick(&stored, &req.api_key);
    if api_key.is_empty() {
        return Json(InfomaniakProductsResponse {
            products: Vec::new(),
            error: Some("Clé API Infomaniak manquante — saisissez-la d'abord.".into()),
        });
    }
    match get_provider_json(
        INFOMANIAK_PRODUCTS_URL,
        &api_key,
        ProviderKind::OpenAiCompatible,
    )
    .await
    {
        Ok(v) => {
            let products = parse_infomaniak_products(&v);
            let error = if products.is_empty() {
                Some(
                    "Aucun produit AI Tools sur ce compte — vérifiez que le token porte le scope « ai-tools »."
                        .into(),
                )
            } else {
                None
            };
            Json(InfomaniakProductsResponse { products, error })
        }
        Err(error) => Json(InfomaniakProductsResponse {
            products: Vec::new(),
            error: Some(error),
        }),
    }
}

// ---------------------------------------------------------------------------
// Feedback handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateFeedbackRequest {
    #[serde(default = "default_feedback_kind")]
    kind: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    screenshot: Option<String>,
    #[serde(default)]
    frontend_logs: String,
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    reporter_email: Option<String>,
}

fn default_feedback_kind() -> String {
    "bug".into()
}

async fn create_feedback(
    State(s): State<AppState>,
    Json(req): Json<CreateFeedbackRequest>,
) -> Result<Json<Feedback>, ApiError> {
    if req.title.trim().is_empty() {
        return Err(ApiError::BadRequest("title must not be empty".into()));
    }
    let backend_logs = snapshot_recent_logs(200).join("\n");
    let fb = Feedback {
        id: 0,
        created_at: 0,
        kind: req.kind,
        title: req.title,
        description: req.description,
        screenshot: req.screenshot,
        frontend_logs: req.frontend_logs,
        backend_logs,
        user_agent: req.user_agent,
        url: req.url,
        reporter_email: req.reporter_email,
    };
    let stored = s.feedbacks.write().insert(fb);
    Ok(Json(stored))
}

async fn list_feedbacks(State(s): State<AppState>) -> Json<Vec<Feedback>> {
    Json(s.feedbacks.read().list())
}

async fn delete_feedback(
    State(s): State<AppState>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    if s.feedbacks.write().remove(id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("feedback {id}")))
    }
}

#[derive(Debug, Deserialize)]
struct LogsTailQuery {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct LogsTailResponse {
    lines: Vec<String>,
}

async fn logs_tail(Query(q): Query<LogsTailQuery>) -> Json<LogsTailResponse> {
    let limit = q.limit.unwrap_or(200).min(RECENT_LOGS_CAPACITY);
    Json(LogsTailResponse {
        lines: snapshot_recent_logs(limit),
    })
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("graph: {0}")]
    Graph(#[from] ontology_graph::GraphError),
    #[error("store: {0}")]
    Store(String),
    #[error("llm: {0}")]
    Llm(String),
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("unprocessable: {0}")]
    Unprocessable(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("too large: {0}")]
    TooLarge(String),
}

/// A form that could not be read: past the route's cap it is a 413, as
/// for any other body; anything else is the client's malformed form.
impl From<axum::extract::multipart::MultipartError> for ApiError {
    fn from(e: axum::extract::multipart::MultipartError) -> Self {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::TooLarge(e.body_text())
        } else {
            ApiError::BadRequest(format!("multipart: {e}"))
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, msg) = match &self {
            ApiError::Graph(ontology_graph::GraphError::MissingRequiredProperty { .. })
            | ApiError::Graph(ontology_graph::GraphError::DisjointTypeViolation { .. })
            | ApiError::Graph(ontology_graph::GraphError::CardinalityViolation { .. }) => {
                (StatusCode::UNPROCESSABLE_ENTITY, self.to_string())
            }
            ApiError::Graph(ontology_graph::GraphError::PayloadUnavailable(..)) => {
                (StatusCode::INTERNAL_SERVER_ERROR, self.to_string())
            }
            ApiError::Graph(_) => (StatusCode::BAD_REQUEST, self.to_string()),
            ApiError::Store(_) => (StatusCode::INTERNAL_SERVER_ERROR, self.to_string()),
            ApiError::Forbidden(_) => (StatusCode::FORBIDDEN, self.to_string()),
            ApiError::TooLarge(_) => (StatusCode::PAYLOAD_TOO_LARGE, self.to_string()),
            ApiError::Llm(_) => (StatusCode::BAD_GATEWAY, self.to_string()),
            ApiError::BadRequest(_) => (StatusCode::BAD_REQUEST, self.to_string()),
            ApiError::NotFound(_) => (StatusCode::NOT_FOUND, self.to_string()),
            ApiError::Unprocessable(_) => (StatusCode::UNPROCESSABLE_ENTITY, self.to_string()),
        };
        (status, Json(ErrorBody { error: msg })).into_response()
    }
}

// ---------------------------------------------------------------------------
// Unit tests: provider resolution, catalogue parsing, redaction, migration
// ---------------------------------------------------------------------------

#[cfg(test)]
mod provider_tests {
    #[test]
    fn embedding_caches_of_other_models_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let emb = dir.path().join("embeddings");
        std::fs::create_dir_all(&emb).unwrap();
        for n in ["old_model.bin", "current.bin", "notes.txt"] {
            std::fs::write(emb.join(n), b"x").unwrap();
        }
        super::prune_embedding_caches(&emb.join("current.bin"));
        let mut left: Vec<String> = std::fs::read_dir(&emb)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["current.bin", "notes.txt"]);
        // A cache directory that does not exist yet is not an error.
        super::prune_embedding_caches(&dir.path().join("nowhere").join("x.bin"));
    }

    use super::*;
    use serde_json::json;

    fn infomaniak_settings() -> LlmSettings {
        LlmSettings {
            active_provider: "infomaniak".into(),
            infomaniak_api_key: "tok-abcd".into(),
            infomaniak_product_id: "101112".into(),
            infomaniak_model: "mixtral".into(),
            ..Default::default()
        }
    }

    // -- effective_provider -------------------------------------------------

    #[test]
    fn override_provider_beats_active_provider() {
        let llm = infomaniak_settings();
        let ov = LlmOverrides {
            provider: Some("openai".into()),
            ..Default::default()
        };
        assert_eq!(effective_provider(&llm, &ov), "openai");
    }

    #[test]
    fn blank_or_default_override_falls_back_to_active_provider() {
        let llm = infomaniak_settings();
        for probe in [
            None,
            Some("".to_string()),
            Some("  ".to_string()),
            Some("default".to_string()),
        ] {
            let ov = LlmOverrides {
                provider: probe.clone(),
                ..Default::default()
            };
            assert_eq!(
                effective_provider(&llm, &ov),
                "infomaniak",
                "probe {probe:?} should defer to active_provider"
            );
        }
    }

    #[test]
    fn empty_active_provider_reads_as_default() {
        let llm = LlmSettings {
            active_provider: String::new(),
            ..Default::default()
        };
        assert_eq!(
            effective_provider(&llm, &LlmOverrides::default()),
            "default"
        );
    }

    // -- resolve_provider_creds --------------------------------------------

    #[test]
    fn infomaniak_base_url_is_derived_from_the_product_id() {
        let creds =
            resolve_provider_creds(&infomaniak_settings(), &LlmOverrides::default()).unwrap();
        assert_eq!(
            creds.base_url,
            "https://api.infomaniak.com/2/ai/101112/openai/v1"
        );
        assert_eq!(creds.kind, ProviderKind::OpenAiCompatible);
        assert_eq!(creds.model, "mixtral");
        // And the endpoint the control plane derives from it:
        assert_eq!(
            v1_api_url(&creds.base_url, "models"),
            "https://api.infomaniak.com/2/ai/101112/openai/v1/models"
        );
    }

    #[test]
    fn infomaniak_without_a_product_id_is_a_clear_error() {
        let llm = LlmSettings {
            infomaniak_product_id: String::new(),
            ..infomaniak_settings()
        };
        let err = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap_err();
        assert!(err.contains("Product ID"), "unhelpful error: {err}");
    }

    #[test]
    fn infomaniak_without_a_key_is_a_clear_error() {
        let llm = LlmSettings {
            infomaniak_api_key: String::new(),
            ..infomaniak_settings()
        };
        let err = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap_err();
        assert!(err.contains("Infomaniak"), "unhelpful error: {err}");
    }

    #[test]
    fn explicit_base_url_overrides_the_derived_one() {
        let llm = LlmSettings {
            infomaniak_base_url: "https://staging.example.test/openai/v1".into(),
            ..infomaniak_settings()
        };
        let creds = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap();
        assert_eq!(creds.base_url, "https://staging.example.test/openai/v1");
    }

    #[test]
    fn request_overrides_win_over_stored_settings() {
        let ov = LlmOverrides {
            api_key: Some("tok-fresh".into()),
            product_id: Some("999".into()),
            model: Some("granite".into()),
            ..Default::default()
        };
        let llm = LlmSettings {
            infomaniak_product_id: String::new(),
            ..infomaniak_settings()
        };
        let creds = resolve_provider_creds(&llm, &ov).unwrap();
        assert_eq!(creds.api_key, "tok-fresh");
        assert_eq!(creds.model, "granite");
        assert_eq!(
            creds.base_url,
            "https://api.infomaniak.com/2/ai/999/openai/v1"
        );
    }

    #[test]
    fn whitespace_only_override_does_not_shadow_a_stored_value() {
        let ov = LlmOverrides {
            api_key: Some("   ".into()),
            ..Default::default()
        };
        let creds = resolve_provider_creds(&infomaniak_settings(), &ov).unwrap();
        assert_eq!(creds.api_key, "tok-abcd");
    }

    #[test]
    fn openai_and_anthropic_defaults_carry_no_duplicate_v1() {
        let llm = LlmSettings {
            active_provider: "openai".into(),
            openai_api_key: "sk-x".into(),
            ..Default::default()
        };
        let creds = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap();
        assert_eq!(
            v1_api_url(&creds.base_url, "models"),
            "https://api.openai.com/v1/models"
        );

        let llm = LlmSettings {
            active_provider: "anthropic".into(),
            anthropic_api_key: "sk-ant".into(),
            // A user who pasted the documented "with /v1" spelling must not
            // end up on /v1/v1/models.
            anthropic_base_url: "https://api.anthropic.com/v1".into(),
            ..Default::default()
        };
        let creds = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap();
        assert_eq!(creds.kind, ProviderKind::Anthropic);
        assert_eq!(
            v1_api_url(&creds.base_url, "models"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn default_provider_and_unknown_provider_are_distinct_errors() {
        let llm = LlmSettings::default();
        let err = resolve_provider_creds(&llm, &LlmOverrides::default()).unwrap_err();
        assert!(err.contains("Aucun fournisseur"), "got: {err}");

        let ov = LlmOverrides {
            provider: Some("mistral".into()),
            ..Default::default()
        };
        let err = resolve_provider_creds(&llm, &ov).unwrap_err();
        assert!(err.contains("mistral"), "got: {err}");
    }

    // -- model_for ---------------------------------------------------------

    #[test]
    fn model_for_refuses_to_build_a_client_without_a_model() {
        let llm = LlmSettings {
            infomaniak_model: String::new(),
            ..infomaniak_settings()
        };
        // Arc<dyn LanguageModel> is not Debug, so unwrap_err() is unavailable.
        let err = match model_for(&llm, &LlmOverrides::default()) {
            Err(e) => e,
            Ok(_) => panic!("expected a missing-model error, got a client"),
        };
        assert!(err.contains("Aucun modèle"), "got: {err}");
    }

    #[test]
    fn configured_embedder_is_none_by_default_and_names_what_is_missing() {
        let settings = Settings::default();
        assert!(configured_embedder(&settings, None).unwrap().is_none());

        let mut s = Settings {
            llm: infomaniak_settings(),
            ..Settings::default()
        };
        s.llm.embedding_provider = "infomaniak".into();
        let err = configured_embedder(&s, None)
            .err()
            .expect("no model chosen");
        assert!(err.contains("no model"), "{err}");

        s.llm.embedding_model = "bge-m3".into();
        s.llm.embedding_provider = "anthropic".into();
        s.llm.anthropic_api_key = "sk-ant".into();
        let err = configured_embedder(&s, None)
            .err()
            .expect("no embeddings API");
        assert!(err.contains("no embeddings API"), "{err}");

        // A provider nobody answers for is this error, not a silent index.
        s.llm.embedding_provider = "openai".into();
        s.llm.openai_api_key = "sk".into();
        s.llm.openai_base_url = "http://127.0.0.1:1".into();
        let err = configured_embedder(&s, None).err().expect("unreachable");
        assert!(err.starts_with("embeddings:"), "{err}");
    }

    #[test]
    fn model_for_builds_a_client_for_a_complete_config() {
        assert!(model_for(&infomaniak_settings(), &LlmOverrides::default()).is_ok());
    }

    // -- parse_model_catalogue --------------------------------------------

    #[test]
    fn parses_the_openai_catalogue_shape() {
        let v = json!({
            "object": "list",
            "data": [
                { "id": "gpt-4o", "object": "model" },
                { "id": "gpt-4o-mini", "object": "model" }
            ]
        });
        let models = parse_model_catalogue(&v);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-4o");
        assert_eq!(models[0].label, "gpt-4o");
        assert_eq!(models[0].max_input_tokens, None);
        assert!(!models[0].beta);
    }

    #[test]
    fn parses_the_infomaniak_catalogue_where_id_is_numeric() {
        // The regression this pins: reading `id` as a string here yields an
        // empty list, because the model name lives in `name`.
        let v = json!({
            "result": "success",
            "data": [
                {
                    "id": 57064,
                    "name": "mixtral",
                    "type": "llm",
                    "max_token_input": 32000,
                    "meta": { "is_beta": false, "is_coder": false }
                },
                {
                    "id": 57065,
                    "name": "granite",
                    "type": "llm",
                    "max_token_input": 8192,
                    "meta": { "is_beta": true }
                }
            ]
        });
        let models = parse_model_catalogue(&v);
        assert_eq!(models.len(), 2);

        let granite = &models[0];
        assert_eq!(granite.id, "granite");
        assert_eq!(granite.label, "granite");
        assert_eq!(granite.max_input_tokens, Some(8192));
        assert_eq!(granite.kind.as_deref(), Some("llm"));
        assert!(granite.beta);

        let mixtral = &models[1];
        assert_eq!(mixtral.id, "mixtral");
        assert_eq!(mixtral.max_input_tokens, Some(32000));
        assert!(!mixtral.beta);
    }

    #[test]
    fn catalogue_keeps_non_llm_kinds_visible_rather_than_dropping_them() {
        let v = json!({ "data": [ { "id": 1, "name": "whisper", "type": "transcription" } ] });
        let models = parse_model_catalogue(&v);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].kind.as_deref(), Some("transcription"));
    }

    #[test]
    fn catalogue_skips_unusable_rows_and_dedups() {
        let v = json!({
            "data": [
                { "object": "model" },
                { "id": "  " },
                { "id": "gpt-4o" },
                { "id": "gpt-4o" }
            ]
        });
        let models = parse_model_catalogue(&v);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-4o");
    }

    #[test]
    fn catalogue_labels_a_distinct_display_name_with_its_id() {
        let v = json!({ "data": [ { "id": "llama-3.3-70b", "name": "Llama 3.3 70B" } ] });
        let models = parse_model_catalogue(&v);
        assert_eq!(models[0].id, "llama-3.3-70b");
        assert_eq!(models[0].label, "Llama 3.3 70B (llama-3.3-70b)");
    }

    #[test]
    fn catalogue_is_empty_when_data_is_missing_or_not_an_array() {
        assert!(parse_model_catalogue(&json!({})).is_empty());
        assert!(parse_model_catalogue(&json!({ "data": "nope" })).is_empty());
    }

    #[test]
    fn catalogue_is_sorted_case_insensitively_by_label() {
        let v = json!({ "data": [ { "id": "zeta" }, { "id": "Alpha" }, { "id": "beta" } ] });
        let labels: Vec<_> = parse_model_catalogue(&v)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(labels, vec!["Alpha", "beta", "zeta"]);
    }

    // -- parse_infomaniak_products ----------------------------------------

    #[test]
    fn parses_products_with_numeric_and_string_ids() {
        let v = json!({
            "result": "success",
            "data": [
                { "product_id": 101112, "name": "AI Tools" },
                { "id": "202122" }
            ]
        });
        let products = parse_infomaniak_products(&v);
        assert_eq!(
            products,
            vec![
                InfomaniakProduct {
                    product_id: "101112".into(),
                    name: Some("AI Tools".into())
                },
                InfomaniakProduct {
                    product_id: "202122".into(),
                    name: None
                },
            ]
        );
    }

    #[test]
    fn products_skip_rows_without_an_id() {
        let v = json!({ "data": [ { "name": "orphan" } ] });
        assert!(parse_infomaniak_products(&v).is_empty());
    }

    // -- redaction ---------------------------------------------------------

    #[test]
    fn settings_view_strips_every_secret_but_keeps_hints_and_limits() {
        let mut settings = Settings::default();
        settings.llm.openai_api_key = "sk-openai-1234".into();
        settings.llm.anthropic_api_key = "sk-ant-5678".into();
        settings.llm.infomaniak_api_key = "tok-info-9012".into();
        settings.ocr.google_api_key = "goog-3456".into();
        settings.llm.refresh_key_hints();
        settings.ocr.refresh_key_hints();

        let view = settings_view(&settings);
        let flat = view.to_string();
        for secret in [
            "sk-openai-1234",
            "sk-ant-5678",
            "tok-info-9012",
            "goog-3456",
        ] {
            assert!(!flat.contains(secret), "secret leaked in {flat}");
        }
        assert!(view["llm"].get("openai_api_key").is_none());
        assert_eq!(view["llm"]["openai_api_key_hint"], "sk-...1234");
        assert_eq!(view["llm"]["infomaniak_api_key_hint"], "tok...9012");
        assert_eq!(view["ocr"]["google_api_key_hint"], "goo...3456");
        // Non-secret fields whose names flirt with the suffix list survive.
        assert_eq!(view["llm"]["max_tokens"], 1000);
    }

    #[test]
    fn redaction_reaches_nested_objects_and_arrays() {
        let mut v = json!({
            "outer": { "some_api_key": "x", "keep": 1 },
            "list": [ { "auth_token": "y", "keep": 2 } ]
        });
        redact_secrets(&mut v);
        assert!(v["outer"].get("some_api_key").is_none());
        assert_eq!(v["outer"]["keep"], 1);
        assert!(v["list"][0].get("auth_token").is_none());
        assert_eq!(v["list"][0]["keep"], 2);
    }

    // -- persistence round-trip & migration -------------------------------

    #[test]
    fn secrets_survive_a_serialize_deserialize_round_trip() {
        let mut settings = Settings::default();
        settings.llm.infomaniak_api_key = "tok-info-9012".into();
        settings.ocr.google_api_key = "goog-3456".into();

        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.llm.infomaniak_api_key, "tok-info-9012");
        assert_eq!(back.ocr.google_api_key, "goog-3456");
    }

    #[test]
    fn a_settings_file_from_an_older_build_still_loads() {
        // No `infomaniak_product_id`, no `ocr` block, no `ui` block: every
        // absent field must fall back to its default instead of failing the
        // whole parse and wiping the stored credentials.
        let raw = r#"{
            "retrieval": { "top_k": 12 },
            "llm": { "active_provider": "infomaniak", "infomaniak_api_key": "tok-old" }
        }"#;
        let loaded: Settings = serde_json::from_str(raw).unwrap();
        assert_eq!(loaded.retrieval.top_k, 12);
        assert_eq!(loaded.retrieval.lexical_weight, 0.5);
        assert_eq!(loaded.ui.theme, "light");
        assert_eq!(loaded.llm.infomaniak_api_key, "tok-old");
        assert_eq!(loaded.llm.infomaniak_product_id, "");
        assert_eq!(loaded.ocr.provider, "tesseract");
    }

    #[test]
    fn migrate_clears_the_dead_infomaniak_base_url_and_rebuilds_hints() {
        let mut settings = Settings::default();
        settings.llm.infomaniak_base_url = "https://api.infomaniak.com/1/ai/".into();
        settings.llm.infomaniak_api_key = "tok-info-9012".into();
        settings.llm.infomaniak_api_key_hint.clear();

        settings.migrate();

        assert_eq!(settings.llm.infomaniak_base_url, "");
        assert_eq!(settings.llm.infomaniak_api_key_hint, "tok...9012");
    }

    #[test]
    fn migrate_leaves_a_user_supplied_base_url_alone() {
        let mut settings = Settings::default();
        settings.llm.infomaniak_base_url = "https://staging.example.test/openai/v1".into();
        settings.migrate();
        assert_eq!(
            settings.llm.infomaniak_base_url,
            "https://staging.example.test/openai/v1"
        );
    }

    // -- SettingsRoutedModel ----------------------------------------------
    //
    // No test here reaches the network, and none needs to: routing is checked
    // by identity against the fallback client, and the one case that does call
    // generate() fails on validation before a request is dispatched. The
    // 127.0.0.1:1 base URL is a tripwire — if resolution ever started
    // dispatching where it should not, the test would hang on a refused
    // connection instead of passing.

    fn routed(settings: Settings) -> (Arc<PlRwLock<Settings>>, SettingsRoutedModel) {
        let shared = Arc::new(PlRwLock::new(settings));
        let model = SettingsRoutedModel::new(shared.clone(), Arc::new(ontology_rag::EchoModel));
        (shared, model)
    }

    /// Provider fully configured against a port nothing listens on.
    fn unreachable_infomaniak() -> Settings {
        let mut settings = Settings::default();
        settings.llm.active_provider = "infomaniak".into();
        settings.llm.infomaniak_api_key = "tok-abcd".into();
        settings.llm.infomaniak_base_url = "http://127.0.0.1:1/v1".into();
        settings.llm.infomaniak_model = "mixtral".into();
        settings
    }

    fn ping() -> LlmRequest {
        LlmRequest {
            messages: vec![ontology_rag::Message::user("hi")],
            max_tokens: 8,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn routed_model_delegates_to_the_fallback_while_no_provider_is_configured() {
        let (_shared, model) = routed(Settings::default());
        let resp = model.generate(&ping()).await.unwrap();
        assert_eq!(resp.content, "[echo] hi");
    }

    #[test]
    fn routed_model_picks_up_an_applied_provider_without_a_restart() {
        let (shared, model) = routed(Settings::default());
        // Unconfigured: the fallback itself, not a copy of it.
        let before = model.current(false).unwrap();
        assert!(
            Arc::ptr_eq(&before, &model.fallback),
            "an unconfigured server should answer from the fallback"
        );

        // Exactly what PATCH /settings does to the shared store.
        *shared.write() = unreachable_infomaniak();

        let after = model.current(false).unwrap();
        assert!(
            !Arc::ptr_eq(&after, &model.fallback),
            "provider change ignored: still routing to the fallback"
        );
    }

    #[tokio::test]
    async fn routed_model_reports_a_misconfiguration_as_config_not_upstream() {
        let mut settings = unreachable_infomaniak();
        settings.llm.infomaniak_model.clear();
        let (_shared, model) = routed(settings);

        let err = match model.generate(&ping()).await {
            Err(e) => e,
            Ok(r) => panic!("expected a config error, got {r:?}"),
        };
        assert!(matches!(err, LlmError::Config(_)), "got {err:?}");
    }

    #[test]
    fn routed_model_reuses_its_client_until_the_config_changes() {
        let (shared, model) = routed(unreachable_infomaniak());

        let first = model.current(false).unwrap();
        let second = model.current(false).unwrap();
        assert!(
            Arc::ptr_eq(&first, &second),
            "client rebuilt for an unchanged configuration"
        );

        shared.write().llm.infomaniak_model = "granite".into();
        let third = model.current(false).unwrap();
        assert!(
            !Arc::ptr_eq(&first, &third),
            "client reused across a model change"
        );
    }

    #[test]
    fn fingerprint_changes_with_every_field_that_shapes_a_client() {
        let base =
            resolve_provider_creds(&infomaniak_settings(), &LlmOverrides::default()).unwrap();
        let reference = base.fingerprint();

        for mutate in [
            (|c: &mut ProviderCreds| c.api_key = "other".into()) as fn(&mut ProviderCreds),
            |c: &mut ProviderCreds| c.base_url = "http://other.test/v1".into(),
            |c: &mut ProviderCreds| c.model = "other".into(),
            |c: &mut ProviderCreds| c.provider = "openai".into(),
        ] {
            let mut altered = base.clone();
            mutate(&mut altered);
            assert_ne!(
                altered.fingerprint(),
                reference,
                "fingerprint blind to a change that shapes the client"
            );
        }
    }
}
