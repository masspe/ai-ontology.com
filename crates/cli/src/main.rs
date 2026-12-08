// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use ontology_graph::{Ontology, OntologyGraph};
use ontology_index::{HybridIndex, RetrievalRequest};
use ontology_io::{
    export_graph, ingest_records, ingest_records_with, CsvSource, IngestOptions, JsonlSink,
    JsonlSource, TextDocumentSource, TripleSource, XlsxSource, XrefSource,
};
use ontology_rag::{EchoModel, LanguageModel, RagPipeline};
use ontology_server::{
    configured_embedder, configured_model, AppState, ConfiguredModel, LlmOverrides, Settings,
    SettingsRoutedModel,
};
use ontology_storage::{
    legacy_present, migrate_legacy, store_dir_for, MemoryStore, SegmentStore, Store,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::{fmt, EnvFilter};

mod bench;
mod xref_stats;

#[derive(Parser, Debug)]
#[command(name = "ontology", version, about = "Ontology graph + RAG CLI")]
struct Cli {
    /// Persistent data directory. Omit for an ephemeral in-memory store.
    #[arg(long, global = true)]
    data: Option<PathBuf>,

    /// Settings file holding the LLM provider configuration and API keys.
    /// Defaults to `<data>/settings.json`, or `./.ontology/settings.json`
    /// when there is no data directory.
    #[arg(long, global = true)]
    settings: Option<PathBuf>,

    /// What to do when the store's estimated memory exceeds the budget
    /// (STORAGE.md §8.1): `strict` refuses to start, naming the required
    /// and available figures; `adaptive` loads the domains that fit and
    /// reports the rest. `--ns` on `serve` always wins over the choice.
    #[arg(
        long,
        global = true,
        env = "ONTOLOGY_MEMORY_MODE",
        value_enum,
        default_value_t = MemoryModeArg::Adaptive
    )]
    memory_mode: MemoryModeArg,

    /// Share of the available memory (cgroup limit, else free memory) the
    /// graph may use in P0; a finite number in (0, 1].
    #[arg(
        long,
        global = true,
        env = "ONTOLOGY_HEAP_FRACTION",
        default_value_t = 0.6,
        value_parser = parse_heap_fraction
    )]
    heap_fraction: f64,

    /// Explicit memory budget in MiB; overrides detection and the fraction.
    #[arg(long, global = true, env = "ONTOLOGY_MEMORY_BUDGET_MB")]
    memory_budget_mb: Option<u64>,

    /// Memory tier of the loaded domains (STORAGE.md §8.2). `auto`: the
    /// plan decides (adaptive mode may put a domain in P1 when only its
    /// payloads exceed the budget); `p0`: everything in memory; `p1`:
    /// every concept payload stays on disk and is read back on demand.
    #[arg(
        long,
        global = true,
        env = "ONTOLOGY_TIER",
        value_enum,
        default_value_t = TierArg::Auto
    )]
    tier: TierArg,

    #[command(subcommand)]
    cmd: Cmd,
}

/// `--memory-mode`, validated by clap before any file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum MemoryModeArg {
    /// Refuse to start when the estimate exceeds the budget (R17).
    Strict,
    /// Load the domains that fit under a hard limit; report the rest.
    Adaptive,
}

impl From<MemoryModeArg> for ontology_storage::MemoryMode {
    fn from(m: MemoryModeArg) -> Self {
        match m {
            MemoryModeArg::Strict => Self::Strict,
            MemoryModeArg::Adaptive => Self::Adaptive,
        }
    }
}

/// `--tier`, validated by clap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum TierArg {
    Auto,
    P0,
    P1,
}

