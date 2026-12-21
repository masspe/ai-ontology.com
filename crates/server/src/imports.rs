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

use axum::extract::{Query, State};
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

    /// The layer the step's records belong to (their `origin`).
    fn origin(&self) -> &'static str {
        match self {
            Step::Xref { .. } => "code",
            Step::Df { .. } => "schema",
            Step::Abl { .. } => "source",
            Step::Docs { .. } => "document",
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

/// Entries a folder listing stops at: a picker is for navigating, not for
/// reading a corpus.
const BROWSE_CAP: usize = 2_000;

/// The path as the user sees it: without the `\\?\` verbatim prefix that
/// canonicalizing adds on Windows.
fn shown(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s)
}

#[derive(Debug, Deserialize)]
pub struct Browse {
    #[serde(default)]
    pub path: String,
}

/// The folders and files directly under `dir`, folders first then by name;
/// at most `BROWSE_CAP`, and whether some were left out.
fn list_dir(dir: &Path) -> std::io::Result<(Vec<Value>, bool)> {
    let mut all: Vec<(bool, String, PathBuf)> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (
                !is_dir,
                e.file_name().to_string_lossy().into_owned(),
                e.path(),
            )
        })
        .collect();
    all.sort_by_key(|(file, name, _)| (*file, name.to_lowercase()));
    let truncated = all.len() > BROWSE_CAP;
    all.truncate(BROWSE_CAP);
    let entries = all
        .into_iter()
        .map(|(file, name, path)| json!({ "name": name, "path": shown(&path), "dir": !file }))
        .collect();
    Ok((entries, truncated))
}

/// `GET /imports/browse?path=` — what the path picker shows: the import
/// roots when `path` is empty, else the folder's entries and its parent
/// (`""` back at a root). Under the roots only, like the import itself.
async fn browse(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
    Query(q): Query<Browse>,
) -> Result<Json<Value>, ApiError> {
    admin_only(&ctx)?;
    if q.path.is_empty() {
        let entries: Vec<Value> = s
            .import_roots
            .iter()
            .map(|r| json!({ "name": shown(r), "path": shown(r), "dir": true }))
            .collect();
        return Ok(Json(
            json!({ "path": "", "parent": null, "entries": entries, "truncated": false }),
        ));
    }
    let dir = under_roots(&s.import_roots, Path::new(&q.path))?;
    if !dir.is_dir() {
        return Err(ApiError::BadRequest(format!("{} is not a folder", q.path)));
    }
    let at_root = s
        .import_roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .any(|r| r == dir);
    let parent = if at_root {
        String::new()
    } else {
        dir.parent().map(shown).unwrap_or_default()
    };
    let here = dir.clone();
    let (entries, truncated) = tokio::task::spawn_blocking(move || list_dir(&here))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?
        .map_err(|e| ApiError::BadRequest(format!("{}: {e}", q.path)))?;
    Ok(Json(json!({
        "path": shown(&dir),
        "parent": parent,
        "entries": entries,
        "truncated": truncated,
    })))
}

/// Entries a scan reads at most: a corpus is big, a scan is a look.
const SCAN_CAP: usize = 300_000;

/// What one folder holds for the import, found by convention: the
/// cross-reference files, the dumps, the sources, the help pages — so one
/// path is enough and the four are filled for the person to check.
#[derive(Debug, Default, serde::Serialize)]
pub struct Scan {
    pub xref_dir: Option<String>,
    pub xref_files: usize,
    /// The compile roots the cross-references name, found by matching
    /// their absolute paths against the sources found.
    pub xref_roots: Vec<String>,
    pub df: Vec<ScanDf>,
    pub abl_dir: Option<String>,
    pub abl_files: usize,
    pub docs_dir: Option<String>,
    pub docs_files: usize,
    /// The folder held more than the scan reads.
    pub truncated: bool,
}

#[derive(Debug, serde::Serialize)]
pub struct ScanDf {
    pub path: String,
    /// A proposal from the file name (its leading letters), to check.
    pub db: String,
}

/// The deepest folder every path is under.
fn common_dir(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut it = paths.iter();
    let mut common: Vec<_> = it.next()?.parent()?.components().collect();
    for p in it {
        let comps: Vec<_> = p.parent()?.components().collect();
        let n = common
            .iter()
            .zip(&comps)
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(n);
    }
    Some(common.iter().collect())
}

/// The compile roots: for each absolute path a cross-reference names, the
/// longest tail that exists under `abl_dir` is the source's own path and
/// what precedes it is a root.
fn roots_from(xrefs: &[PathBuf], abl_dir: &Path) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    for x in xrefs.iter().take(10) {
        let Ok(f) = ontology_io::parse_xref_file(x, &[]) else {
            continue;
        };
        for p in std::iter::once(&f.program).chain(f.includes.iter()) {
            let absolute = p.contains(':') || p.starts_with('/');
            if !absolute {
                continue;
            }
            let comps: Vec<&str> = p.split('/').filter(|c| !c.is_empty()).collect();
            for k in (1..comps.len()).rev() {
                let tail = comps[comps.len() - k..].join("/");
                if abl_dir.join(&tail).is_file() {
                    let root = p[..p.len() - tail.len()].trim_end_matches('/').to_string();
                    if !roots.contains(&root) {
                        roots.push(root);
                    }
                    break;
                }
            }
        }
    }
    roots
}

