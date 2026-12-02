// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The code of a software product imported from the server's disk as one
// job: the compiler's cross-references, then the schema dumps, then the
// sources, then the help documents — the order the readers need (a dump
// describes the tables the cross-references found). The corpus can be
// gigabytes, so nothing is uploaded: the paths must lie under a root the
// server was started with (`--import-root`), and the server never reads
// an arbitrary file for a request. Administrators.

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::routing::get;
use axum::{Extension, Json, Router};
use ontology_io::{
    ingest_records_with, AblSource, DfSource, DocOptions, DocSource, IngestOptions, Source,
    XrefSource,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::jobs::JobHandle;
use crate::sources::admin_only;
use crate::{ApiError, AppState, AuthContext};

const KIND: &str = "import";
const LABEL: &str = "code";

/// What to import, as the request says it.
#[derive(Debug, Deserialize)]
pub struct CodeImport {
    /// Folder of the compiler's XREF-XML files.
    pub xref_dir: Option<PathBuf>,
    /// Source roots (the PROPATH) that resolve the paths inside the
    /// cross-references.
    #[serde(default)]
    pub xref_roots: Vec<String>,
    /// Schema dumps, one per database.
    #[serde(default)]
    pub df: Vec<DfSpec>,
    /// Root of the sources (`.p`, `.w`, `.i`).
    pub abl_dir: Option<PathBuf>,
    /// Help documents attached to sheets by key.
    pub docs: Option<DocsSpec>,
}

#[derive(Debug, Deserialize)]
pub struct DfSpec {
    pub path: PathBuf,
    /// The database the dump describes.
    pub db: String,
}

#[derive(Debug, Deserialize)]
pub struct DocsSpec {
    pub dir: PathBuf,
    /// The type of sheet the documents are about.
    pub concept_type: String,
    /// First capture group over the title then the file name: the sheet's
    /// name. Without it, the file name is.
    pub key: Option<String>,
    /// What a document matching no sheet becomes; none skips it.
    pub fallback_type: Option<String>,
}

/// One step of the job, with its paths checked.
enum Step {
    Xref { dir: PathBuf, roots: Vec<String> },
    Df { path: PathBuf, db: String },
    Abl { dir: PathBuf },
    Docs { dir: PathBuf, opts: DocOptions },
}

impl Step {
    fn name(&self) -> &'static str {
        match self {
            Step::Xref { .. } => "xref",
            Step::Df { .. } => "df",
            Step::Abl { .. } => "abl",
            Step::Docs { .. } => "docs",
        }
    }
}

/// `p`, canonical, when it exists under one of `roots`.
fn under_roots(roots: &[PathBuf], p: &Path) -> Result<PathBuf, ApiError> {
    if roots.is_empty() {
        return Err(ApiError::BadRequest(
            "no import root: start the server with --import-root <folder>".into(),
        ));
    }
    let canon = std::fs::canonicalize(p)
        .map_err(|e| ApiError::BadRequest(format!("{}: {e}", p.display())))?;
    let allowed = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .any(|r| canon.starts_with(&r));
    if !allowed {
        return Err(ApiError::BadRequest(format!(
            "{} is outside the import roots",
            p.display()
        )));
    }
    Ok(canon)
}

fn check(roots: &[PathBuf], spec: CodeImport) -> Result<Vec<Step>, ApiError> {
    let mut steps = Vec::new();
    if let Some(dir) = spec.xref_dir {
        steps.push(Step::Xref {
            dir: under_roots(roots, &dir)?,
            roots: spec.xref_roots,
        });
    }
    for d in spec.df {
        if d.db.trim().is_empty() {
            return Err(ApiError::BadRequest(format!(
                "{}: the database name is missing",
                d.path.display()
            )));
        }
        steps.push(Step::Df {
            path: under_roots(roots, &d.path)?,
            db: d.db.trim().to_string(),
        });
    }
    if let Some(dir) = spec.abl_dir {
        steps.push(Step::Abl {
            dir: under_roots(roots, &dir)?,
        });
    }
    if let Some(d) = spec.docs {
        if d.concept_type.trim().is_empty() {
            return Err(ApiError::BadRequest(
                "documents: the sheet type is missing".into(),
            ));
        }
        let mut opts = DocOptions::new(d.concept_type.trim());
        opts.key = d
            .key
            .filter(|k| !k.trim().is_empty())
            .map(|k| {
                regex::Regex::new(&k).map_err(|e| {
                    ApiError::BadRequest(format!("documents: key is not a regex: {e}"))
                })
            })
            .transpose()?;
        opts.fallback_type = d.fallback_type.filter(|t| !t.trim().is_empty());
        steps.push(Step::Docs {
            dir: under_roots(roots, &d.dir)?,
            opts,
        });
    }
    if steps.is_empty() {
        return Err(ApiError::BadRequest("nothing to import".into()));
    }
    Ok(steps)
}