/// `--heap-fraction`: a finite number in (0, 1]. Anything else is refused
/// at parse time rather than silently clamped (R17).
fn parse_heap_fraction(s: &str) -> std::result::Result<f64, String> {
    let f: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("`{s}` is not a number"))?;
    if !f.is_finite() || f <= 0.0 || f > 1.0 {
        return Err(format!("`{s}` is not in (0, 1]"));
    }
    Ok(f)
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Ingest data from a file or directory.
    ///
    /// Format is inferred from the path's extension:
    /// - `.jsonl` / `.ndjson` — tagged Records (Concept / Relation / Ontology / NamedRelation).
    /// - `.triples` / `.txt`  — `Type:Name predicate Type:Name` lines.
    /// - `.csv`               — concept rows; requires `--csv-type`.
    /// - `.xlsx` / `.xls` / `.ods` — concept rows; requires `--xlsx-type`.
    /// - `-`                   — read JSONL from stdin.
    /// - directory             — every regular file becomes a Concept whose
    ///   description is the file's text. Requires `--text-type` and accepts
    ///   `--text-ext` (default: `txt,md`).
    Ingest {
        /// Optional path to an ontology JSON file applied before records.
        #[arg(long)]
        ontology: Option<PathBuf>,
        /// For CSV inputs: the concept type to assign every row.
        #[arg(long)]
        csv_type: Option<String>,
        /// For XLSX/XLS/ODS inputs: the concept type to assign every row.
        #[arg(long)]
        xlsx_type: Option<String>,
        /// For directory inputs: the concept type to assign each text file.
        #[arg(long)]
        text_type: Option<String>,
        /// File extensions (comma-separated, no dot) to pick up when
        /// ingesting a directory. Default: `txt,md`.
        #[arg(long, default_value = "txt,md")]
        text_ext: String,
        /// Text documents longer than this many characters are split into
        /// `<Type>Fragment` concepts linked by `fragment_of`; 0 keeps each
        /// document whole.
        #[arg(long, default_value_t = ontology_io::DEFAULT_CHUNK_CHARS)]
        chunk_chars: usize,
        /// The path holds Progress OpenEdge `*.xref.xml` files: import them
        /// as the `erp` model (programs, tables, fields and their links).
        #[arg(long, conflicts_with = "abl")]
        xref: bool,
        /// With `--xref`: compile root(s) stripped from paths (repeatable).
        #[arg(long, requires = "xref")]
        xref_root: Vec<String>,
        /// With `--xref` or `--abl`: after the import, delete what the
        /// files no longer say — the programs (or screens) whose file is
        /// gone, and the links a recompile dropped. Refused when a file
        /// failed to parse, or when more than a quarter of a type's sheets
        /// would go (another `--xref-root`?): see `--sync-force`.
        #[arg(long)]
        sync: bool,
        /// With `--sync`: delete however many sheets the files no longer say.
        #[arg(long, requires = "sync")]
        sync_force: bool,
        /// The path is the root of Progress ABL sources (.p, .w, .i): add
        /// what the cross-reference lacks — table-to-table joins and the
        /// screens' titles and tabs. Run after `--xref`.
        #[arg(long)]
        abl: bool,
        /// The path is a Progress data-definition dump (`.df`) of one
        /// database: table and field labels, types, keys, triggers.
        /// Needs `--df-db`. Run after `--xref`.
        #[arg(long, conflicts_with_all = ["xref", "abl"], requires = "df_db")]
        df: bool,
        /// With `--df`: the database the dump describes (`appdb`, `secdb`, …).
        #[arg(long)]
        df_db: Option<String>,
        /// The path is a folder of documents (HTML, text, Markdown) about
        /// the sheets of this type — user help pages about screens, READMEs
        /// about modules. Each file's text becomes the sheet's
        /// `--doc-property`, its title and first lines the description.
        #[arg(long, value_name = "TYPE", conflicts_with_all = ["xref", "abl", "df", "text_type"])]
        doc_for: Option<String>,
        /// With `--doc-for`: a regex whose first group, found in the
        /// document's title or else its file name, is the sheet's name
        /// (default: the file name is).
        #[arg(long, requires = "doc_for")]
        doc_key: Option<String>,
        /// With `--doc-for`: the type a document about no known sheet
        /// becomes (default: counted and skipped).
        #[arg(long, requires = "doc_for")]
        doc_fallback_type: Option<String>,
        /// With `--doc-for`: the property that holds the document's text.
        #[arg(long, default_value = "doc", requires = "doc_for")]
        doc_property: String,
        path: PathBuf,
    },
    /// Print summary statistics.
    Stats,
    /// Run a retrieval-only query and print the ranked seeds + subgraph.
    Retrieve {
        query: String,
        #[arg(long, default_value_t = 8)]
        top_k: usize,
        #[arg(long, default_value_t = 2)]
        depth: u32,
    },
    /// Run the full RAG pipeline against the configured provider.
    ///
    /// The provider and its API key come from the settings file (see
    /// `--settings`), which the web UI writes; no environment variable is
    /// read. With nothing configured the EchoModel answers, so this still
    /// works offline.
    Ask {
        query: String,
        #[arg(long, default_value_t = 8)]
        top_k: usize,
        #[arg(long, default_value_t = 2)]
        depth: u32,
        /// Use this model for this run only, instead of the configured one.
        /// Not written back to the settings file.
        #[arg(long)]
        model: Option<String>,
    },
    /// Kept for compatibility: every acknowledged write is already durable
    /// in the segment store, so this is a no-op.
    Snapshot,
    /// Compact the store: rewrite every stream from the live graph so
    /// superseded and deleted records disappear (whole-store compaction,
    /// STORAGE.md §5). The report is logged at `info`. No-op for the
    /// in-memory store.
    Compact {
        /// Also switch the payload codec of the whole store (`json` or
        /// `postcard`, STORAGE.md §7.1): every record is rewritten in it
        /// and later appends use it. Omit to keep the current codec.
        #[arg(long)]
        codec: Option<String>,
    },
    /// Start over: remove every concept, relation, rule, action and the
    /// schema from the store, durably. Refused while a server holds the
    /// store (LOCK). Irreversible; `settings.json` is kept.
    Reset,
    /// Benchmarks (`STORAGE.md` §7.7-7.8): generate a large store,
    /// time hydration, appends, queries and compaction. Requires `--data`.
    Bench {
        #[command(subcommand)]
        cmd: bench::BenchCmd,
        /// Print one JSON object instead of the human-readable table.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Migrate a legacy `graph.log` / `graph.snap` in `--data` into the
    /// segment store under `<data>/store/`. Runs automatically on startup
    /// when a legacy log is found and no store exists yet; this command
    /// only makes the step explicit and prints the report.
    Migrate,
    /// Export the entire graph as a JSONL stream of tagged records.
    Export { path: PathBuf },
    /// Copy the store to a directory (MANIFEST and segments, in the
    /// store's layout). Sealed segments already there are skipped, so a
    /// repeated backup to the same place is incremental. Needs the store:
    /// while a server holds it, call `POST /backup` on the server instead
    /// (`serve --backup-dir`).
    Backup { dest: PathBuf },
    /// Rebuild `<data>/store` from a backup directory: copied to a staging
    /// directory, opened and replayed in full, then moved into place.
    /// Refuses when `<data>/store` exists. Small files next to the store
    /// (`settings.json`, `users.json`, `jwt.secret`) are not part of a
    /// backup: copy them yourself.
    Restore { src: PathBuf },
    /// Find a shortest path between two named concepts.
    Path {
        #[arg(long)]
        from_type: String,
        #[arg(long)]
        from_name: String,
        #[arg(long)]
        to_type: String,
        #[arg(long)]
        to_name: String,
        #[arg(long, default_value_t = 6)]
        max_depth: u32,
    },
    /// Parse a directory of Progress OpenEdge `*.xref.xml` files and print
    /// what an import would produce (programs, tables, fields, links,
    /// unresolved RUN targets), without writing anything. Needs no store.
    XrefStats {
        /// Directory (searched recursively) or a single `.xref.xml` file.
        path: PathBuf,
        /// Compile root(s) to strip from paths, so `D:\App\ERP\pr\x.p` and
        /// `pr/x.p` are one program. Repeatable.
        #[arg(long)]
        root: Vec<String>,
        /// Parser threads. Default: the number of cores.
        #[arg(long)]
        threads: Option<usize>,
        /// How many unresolved RUN targets and top tables to list.
        #[arg(long, default_value_t = 30)]
        top: usize,
    },
    /// Measure retrieval against real questions: a JSONL file of
    /// `{"question": "…", "expect": [{"type": "Screen", "name": "gl100"}]}`
    /// lines; a question passes when one expected sheet is in the top-k.
    /// Prints each rank or miss and the pass count; exits 1 below `--min`.
    Eval {
        questions: PathBuf,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
        /// Minimum share of questions that must pass (0 = report only).
        #[arg(long, default_value_t = 0.0)]
        min: f32,
        /// Weight of the lexical score against the vector score (0..=1).
        #[arg(long, default_value_t = 0.5)]
        lexical_weight: f32,
    },
    /// Link the sheets of some types to the sheets their text names: a
    /// ticket or a help page that says `gl100` or `gl/w-gl100.w` gets a
    /// `mentions_<from>_<to>` link to that screen or program, weighted by
    /// how often. Reads the description and text properties; runs again
    /// without writing what is already there.
    LinkMentions {
        /// Types whose text is read (comma-separated).
        #[arg(long, value_delimiter = ',', required = true)]
        from: Vec<String>,
        /// Types whose names are looked for (comma-separated).
        #[arg(long, value_delimiter = ',', required = true)]
        to: Vec<String>,
    },
    /// Re-seal the secrets of the settings file (provider keys, …) with a
    /// fresh master key and replace `master.key`. Back the data directory
    /// up first; refused while `ONTOLOGY_MASTER_KEY` is set.
    RotateKey,
    /// Check the audit log's hash chain: every line follows the one
    /// before and is unaltered. Exit 1 at the first broken line.
    AuditVerify {
        /// The log (default: `<data>/audit.jsonl`).
        #[arg(long)]
        audit_log: Option<PathBuf>,
    },
    /// Container health probe: GET `url`, exit 0 on a 2xx, 1 otherwise. The
    /// runtime image has no curl; this needs no dependency either.
    Healthcheck {
        #[arg(default_value = "http://127.0.0.1:5000/healthz")]
        url: String,
    },
    /// Run the HTTP server.
    Serve {
        #[arg(long, default_value = "127.0.0.1:5000")]
        bind: String,
        /// Optional bearer token. When set, every route except /healthz
        /// requires `Authorization: Bearer <token>`. Reads from the env
        /// var named here, NOT the literal value, so the secret never
        /// appears in process listings or shell history.
        #[arg(long)]
        auth_env: Option<String>,
        /// Name of the env var holding the shared HS256 JWT secret used to
        /// validate user tokens issued by the companion `auth-server`.
        /// When set, the API accepts `Authorization: Bearer <jwt>` signed
        /// with that secret (iss=ai-ontology, aud=web). Can be combined
        /// with `--auth-env` for service-to-service callers.
        #[arg(long)]
        jwt_secret_env: Option<String>,
        /// Required `iss` claim. Defaults to `ai-ontology`.
        #[arg(long, default_value = "ai-ontology")]
        jwt_issuer: String,
        /// Required `aud` claim. Defaults to `web`.
        #[arg(long, default_value = "web")]
        jwt_audience: String,
        /// Path to a directory containing an example to seed the graph
        /// with when the store is empty. The directory is expected to
        /// contain an `ontology.json` and any number of `*.jsonl` files
        /// (concepts, relations, named-relations). When the persistent
        /// store already has data, seeding is skipped so restarts are
        /// idempotent. Pass `examples/finance` to bootstrap the demo.
        #[arg(long)]
        seed: Option<PathBuf>,
        /// Load only these storage domains (comma-separated `ns` names) plus
        /// the schema. Relations to a domain that is not loaded are skipped.
        /// Development aid for large stores; omit to load everything.
        #[arg(long, value_delimiter = ',')]
        ns: Option<Vec<String>>,
        /// Serve the built web UI from this directory (`web/dist`): its files
        /// for the paths no API route claims, `index.html` for the rest.
        #[arg(long)]
        web: Option<PathBuf>,
        /// Enable the built-in login (`/auth/*`): users in `<data>/users.json`
        /// (or `--users-file`), JWT secret from `--jwt-secret-env` or from
        /// `<data>/jwt.secret`, generated on first start.
        #[arg(long)]
        login: bool,
        /// Users file of the built-in login (implies `--login`).
        #[arg(long)]
        users_file: Option<PathBuf>,
        /// Keep sign-up open after the first account (the first account is
        /// the administrator; by default it then creates the others).
        #[arg(long)]
        allow_signup: bool,
        /// Directory `POST /backup` copies the store to (created on first
        /// use; a repeated backup there is incremental). Without it the
        /// route answers 400.
        #[arg(long)]
        backup_dir: Option<PathBuf>,
        /// A folder the web app may import a software's code from
        /// (cross-references, schema dumps, sources, help): repeatable.
        /// Without it `POST /imports/code` answers 400.
        #[arg(long)]
        import_root: Vec<PathBuf>,
        /// Audit log of the writes (one JSON line per successful write with
        /// its caller, read by `GET /audit`). Defaults to `<data>/audit.jsonl`
        /// when `--data` is given; `--no-audit` turns it off.
        #[arg(long)]
        audit_log: Option<PathBuf>,
        #[arg(long)]
        no_audit: bool,
        /// Keep the text of questions in the audit log (by default only
        /// the domains a question touched are logged, and a hash of it).
        #[arg(long)]
        audit_questions: bool,
        /// Rotate the audit log past this size (MB; 0 never); the hash
        /// chain runs across the rotated files.
        #[arg(long, default_value_t = 64)]
        audit_rotate_mb: u64,
        /// Rotated audit files kept; older ones are deleted.
        #[arg(long, default_value_t = 10)]
        audit_keep: usize,
    },
}