fn scan_dir(dir: &Path) -> Scan {
    let mut xrefs = Vec::new();
    let mut dfs = Vec::new();
    let mut abl = Vec::new();
    let mut htm: std::collections::BTreeMap<PathBuf, usize> = Default::default();
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    let mut truncated = false;
    'walk: while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.filter_map(Result::ok) {
            seen += 1;
            if seen > SCAN_CAP {
                truncated = true;
                break 'walk;
            }
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                if !name.starts_with('.') && !["node_modules", "target"].contains(&name.as_str()) {
                    stack.push(p);
                }
                continue;
            }
            if name.ends_with(".xref.xml") {
                xrefs.push(p);
            } else if let Some(ext) = name.rsplit('.').next().filter(|_| name.contains('.')) {
                match ext {
                    "df" => dfs.push(p),
                    "p" | "w" | "i" | "cls" => abl.push(p),
                    "htm" | "html" => {
                        if let Some(parent) = p.parent() {
                            *htm.entry(parent.to_path_buf()).or_default() += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    xrefs.sort();
    dfs.sort();
    abl.sort();
    let abl_dir = common_dir(&abl);
    let (docs_dir, docs_files) = htm
        .iter()
        .max_by_key(|(_, n)| **n)
        .map(|(d, n)| (Some(shown(d)), *n))
        .unwrap_or((None, 0));
    Scan {
        xref_dir: common_dir(&xrefs).map(|d| shown(&d)),
        xref_files: xrefs.len(),
        xref_roots: abl_dir
            .as_deref()
            .map(|a| roots_from(&xrefs, a))
            .unwrap_or_default(),
        df: dfs
            .iter()
            .map(|p| ScanDf {
                path: shown(p),
                db: p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .to_lowercase(),
            })
            .collect(),
        abl_dir: abl_dir.map(|d| shown(&d)),
        abl_files: abl.len(),
        docs_dir,
        docs_files,
        truncated,
    }
}

/// `GET /imports/scan?path=` — one folder looked at: what it holds for
/// each step, by convention, for the form to fill. Under the roots only.
async fn scan(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
    Query(q): Query<Browse>,
) -> Result<Json<Scan>, ApiError> {
    admin_only(&ctx)?;
    let dir = under_roots(&s.import_roots, Path::new(&q.path))?;
    if !dir.is_dir() {
        return Err(ApiError::BadRequest(format!("{} is not a folder", q.path)));
    }
    let found = tokio::task::spawn_blocking(move || scan_dir(&dir))
        .await
        .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(Json(found))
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
    origin: &'static str,
) -> Result<Value, String> {
    let _w = st.writer.lock().await;
    let stats = ingest_records_with(
        src,
        &st.graph,
        Some(st.store.as_ref()),
        IngestOptions::software(false, false, from_xref).with_origin(origin),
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
    // The index rebuild at the end is the last step: the bar reaches the
    // end only once the search knows the new sheets.
    let total = steps.len() as u64 + 1;
    let mut reports = Vec::with_capacity(steps.len());
    for (i, step) in steps.into_iter().enumerate() {
        if job.cancelled() {
            return Err("cancelled".into());
        }
        job.progress(i as u64, Some(total));
        let name = step.name();
        let origin = step.origin();
        let graph = st.graph.clone();
        let mut report = match step {
            Step::Xref { dir, roots } => {
                job.log(format!("reading the cross-references in {}", dir.display()));
                let (mut src, parsed) = tokio::task::spawn_blocking(move || {
                    XrefSource::from_path(&dir, &roots, None).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, true, origin).await?;
                r["bytes"] = json!(parsed.bytes);
                r["refused"] = json!(parsed.errors.len());
                r
            }
            Step::Df { path, db } => {
                job.log(format!("reading the schema dump {} ({db})", path.display()));
                let name = db.clone();
                let (mut src, tables) = tokio::task::spawn_blocking(move || {
                    DfSource::from_graph(&path, &db, &graph).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, false, origin).await?;
                r["tables"] = json!(tables);
                r["db"] = json!(name);
                r
            }
            Step::Abl { dir } => {
                job.log(format!("scanning the sources in {}", dir.display()));
                let (mut src, scanned) = tokio::task::spawn_blocking(move || {
                    AblSource::from_graph(&dir, &graph, None).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let mut r = ingest(&st, &mut src, false, origin).await?;
                r["files"] = json!(scanned.file_count);
                r["unreadable"] = json!(scanned.errors.len());
                r
            }
            Step::Docs { dir, opts } => {
                job.log(format!("reading the documents in {}", dir.display()));
                let (mut src, rep) =
                    DocSource::from_graph(&dir, &opts, &graph).map_err(|e| e.to_string())?;
                let mut r = ingest(&st, &mut src, false, origin).await?;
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
    // The index learns the new sheets in one pass, as after any bulk load.
    job.progress(total - 1, Some(total));
    job.log("rebuilding the search index");
    st.index.reindex_all();
    job.progress(total, Some(total));
    job.log("search index rebuilt");
    Ok(json!({ "steps": reports }))
}

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/imports/code", get(info).post(start))
        .route("/imports/browse", get(browse))
        .route("/imports/scan", get(scan))
        .with_state(state)
}