/// The roots the server reads from, and the import running if one is.
async fn info(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Value>, ApiError> {
    admin_only(&ctx)?;
    Ok(Json(json!({
        "roots": s.import_roots,
        "running": s.jobs.running(KIND, LABEL),
    })))
}

/// Start the import as a job; its id.
async fn start(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
    Json(spec): Json<CodeImport>,
) -> Result<Json<Value>, ApiError> {
    let by = admin_only(&ctx)?;
    let steps = check(&s.import_roots, spec)?;
    if let Some(id) = s.jobs.running(KIND, LABEL) {
        return Err(ApiError::BadRequest(format!(
            "a code import is already running (job {id})"
        )));
    }
    let st = s.clone();
    let id = s.jobs.start(KIND, LABEL, &by, move |job| async move {
        run(st, steps, job).await
    });
    Ok(Json(json!({ "job": id })))
}

/// Ingest one reader's records under the single-writer lock.
async fn ingest<S: Source + ?Sized>(
    st: &AppState,
    src: &mut S,
    from_xref: bool,
) -> Result<Value, String> {
    let _w = st.writer.lock().await;
    let stats = ingest_records_with(
        src,
        &st.graph,
        Some(st.store.as_ref()),
        IngestOptions::software(false, false, from_xref),
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "concepts": stats.concepts,
        "relations": stats.relations,
        "updated": stats.updated,
        "unchanged": stats.unchanged,
    }))
}

async fn run(st: AppState, steps: Vec<Step>, job: JobHandle) -> Result<Value, String> {
    let total = steps.len() as u64;
    let mut reports = Vec::with_capacity(steps.len());
    for (i, step) in steps.into_iter().enumerate() {
        if job.cancelled() {
            return Err("cancelled".into());
        }
        job.progress(i as u64, Some(total));
        let name = step.name();
        let graph = st.graph.clone();
        let mut report = match step {
            Step::Xref { dir, roots } => {
                job.log(format!("reading the cross-references in {}", dir.display()));
                let (mut src, parsed) = tokio::task::spawn_blocking(move || {
                    XrefSource::from_path(&dir, &roots, None).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, true).await?;
                r["bytes"] = json!(parsed.bytes);
                r["refused"] = json!(parsed.errors.len());
                r
            }
            Step::Df { path, db } => {
                job.log(format!("reading the schema dump {} ({db})", path.display()));
                let (mut src, tables) = tokio::task::spawn_blocking(move || {
                    DfSource::from_graph(&path, &db, &graph).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, false).await?;
                r["tables"] = json!(tables);
                r
            }
            Step::Abl { dir } => {
                job.log(format!("scanning the sources in {}", dir.display()));
                let (mut src, scanned) = tokio::task::spawn_blocking(move || {
                    AblSource::from_graph(&dir, &graph, None).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, false).await?;
                r["files"] = json!(scanned.file_count);
                r["unreadable"] = json!(scanned.errors.len());
                r
            }
            Step::Docs { dir, opts } => {
                job.log(format!("reading the documents in {}", dir.display()));
                let (mut src, rep) =
                    DocSource::from_graph(&dir, &opts, &graph).map_err(|e| e.to_string())?;
                let mut r = ingest(&st, &mut src, false).await?;
                r["files"] = json!(rep.files);
                r["attached"] = json!(rep.attached);
                r["unmatched"] = json!(rep.unmatched);
                r
            }
        };
        report["step"] = json!(name);
        job.log(format!("{name}: {report}"));
        reports.push(report);
    }
    job.progress(total, Some(total));
    // The index learns the new sheets in one pass, as after any bulk load.
    job.log("rebuilding the search index");
    st.index.reindex_all();
    Ok(json!({ "steps": reports }))
}

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/imports/code", get(info).post(start))
        .with_state(state)
}