/// The command runs on a thread with a wide stack: its future is one
/// large state machine, and a debug build overflows the main thread's
/// 1 MB (Windows) before the store is even open.
fn main() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(real_main)
        .expect("spawn the main thread")
        .join()
        .expect("the main thread panicked")
}

#[tokio::main]
async fn real_main() -> Result<()> {
    fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,ontology=debug")),
        )
        .with_target(false)
        // Logs go to stderr so stdout stays a clean data channel (`export`,
        // `bench --json`) that can be piped into other tools.
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    // Benchmarks manage the store themselves (they time its opening and
    // hydration), so they run before the generic open below.
    if let Cmd::AuditVerify { audit_log } = &cli.cmd {
        let path = audit_log
            .clone()
            .or_else(|| cli.data.as_ref().map(|d| d.join("audit.jsonl")))
            .ok_or_else(|| anyhow!("--audit-log <path> or --data <dir> is needed"))?;
        let log = ontology_server::audit::AuditLog::open(&path)?;
        return match log.verify() {
            Ok(n) => {
                println!("ok: {n} lines, chain intact ({})", path.display());
                Ok(())
            }
            Err(e) => anyhow::bail!("{}: {e}", path.display()),
        };
    }
    if let Cmd::RotateKey = &cli.cmd {
        // Files beside the store only; a running server keeps its old key
        // in memory until restarted.
        let file = ontology_server::rotate_master_key(&settings_path(&cli))?;
        println!("rotated: {}", file.display());
        return Ok(());
    }
    if let Cmd::Healthcheck { url } = &cli.cmd {
        // Never touches the store: the running server holds its LOCK.
        return match healthcheck(url) {
            Ok(status) if (200..300).contains(&status) => Ok(()),
            Ok(status) => anyhow::bail!("{url}: HTTP {status}"),
            Err(e) => anyhow::bail!("{url}: {e}"),
        };
    }
    if let Cmd::XrefStats {
        path,
        root,
        threads,
        top,
    } = &cli.cmd
    {
        // Read-only and store-less: a running server is not disturbed.
        return xref_stats::run(path, root, *threads, *top).await;
    }
    if let Cmd::Restore { src } = &cli.cmd {
        let data = cli
            .data
            .clone()
            .context("`restore` needs --data <dir> (where the store is rebuilt)")?;
        let store_dir = store_dir_for(&data);
        let r = ontology_storage::restore(src, &store_dir).await?;
        println!(
            "restored: {} files, {} bytes -> {} ({} records: {} concepts, {} relations)",
            r.files,
            r.bytes,
            store_dir.display(),
            r.records,
            r.concepts,
            r.relations
        );
        return Ok(());
    }
    if let Cmd::Bench { cmd, json } = &cli.cmd {
        let data = cli
            .data
            .clone()
            .context("`bench` needs --data <dir> (a dedicated directory)")?;
        return bench::run(cmd.clone(), data, *json).await;
    }

    // `serve` opens its port before the store: while the store is replayed
    // `/healthz` says alive and `/readyz` says not yet (503), instead of a
    // refused connection that looks like a dead process. The shutdown
    // signals are taken over once ready; before that they end the process.
    let serving = match &cli.cmd {
        Cmd::Serve { bind, .. } => {
            let startup = ontology_server::Startup::default();
            let listener = tokio::net::TcpListener::bind(bind)
                .await
                .with_context(|| format!("binding {bind}"))?;
            tracing::info!(addr = %bind, "port open; starting (/readyz says when)");
            let (ready, is_ready) = tokio::sync::oneshot::channel::<()>();
            // With the peer address attached, the rate limit on /auth/* is
            // per client IP (behind a reverse proxy: the proxy's address).
            let app = startup
                .router()
                .into_make_service_with_connect_info::<std::net::SocketAddr>();
            let server = tokio::spawn(async move {
                axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = is_ready.await;
                        shutdown_signal().await
                    })
                    .await
            });
            Some((startup, ready, server))
        }
        _ => None,
    };

    // The concrete store is kept for the operations only a segment store
    // has (codec switch); everything else goes through the trait.
    let mut segment_store: Option<Arc<SegmentStore>> = None;
    let store: Arc<dyn Store> = match &cli.data {
        Some(dir) => {
            let store_dir = store_dir_for(dir);
            if legacy_present(dir) && store_dir.exists() {
                // Both a legacy log and a store: a migration that did not
                // complete, or two histories. Never guess which one is right.
                anyhow::bail!(
                    "{} holds both a legacy graph.log/graph.snap and a store/ directory. \
                     A previous migration did not complete. Remove {} to redo the migration \
                     from the legacy files, or rename them to *.migrated if store/ is authoritative.",
                    dir.display(),
                    store_dir.display()
                );
            }
            if legacy_present(dir) {
                tracing::info!(
                    data = %dir.display(),
                    store = %store_dir.display(),
                    "legacy graph.log found; migrating to the segment store"
                );
                let report = migrate_legacy(dir, &store_dir)
                    .await
                    .context("migrating legacy store")?;
                tracing::info!(
                    records = report.records,
                    concepts = report.concepts,
                    relations = report.relations,
                    legacy_bytes = report.legacy_bytes,
                    store_bytes = report.store_bytes,
                    "migration complete; legacy files renamed to *.migrated"
                );
            }
            let seg = Arc::new(
                SegmentStore::open(&store_dir)
                    .await
                    .with_context(|| format!("opening store at {}", store_dir.display()))?,
            );
            segment_store = Some(seg.clone());
            seg
        }
        None => Arc::new(MemoryStore::new()),
    };

    let graph = OntologyGraph::with_arc(Ontology::new());
    let selected_ns = match &cli.cmd {
        Cmd::Serve { ns: Some(ns), .. } if !ns.is_empty() => Some(ns.clone()),
        _ => None,
    };
    // Memory socle (STORAGE.md §8.1): estimate before loading (R14),
    // refuse or load partially instead of being killed (R17).
    let memory_mode: ontology_storage::MemoryMode = cli.memory_mode.into();
    let budget = match cli.memory_budget_mb {
        Some(mb) => ontology_storage::MemoryBudget::fixed(mb.saturating_mul(1024 * 1024)),
        None => ontology_storage::MemoryBudget::detect(cli.heap_fraction),
    };
    let to_load: Option<Vec<String>> = match &segment_store {
        Some(seg) => {
            let plan = seg
                .plan_load(budget, memory_mode, selected_ns.as_deref())
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            log_load_plan(&plan);
            // P1 (STORAGE.md §8.2): the plan's choice, or the operator's.
            let p1: Vec<String> = match cli.tier {
                TierArg::Auto => plan.p1_domains.clone(),
                TierArg::P0 => Vec::new(),
                TierArg::P1 => match &plan.domains {
                    Some(d) => d.clone(),
                    None => plan.estimates.iter().map(|e| e.ns.clone()).collect(),
                },
            };
            if !p1.is_empty() {
                let manifest = seg.manifest();
                let tiers = p1
                    .iter()
                    .filter_map(|n| manifest.ns_id(n))
                    .map(|id| (id, ontology_storage::Tier::P1))
                    .collect();
                seg.set_tiers(tiers);
                tracing::info!(domains = ?p1, "P1: concept payloads stay on disk");
            }
            plan.domains
        }
        None => selected_ns.clone(),
    };
    match &to_load {
        Some(ns) => {
            tracing::info!(domains = ?ns, "selective hydration");
            store
                .load_domains(&graph, ns)
                .await
                .context("loading selected domains")?;
        }
        None => store
            .load_into(&graph)
            .await
            .context("loading existing data")?,
    }

    // Resolved before the match, which moves the subcommand out of `cli`.
    let settings_file = settings_path(&cli);

    // The embedder the settings choose, over its cache and without a request;
    // the built-in one when none is, or when no vectors were computed yet
    // (said, not hidden: Réglages › Vecteurs de recherche › Calculer).
    let embedder: Arc<dyn ontology_index::Embedder> = match configured_embedder(
        &Settings::load_or_default(&settings_file),
        cli.data.as_deref(),
    ) {
        Ok(Some(e)) => e,
        Ok(None) => Arc::new(ontology_index::HashEmbedder::default()),
        Err(e) => {
            tracing::warn!(error = %e, "falling back to the built-in embedder");
            eprintln!("warning: {e}; using the built-in embedder");
            Arc::new(ontology_index::HashEmbedder::default())
        }
    };
    let index = Arc::new(HybridIndex::new(graph.clone(), embedder));
    index.reindex_all();

    match cli.cmd {
        Cmd::Ingest {
            ontology,
            csv_type,
            xlsx_type,
            text_type,
            text_ext,
            chunk_chars,
            xref,
            xref_root,
            sync,
            sync_force,
            abl,
            df,
            df_db,
            doc_for,
            doc_key,
            doc_fallback_type,
            doc_property,
            path,
        } => {
            if sync && !(xref || abl || df) {
                anyhow::bail!("--sync goes with --xref, --abl or --df");
            }
            // A recompile is a re-import: upsert and merge; `--sync` also
            // deletes what the files no longer say.
            let erp_opts = IngestOptions::software(sync, sync_force, xref);
            if let Some(p) = ontology {
                let raw = tokio::fs::read_to_string(&p).await?;
                let onto: Ontology = serde_json::from_str(&raw)?;
                // Validate, then durable, then live (STORAGE.md R8).
                graph.check_ontology(&onto)?;
                store
                    .append(&ontology_storage::LogRecord::ontology(onto.clone()))
                    .await?;
                graph.extend_ontology(|target| {
                    *target = onto;
                    Ok(())
                })?;
            }

            let is_dir = tokio::fs::metadata(&path)
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false);

            // `-` reads JSONL from stdin (handy for piping).
            let stats = if path.as_os_str() == "-" {
                let mut src = JsonlSource::stdin();
                ingest_records(&mut src, &graph, Some(store.as_ref())).await?
            } else if xref {
                let started = std::time::Instant::now();
                let (mut src, parsed) = tokio::task::spawn_blocking(move || {
                    XrefSource::from_path(&path, &xref_root, None).map_err(anyhow::Error::from)
                })
                .await??;
                eprintln!(
                    "parsed {} MB of xref in {:.1?}; {} files refused",
                    parsed.bytes / 1_048_576,
                    started.elapsed(),
                    parsed.errors.len()
                );
                for (p, e) in parsed.errors.iter().take(20) {
                    eprintln!("  {}: {e}", p.display());
                }
                if sync && !parsed.errors.is_empty() {
                    anyhow::bail!(
                        "--sync refused: {} xref files failed to parse; their programs would be deleted",
                        parsed.errors.len()
                    );
                }
                ingest_records_with(
                    &mut src,
                    &graph,
                    Some(store.as_ref()),
                    erp_opts.with_origin("code"),
                )
                .await?
            } else if df {
                let db = df_db.expect("clap: --df requires --df-db");
                let graph_for_df = graph.clone();
                let (mut src, tables) = tokio::task::spawn_blocking(move || {
                    ontology_io::DfSource::from_graph(&path, &db, &graph_for_df)
                        .map_err(anyhow::Error::from)
                })
                .await??;
                eprintln!("schema dump: {tables} tables");
                ingest_records_with(
                    &mut src,
                    &graph,
                    Some(store.as_ref()),
                    erp_opts.with_origin("schema"),
                )
                .await?
            } else if abl {
                let started = std::time::Instant::now();
                let graph_for_scan = graph.clone();
                let (mut src, scanned) = tokio::task::spawn_blocking(move || {
                    ontology_io::AblSource::from_graph(&path, &graph_for_scan, None)
                        .map_err(anyhow::Error::from)
                })
                .await??;
                eprintln!(
                    "scanned {} source files ({} MB) in {:.1?}; {} with joins or screens; {} unreadable",
                    scanned.file_count,
                    scanned.bytes / 1_048_576,
                    started.elapsed(),
                    scanned.summarised,
                    scanned.errors.len()
                );
                if sync && !scanned.errors.is_empty() {
                    anyhow::bail!(
                        "--sync refused: {} source files could not be read",
                        scanned.errors.len()
                    );
                }
                ingest_records_with(
                    &mut src,
                    &graph,
                    Some(store.as_ref()),
                    erp_opts.with_origin("source"),
                )
                .await?
            } else if let Some(ty) = doc_for {
                let mut opts = ontology_io::DocOptions::new(ty);
                opts.key = doc_key
                    .map(|k| regex::Regex::new(&k).context("--doc-key is not a valid regex"))
                    .transpose()?;
                opts.fallback_type = doc_fallback_type;
                opts.property = doc_property;
                opts.chunk_chars = chunk_chars;
                let (mut src, report) = ontology_io::DocSource::from_graph(&path, &opts, &graph)?;
                eprintln!(
                    "documents: {} files, {} attached, {} about no known sheet{}",
                    report.files,
                    report.attached,
                    report.unmatched,
                    if report.errors.is_empty() {
                        String::new()
                    } else {
                        format!(", {} unreadable", report.errors.len())
                    }
                );
                ingest_records_with(
                    &mut src,
                    &graph,
                    Some(store.as_ref()),
                    erp_opts.with_origin("document"),
                )
                .await?
            } else if is_dir {
                let ty = text_type.context("--text-type required when ingesting a directory")?;
                let exts: Vec<&str> = text_ext.split(',').map(str::trim).collect();
                let mut src = TextDocumentSource::from_dir(ty, &path, &exts)
                    .await?
                    .with_chunk_chars(chunk_chars);
                ingest_records(&mut src, &graph, Some(store.as_ref())).await?
            } else {
                match path.extension().and_then(|s| s.to_str()) {
                    Some("jsonl") | Some("ndjson") => {
                        let mut src = JsonlSource::open(&path).await?;
                        ingest_records(&mut src, &graph, Some(store.as_ref())).await?
                    }
                    Some("triples") | Some("txt") => {
                        let mut src = TripleSource::open(&path).await?;
                        ingest_records(&mut src, &graph, Some(store.as_ref())).await?
                    }
                    Some("csv") => {
                        let ty = csv_type.context("--csv-type required for CSV input")?;
                        let mut src = CsvSource::open(&path, ty).await?;
                        ingest_records(&mut src, &graph, Some(store.as_ref())).await?
                    }
                    Some("xlsx") | Some("xls") | Some("ods") => {
                        let ty = xlsx_type.context("--xlsx-type required for spreadsheet input")?;
                        let mut src = XlsxSource::open(&path, ty)?;
                        ingest_records(&mut src, &graph, Some(store.as_ref())).await?
                    }
                    _ => anyhow::bail!(
                        "unsupported extension; use .jsonl, .triples, .csv, .xlsx, '-' for stdin, \
                         or pass a directory with --text-type"
                    ),
                }
            };
            index.reindex_all();
            // The upsert and prune counters appear only when they ran.
            let mut upsert = if stats.updated + stats.unchanged > 0 {
                format!(
                    " ({} updated, {} unchanged)",
                    stats.updated, stats.unchanged
                )
            } else {
                String::new()
            };
            if stats.pruned_concepts + stats.pruned_relations > 0 {
                upsert.push_str(&format!(
                    "; pruned {} sheets, {} links",
                    stats.pruned_concepts, stats.pruned_relations
                ));
            }
            println!(
                "ingested: {} concepts, {} relations, {} ontology updates{upsert}",
                stats.concepts, stats.relations, stats.ontology_updates,
            );
        }
        Cmd::Eval {
            questions,
            top_k,
            min,
            lexical_weight,
        } => {
            #[derive(serde::Deserialize)]
            struct Expected {
                #[serde(rename = "type")]
                ty: String,
                name: String,
            }
            #[derive(serde::Deserialize)]
            struct Question {
                question: String,
                expect: Vec<Expected>,
            }
            let raw = tokio::fs::read_to_string(&questions).await?;
            let mut passed = 0usize;
            let mut total = 0usize;
            for (i, line) in raw.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let q: Question = serde_json::from_str(line)
                    .with_context(|| format!("{}:{}", questions.display(), i + 1))?;
                total += 1;
                let (scored, _) = index.retrieve(&RetrievalRequest {
                    query: q.question.clone(),
                    top_k,
                    lexical_weight,
                    expansion: ontology_graph::TraversalSpec {
                        max_depth: 0,
                        ..Default::default()
                    },
                    ..Default::default()
                });
                let hit = scored.iter().enumerate().find_map(|(rank, s)| {
                    let c = graph.get_concept(s.id).ok()?;
                    q.expect
                        .iter()
                        .any(|e| e.ty == c.concept_type && e.name.eq_ignore_ascii_case(&c.name))
                        .then_some((rank + 1, c.concept_type, c.name))
                });
                match hit {
                    Some((rank, ty, name)) => {
                        passed += 1;
                        println!("ok   #{rank}  {}  → {ty} · {name}", q.question);
                    }
                    None => {
                        let top: Vec<String> = scored
                            .iter()
                            .take(3)
                            .filter_map(|s| graph.get_concept(s.id).ok())
                            .map(|c| format!("{} · {}", c.concept_type, c.name))
                            .collect();
                        println!("MISS     {}  (top: {})", q.question, top.join(" | "));
                    }
                }
            }
            let share = if total == 0 {
                0.0
            } else {
                passed as f32 / total as f32
            };
            println!(
                "passed: {passed}/{total} in top-{top_k} ({:.0}%)",
                share * 100.0
            );
            if share < min {
                anyhow::bail!("below the minimum of {:.0}%", min * 100.0);
            }
        }
        Cmd::LinkMentions { from, to } => {
            let (mut src, report) = ontology_io::MentionSource::from_graph(&graph, &from, &to);
            eprintln!(
                "mentions: {} sheets read, {} links to {} sheets",
                report.scanned, report.links, report.targets
            );
            let stats = ingest_records_with(
                &mut src,
                &graph,
                Some(store.as_ref()),
                IngestOptions {
                    upsert: true,
                    ..Default::default()
                },
            )
            .await?;
            println!(
                "linked: {} new links, {} updated, {} unchanged",
                stats.relations, stats.updated, stats.unchanged
            );
        }
        Cmd::Stats => {
            let onto = graph.ontology();
            println!(
                "concepts: {}\nrelations: {}\nconcept_types: {}\nrelation_types: {}\nrule_types: {}\naction_types: {}",
                graph.concept_count(),
                graph.relation_count(),
                onto.concept_types.len(),
                onto.relation_types.len(),
                onto.rule_types.len(),
                onto.action_types.len(),
            );
        }
        Cmd::Retrieve {
            query,
            top_k,
            depth,
        } => {
            let mut req = RetrievalRequest {
                query,
                top_k,
                ..Default::default()
            };
            req.expansion.max_depth = depth;
            let (scored, subgraph) = index.retrieve(&req);
            println!("# top-{} concepts", scored.len());
            for s in &scored {
                if let Ok(c) = graph.get_concept(s.id) {
                    println!(
                        "{:>6.3}  ({}) {}  [lex={:.2} vec={:.2}]",
                        s.score, c.concept_type, c.name, s.lexical, s.vector,
                    );
                }
            }
            println!(
                "\n# subgraph: {} concepts, {} edges",
                subgraph.concepts.len(),
                subgraph.relations.len()
            );
            for r in &subgraph.relations {
                let s = subgraph.concepts.iter().find(|c| c.id == r.source);
                let t = subgraph.concepts.iter().find(|c| c.id == r.target);
                if let (Some(s), Some(t)) = (s, t) {
                    println!("  {} -[{}]-> {}", s.name, r.relation_type, t.name);
                }
            }
        }
        Cmd::Ask {
            query,
            top_k,
            depth,
            model,
        } => {
            let llm = build_llm(&settings_file, model.as_deref())?;
            let pipe = RagPipeline::new(index.clone(), llm);
            let mut req = RetrievalRequest {
                query,
                top_k,
                ..Default::default()
            };
            req.expansion.max_depth = depth;
            let answer = pipe.answer_with(req).await?;
            println!("--- answer ---\n{}\n", answer.answer);
            println!("--- citations ---");
            for s in &answer.retrieved {
                if let Ok(c) = graph.get_concept(s.id) {
                    println!("  ({}) {}  score={:.3}", c.concept_type, c.name, s.score);
                }
            }
            let u = &answer.usage;
            if u.input_tokens + u.cache_creation_input_tokens + u.cache_read_input_tokens > 0 {
                println!(
                    "--- usage --- in={} out={} cache_write={} cache_read={}",
                    u.input_tokens,
                    u.output_tokens,
                    u.cache_creation_input_tokens,
                    u.cache_read_input_tokens,
                );
            }
        }
        Cmd::Snapshot => {
            store.snapshot(&graph).await?;
            println!("snapshot: no-op - every acknowledged write is already durable");
        }
        Cmd::Compact { codec } => match codec {
            Some(name) => {
                let codec = ontology_storage::parse_codec(&name)
                    .with_context(|| format!("unknown codec `{name}` (json or postcard)"))?;
                let seg = segment_store
                    .as_ref()
                    .context("--codec needs a persistent store (--data)")?;
                let before = seg.codec();
                let report = seg.compact_with_codec(&graph, codec).await?;
                println!(
                    "compact: {} -> {} codec; {} records, {} -> {} bytes",
                    ontology_storage::codec_name(before),
                    ontology_storage::codec_name(codec),
                    report.records_after,
                    report.bytes_before,
                    report.bytes_after
                );
            }
            None => {
                store.compact(&graph).await?;
                println!("compact: done (see the `store compacted` log line for the report)");
            }
        },
        Cmd::Reset => {
            store.reset().await?;
            println!("reset: store emptied (schema and instances); settings kept");
        }
        Cmd::Bench { .. } | Cmd::Restore { .. } => {
            unreachable!("bench and restore run before the store is opened")
        }
        Cmd::Backup { dest } => {
            let r = store.backup(&dest).await?;
            println!(
                "backup: {} files ({} copied, {} bytes) -> {} ({} records)",
                r.files,
                r.copied,
                r.bytes,
                dest.display(),
                r.records
            );
        }
        Cmd::Migrate => {
            let dir = cli
                .data
                .as_deref()
                .ok_or_else(|| anyhow!("--data is required to migrate"))?;
            if legacy_present(dir) {
                let report = migrate_legacy(dir, &store_dir_for(dir)).await?;
                println!(
                    "migrated {} records ({} concepts, {} relations, {} rules, {} actions, {} updates/deletes); {} -> {} bytes; renamed: {}",
                    report.records,
                    report.concepts,
                    report.relations,
                    report.rules,
                    report.actions,
                    report.deletes_and_updates,
                    report.legacy_bytes,
                    report.store_bytes,
                    report
                        .renamed
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            } else {
                println!(
                    "nothing to migrate: no graph.log or graph.snap in {} (already migrated at startup?)",
                    dir.display()
                );
            }
        }
        Cmd::Export { path } => {
            let mut sink = JsonlSink::create(&path).await?;
            let stats = export_graph(&graph, &mut sink).await?;
            println!(
                "exported: {} concepts, {} relations -> {}",
                stats.concepts,
                stats.relations,
                path.display(),
            );
        }
        Cmd::Path {
            from_type,
            from_name,
            to_type,
            to_name,
            max_depth,
        } => {
            let src = graph
                .find_by_name(&from_type, &from_name)
                .ok_or_else(|| anyhow::anyhow!("no concept ({from_type}) {from_name}"))?;
            let tgt = graph
                .find_by_name(&to_type, &to_name)
                .ok_or_else(|| anyhow::anyhow!("no concept ({to_type}) {to_name}"))?;
            match graph.shortest_path(src, tgt, max_depth)? {
                None => println!("no path within depth {max_depth}"),
                Some(path) => {
                    print!("{}", path.start.name);
                    for step in &path.steps {
                        print!(
                            " -[{}]-> {}",
                            step.relation.relation_type, step.concept.name
                        );
                    }
                    println!("\n({} hops)", path.len());
                }
            }
        }
        Cmd::Healthcheck { .. }
        | Cmd::XrefStats { .. }
        | Cmd::RotateKey
        | Cmd::AuditVerify { .. } => {
            unreachable!("handled before the store opens")
        }
        Cmd::Serve {
            bind,
            auth_env,
            jwt_secret_env,
            jwt_issuer,
            jwt_audience,
            seed,
            ns: _,
            web,
            login,
            users_file,
            allow_signup,
            backup_dir,
            import_root,
            audit_log,
            no_audit,
            audit_questions,
            audit_rotate_mb,
            audit_keep,
        } => {
            // Resolve a seed directory: explicit --seed wins, otherwise look
            // for ONTOLOGY_SEED_DIR, then <data>/seed, then ./seed. Seeding
            // only runs when the live graph is empty so persistent stores
            // aren't repopulated on restart — replay WAL stays the source of
            // truth for everything the user did after the first boot.
            let seed_dir: Option<PathBuf> = seed.or_else(|| {
                if let Ok(env) = std::env::var("ONTOLOGY_SEED_DIR") {
                    let p = PathBuf::from(env);
                    if p.is_dir() {
                        return Some(p);
                    }
                }
                if let Some(data) = cli.data.as_ref() {
                    let p = data.join("seed");
                    if p.is_dir() {
                        return Some(p);
                    }
                }
                let p = PathBuf::from("seed");
                if p.is_dir() {
                    return Some(p);
                }
                None
            });

            if let Some(seed_dir) = seed_dir {
                if graph.concept_count() == 0 {
                    tracing::info!(seed = %seed_dir.display(), "auto-seeding empty graph");
                    seed_from_dir(&seed_dir, &graph, store.as_ref()).await?;
                    index.reindex_all();
                } else {
                    tracing::info!(
                        seed = %seed_dir.display(),
                        concepts = graph.concept_count(),
                        "skipping seed: graph already has data"
                    );
                }
            }
            // The LLM is resolved per request from the settings store, so
            // picking a provider/model in the UI applies immediately instead
            // of at the next restart. EchoModel answers until one is set.
            let memory_plan = segment_store.as_ref().and_then(|s| s.last_plan());
            let index_for_pipeline = index.clone();
            let state = AppState::assemble(
                graph.clone(),
                index.clone(),
                store.clone(),
                Some(settings_file),
                move |settings| {
                    let llm: Arc<dyn LanguageModel> =
                        Arc::new(SettingsRoutedModel::new(settings, Arc::new(EchoModel)));
                    Arc::new(RagPipeline::new(index_for_pipeline, llm))
                },
            )
            .with_memory_plan(memory_plan);
            let mut state = state;
            if let Some(dir) = &backup_dir {
                tracing::info!(dir = %dir.display(), "POST /backup enabled");
            }
            state.backup_dir = backup_dir;
            state.import_roots = import_root;
            let audit_path = audit_log.or_else(|| cli.data.as_ref().map(|d| d.join("audit.jsonl")));
            let audit = match (no_audit, audit_path) {
                (false, Some(path)) => {
                    let log = ontology_server::audit::AuditLog::open(&path)
                        .map(|l| {
                            l.keep_questions(audit_questions)
                                .rotate(audit_rotate_mb * 1024 * 1024, audit_keep)
                        })
                        .with_context(|| format!("opening the audit log {}", path.display()))?;
                    tracing::info!(path = %path.display(), "audit log enabled");
                    Some(Arc::new(log))
                }
                _ => None,
            };
            let bearer = match auth_env {
                Some(env_name) => Some(
                    std::env::var(&env_name)
                        .with_context(|| format!("env var `{env_name}` is unset"))?,
                ),
                None => None,
            };
            // The built-in login keeps its users and its secret next to the
            // data: it needs a data directory.
            let login = login || users_file.is_some();
            let auth_dir = match (login, &cli.data) {
                (true, Some(d)) => Some(d.clone()),
                (true, None) => anyhow::bail!("--login needs --data <dir>"),
                (false, _) => None,
            };
            let users = match auth_dir.as_ref() {
                Some(d) => {
                    let path = users_file.unwrap_or_else(|| d.join("users.json"));
                    let store = ontology_server::auth::UserStore::open(&path)
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    Some(ontology_server::auth::UserAuth {
                        store: Arc::new(store),
                        allow_signup,
                    })
                }
                None => None,
            };
            let jwt = match jwt_secret_env {
                Some(env_name) => {
                    let secret = std::env::var(&env_name)
                        .with_context(|| format!("env var `{env_name}` is unset"))?;
                    if secret.trim().is_empty() {
                        anyhow::bail!("env var `{env_name}` is empty");
                    }
                    Some(ontology_server::JwtAuth {
                        secret: secret.into_bytes(),
                        issuer: Some(jwt_issuer),
                        audience: Some(jwt_audience),
                        leeway_secs: 60,
                    })
                }
                // The built-in login needs a secret to sign its tokens: one
                // is generated once and kept next to the data (0600 on Unix).
                None if users.is_some() => Some(ontology_server::JwtAuth {
                    secret: jwt_secret_file(
                        &auth_dir
                            .clone()
                            .expect("users imply a data dir")
                            .join("jwt.secret"),
                    )?,
                    issuer: Some(jwt_issuer),
                    audience: Some(jwt_audience),
                    leeway_secs: 60,
                }),
                None => None,
            };
            if let Some(dir) = cli.data.as_ref() {
                state.data_dir = Some(dir.clone());
                let jobs = ontology_server::jobs::Jobs::open(dir.join("jobs.json"))
                    .with_context(|| format!("opening {}", dir.join("jobs.json").display()))?;
                state.jobs = Arc::new(jobs);
                let sources = ontology_server::sources::SourceStore::open(dir.join("sources.json"))
                    .with_context(|| format!("opening {}", dir.join("sources.json").display()))?;
                state.sources = Arc::new(sources);
            }
            // Scheduled syncs start on their own, for the life of the server.
            tokio::spawn(ontology_server::sources::scheduler(state.clone()));
            if let Some(dir) = &web {
                anyhow::ensure!(
                    dir.join("index.html").is_file(),
                    "--web {}: no index.html there (build the UI with `npm run build` in web/)",
                    dir.display()
                );
                tracing::info!(dir = %dir.display(), "serving the web UI");
            }
            if let Some(u) = &users {
                tracing::info!(file = %u.store.path().display(), allow_signup, "built-in login enabled");
            }
            let app = ontology_server::build_router_with_config(
                state,
                ontology_server::RouterConfig {
                    bearer_token: bearer,
                    jwt,
                    rate_limit: None,
                    users,
                    web_dir: web,
                    audit,
                },
            );
            let (startup, ready, server) = serving.expect("opened for `serve` above");
            startup.ready(app);
            let _ = ready.send(());
            tracing::info!(addr = %bind, "server listening");
            server.await??;
            tracing::info!("server stopped");
        }
    }

    Ok(())
}

/// Minimal HTTP/1.0 GET over a plain socket, for `healthcheck`: returns
/// the status code. Only `http://host:port/path` is accepted.
fn healthcheck(url: &str) -> Result<u16> {
    use std::io::{Read, Write};
    let rest = url
        .strip_prefix("http://")
        .context("healthcheck needs an http:// URL")?;
    let (host_port, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:80")
    };
    // Try every address the name resolves to (localhost may be ::1 first).
    let mut last = anyhow::anyhow!("unresolvable host");
    for sa in std::net::ToSocketAddrs::to_socket_addrs(&addr)? {
        let mut s = match std::net::TcpStream::connect_timeout(&sa, Duration::from_secs(3)) {
            Ok(s) => s,
            Err(e) => {
                last = e.into();
                continue;
            }
        };
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        write!(
            s,
            "GET {path} HTTP/1.0\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut head = [0u8; 64];
        let n = s.read(&mut head)?;
        let line = String::from_utf8_lossy(&head[..n]);
        return line
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .context("no HTTP status line");
    }
    Err(last)
}

/// The JWT secret of the built-in login: read from `path`, or generated
/// (32 random bytes, hex) and written there on the first start. Losing the
/// file only logs every user out.
fn jwt_secret_file(path: &Path) -> Result<Vec<u8>> {
    use std::io::Write;
    match std::fs::read(path) {
        Ok(bytes) if !bytes.trim_ascii().is_empty() => Ok(bytes.trim_ascii().to_vec()),
        Ok(_) => anyhow::bail!(
            "{} is empty: delete it to generate a new secret",
            path.display()
        ),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("reading {}", path.display()))
        }
        Err(_) => {
            use rand::RngCore;
            let mut raw = [0u8; 32];
            rand::rng().fill_bytes(&mut raw);
            let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Created owner-only from the start (Unix), never world-readable.
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path)
                .and_then(|mut f| f.write_all(hex.as_bytes()))
                .with_context(|| format!("writing {}", path.display()))?;
            tracing::warn!(file = %path.display(), "generated a new JWT secret (every user will log in again)");
            Ok(hex.into_bytes())
        }
    }
}

/// Resolves on Ctrl+C, SIGTERM (Unix: what `docker stop` sends) or
/// Ctrl+Break (Windows). `serve` then finishes the in-flight requests and
/// exits 0 instead of dying mid-request.
async fn shutdown_signal() {
    #[cfg(unix)]
    let platform = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(windows)]
    let platform = async {
        tokio::signal::windows::ctrl_break()
            .expect("Ctrl+Break handler")
            .recv()
            .await;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = platform => {}
    }
    tracing::info!("shutdown signal received; finishing in-flight requests");
}

/// One log line per startup memory decision, plus a warning per outcome
/// an operator must know about (unknown budget, domains left out).
fn log_load_plan(plan: &ontology_storage::LoadPlan) {
    let mib = |b: u64| b / (1024 * 1024);
    tracing::info!(
        mode = %plan.mode,
        budget_mib = plan.budget.budget_bytes.map(mib),
        available_mib = plan.budget.available_bytes.map(mib),
        source = %plan.budget.source,
        estimate_mib = mib(plan.estimated_total_bytes),
        loaded_mib = mib(plan.estimated_loaded_bytes),
        domains = plan.estimates.len(),
        "memory plan"
    );
    if plan.budget.budget_bytes.is_none() {
        tracing::warn!(
            "memory budget unknown on this platform: loading everything; set --memory-budget-mb to enforce a limit"
        );
    }
    for d in &plan.estimates {
        tracing::debug!(ns = %d.ns, records = d.records, edges = d.edges, payload_mib = mib(d.payload_bytes), estimate_mib = mib(d.estimated_bytes), "domain estimate");
    }
    if plan.over_budget {
        tracing::warn!(
            estimate_mib = mib(plan.estimated_total_bytes),
            budget_mib = plan.budget.budget_bytes.map(mib),
            source = %plan.budget.source,
            "the estimate exceeds the budget derived from FREE memory, which is a reading and not a \
             limit: loading everything; use --memory-mode strict to refuse, or --memory-budget-mb to \
             trim adaptively against a fixed figure"
        );
    }
    if plan.is_partial() {
        let skipped: Vec<String> = plan
            .skipped
            .iter()
            .map(|s| format!("{} ({} MiB)", s.ns, mib(s.estimated_bytes)))
            .collect();
        tracing::warn!(
            skipped = %skipped.join(", "),
            explicit = plan.explicit,
            "partial load: these domains are NOT in memory; requests about them will find nothing"
        );
    }
}

/// Where the settings file lives: `--settings` wins, else
/// `<data>/settings.json`, else `./.ontology/settings.json`.
///
/// Settings are always persisted to a real path. They hold every provider
/// credential now that no environment variable does, so an in-memory-only
/// config would mean re-entering keys after every restart.
fn settings_path(cli: &Cli) -> PathBuf {
    if let Some(path) = cli.settings.as_ref() {
        return path.clone();
    }
    match cli.data.as_ref() {
        Some(dir) => dir.join("settings.json"),
        None => PathBuf::from(".ontology").join("settings.json"),
    }
}

/// Resolve the LLM for a one-shot CLI command from the persisted settings.
///
/// Credentials come from the settings file — written by the web UI or by
/// `PATCH /settings` — and nowhere else: no environment variable is consulted.
/// With no provider configured the command answers through [`EchoModel`] so it
/// still works offline; a provider that *is* selected but misconfigured is an
/// error rather than a silent downgrade to an echo.
///
/// `model_override` retargets the configured provider for this run only.
fn build_llm(settings_path: &Path, model_override: Option<&str>) -> Result<Arc<dyn LanguageModel>> {
    let settings = Settings::load_or_default(settings_path);
    let overrides = LlmOverrides {
        model: model_override.map(str::to_string),
        ..Default::default()
    };
    match configured_model(&settings, &overrides) {
        ConfiguredModel::Ready(llm) => Ok(llm),
        ConfiguredModel::NotConfigured => {
            tracing::info!(
                path = %settings_path.display(),
                "no LLM provider configured; answering with the echo model"
            );
            Ok(Arc::new(EchoModel))
        }
        ConfiguredModel::Invalid(message) => Err(anyhow!(
            "configuration LLM inutilisable dans {} : {message}",
            settings_path.display()
        )),
    }
}

/// Bootstrap the graph from an example directory. The seeder walks the
/// directory and ingests files in a dependency-friendly order so a vanilla
/// example like `examples/finance` "just works":
///
/// 1. `ontology.json` — schema.
/// 2. `seed.jsonl` — base concepts (any required first).
/// 3. Other top-level `*.jsonl` / `*.ndjson` files (alphabetical),
///    excluding `relations.jsonl` which is reserved for the final pass.
/// 4. `*.triples` files — triple-form text.
/// 5. Each subdirectory — every file inside becomes a concept whose
///    type is inferred from the directory name (e.g. `contracts/` →
///    `Contract`).
/// 6. `*.xlsx` / `*.xls` / `*.ods` — concept type inferred from the file
///    base name (e.g. `invoices.xlsx` → `Invoice`, `line_items.xlsx`
///    → `LineItem`).
/// 7. `relations.jsonl` — loaded last so every endpoint exists.
async fn seed_from_dir(
    dir: &std::path::Path,
    graph: &Arc<OntologyGraph>,
    store: &dyn Store,
) -> Result<()> {
    if !dir.is_dir() {
        anyhow::bail!("--seed: `{}` is not a directory", dir.display());
    }

    // 1. Ontology schema (optional but recommended).
    let onto_path = dir.join("ontology.json");
    if onto_path.is_file() {
        let raw = tokio::fs::read_to_string(&onto_path)
            .await
            .with_context(|| format!("reading {}", onto_path.display()))?;
        let onto: Ontology = serde_json::from_str(&raw)
            .with_context(|| format!("parsing {}", onto_path.display()))?;
        // Validate, then durable, then live (STORAGE.md R8).
        graph.check_ontology(&onto)?;
        store
            .append(&ontology_storage::LogRecord::ontology(onto.clone()))
            .await?;
        graph.extend_ontology(|target| {
            *target = onto;
            Ok(())
        })?;
        tracing::info!(path = %onto_path.display(), "seed: ontology loaded");
    }

    // Inventory the rest of the directory.
    let mut jsonl_first: Option<PathBuf> = None;
    let mut jsonl_relations: Option<PathBuf> = None;
    let mut jsonl_rest: Vec<PathBuf> = Vec::new();
    let mut triples: Vec<PathBuf> = Vec::new();
    let mut xlsx: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();

    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let p = entry.path();
        let ft = entry.file_type().await?;
        let file_name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned();
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if ft.is_dir() {
            subdirs.push(p);
            continue;
        }
        // `~$name.xlsx`: the lock file Office keeps while the file is open
        // (locked, unreadable); `.name`: hidden files. Neither is data.
        if !ft.is_file() || file_name.starts_with("~$") || file_name.starts_with('.') {
            continue;
        }
        match ext.as_str() {
            "jsonl" | "ndjson" => match file_name.as_str() {
                "seed.jsonl" => jsonl_first = Some(p),
                "relations.jsonl" => jsonl_relations = Some(p),
                _ => jsonl_rest.push(p),
            },
            "triples" => triples.push(p),
            "xlsx" | "xls" | "ods" => xlsx.push(p),
            _ => {}
        }
    }
    jsonl_rest.sort();
    triples.sort();
    xlsx.sort();
    subdirs.sort();

    let mut totals = ontology_io::IngestStats::default();
    let mut bump = |s: ontology_io::IngestStats| {
        totals.concepts += s.concepts;
        totals.relations += s.relations;
        totals.ontology_updates += s.ontology_updates;
        totals.rules += s.rules;
        totals.actions += s.actions;
    };

    // 2. `seed.jsonl` first.
    if let Some(path) = jsonl_first {
        let mut src = JsonlSource::open(&path).await?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(path = %path.display(), concepts = s.concepts, relations = s.relations, "seed: jsonl ingested");
        bump(s);
    }

    // 3. Other JSONL files (excluding relations.jsonl).
    for path in &jsonl_rest {
        let mut src = JsonlSource::open(path).await?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(path = %path.display(), concepts = s.concepts, relations = s.relations, "seed: jsonl ingested");
        bump(s);
    }

    // 4. Triple files.
    for path in &triples {
        let mut src = TripleSource::open(path).await?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(path = %path.display(), concepts = s.concepts, relations = s.relations, "seed: triples ingested");
        bump(s);
    }

    // 5. Subdirectories — every file becomes a concept whose type is the
    //    TitleCase singular of the directory name (e.g. `contracts/` →
    //    `Contract`). Recognised text extensions only.
    for sub in &subdirs {
        let sub_name = sub.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let concept_type = infer_concept_type(sub_name);
        let mut src = TextDocumentSource::from_dir(&concept_type, sub, &["txt", "md"]).await?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(
            path = %sub.display(),
            concept_type = %concept_type,
            concepts = s.concepts,
            "seed: text documents ingested"
        );
        bump(s);
    }

    // 6. Spreadsheets.
    for path in &xlsx {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let concept_type = infer_concept_type(stem);
        let mut src = XlsxSource::open(path, &concept_type)?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(
            path = %path.display(),
            concept_type = %concept_type,
            concepts = s.concepts,
            "seed: xlsx ingested"
        );
        bump(s);
    }

    // 7. `relations.jsonl` last so every endpoint exists.
    if let Some(path) = jsonl_relations {
        let mut src = JsonlSource::open(&path).await?;
        let s = ingest_records(&mut src, graph, Some(store)).await?;
        tracing::info!(path = %path.display(), relations = s.relations, "seed: relations.jsonl ingested");
        bump(s);
    }

    tracing::info!(
        dir = %dir.display(),
        concepts = totals.concepts,
        relations = totals.relations,
        rules = totals.rules,
        actions = totals.actions,
        "seed: complete"
    );
    Ok(())
}

/// Infer a `ConceptType` name from a snake_case file/directory base name.
/// `invoices` → `Invoice`, `line_items` → `LineItem`, `contracts` →
/// `Contract`. Trailing plural `s` is stripped (naive but adequate for
/// the bundled examples).
fn infer_concept_type(raw: &str) -> String {
    let mut out = String::new();
    for word in raw.split(['_', '-', ' ']) {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.extend(chars.flat_map(|c| c.to_lowercase()));
        }
    }
    if out.ends_with('s') && out.len() > 1 {
        out.pop();
    }
    out
}
