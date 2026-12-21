// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The code import as a job: the paths must lie under an import root, the
// steps run in order and report, the index learns the sheets; a second
// import while one runs is refused; everything is for administrators.

mod hardening_common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use hardening_common::call_as as call;
use hardening_common::*;
use http::StatusCode;
use ontology_graph::OntologyGraph;
use ontology_server::auth::{UserAuth, UserStore};
use ontology_server::{build_router_with_config, AppState, JwtAuth, RouterConfig};
use ontology_storage::{MemoryStore, Store};
use serde_json::{json, Value};

const SECRET: &[u8] = b"test-secret-for-the-built-in-auth";

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ontology-imports-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The io crate's fixtures copied under `root`, which becomes the import
/// root: `xref/`, `appdb.df`, `abl/`, `docs/`.
fn corpus(root: &Path) {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../io/tests/fixtures");
    let copy_dir = |from: PathBuf, to: PathBuf| {
        std::fs::create_dir_all(&to).unwrap();
        for e in std::fs::read_dir(&from).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                let sub = to.join(e.file_name());
                std::fs::create_dir_all(&sub).unwrap();
                for f in std::fs::read_dir(e.path()).unwrap() {
                    let f = f.unwrap();
                    if f.file_type().unwrap().is_file() {
                        std::fs::copy(f.path(), sub.join(f.file_name())).unwrap();
                    }
                }
            } else {
                std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    };
    copy_dir(fixtures.join("xref"), root.join("xref"));
    copy_dir(fixtures.join("abl"), root.join("abl"));
    copy_dir(fixtures.join("docs"), root.join("docs"));
    std::fs::copy(fixtures.join("df/appdb.df"), root.join("appdb.df")).unwrap();
}

struct World {
    app: Router,
    admin: String,
    state: AppState,
    root: PathBuf,
}

async fn world(tag: &str, roots: Vec<PathBuf>) -> World {
    let dir = tempdir(tag);
    let root = dir.join("corpus");
    corpus(&root);
    let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let graph = OntologyGraph::with_arc(ontology());
    let mut state = state_with(store, graph);
    state.import_roots = roots;
    let app = build_router_with_config(
        state.clone(),
        RouterConfig {
            bearer_token: None,
            jwt: Some(JwtAuth::from_secret(SECRET.to_vec())),
            rate_limit: None,
            users: Some(UserAuth {
                store: Arc::new(UserStore::open(dir.join("users.json")).unwrap()),
                allow_signup: true,
            }),
            web_dir: None,
            audit: None,
        },
    );
    let (st, v) = call(
        &app,
        "POST",
        "/auth/signup",
        None,
        Some(json!({ "email": "admin@example.com", "name": "Admin", "password": "Passw0rd!x" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let admin = v["token"].as_str().unwrap().to_string();
    World {
        app,
        admin,
        state,
        root,
    }
}

async fn wait_job(w: &World, id: u64) -> Value {
    for _ in 0..3000 {
        let j = w.state.jobs.get(id).unwrap();
        if j.status != ontology_server::jobs::JobStatus::Running {
            return serde_json::to_value(j).unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("job {id} still running");
}

#[tokio::test]
async fn the_code_is_imported_in_order_from_the_server_disk() {
    let w0 = world("none", Vec::new()).await;
    // Without a root the server reads nothing for a request.
    let (st, v) = call(
        &w0.app,
        "POST",
        "/imports/code",
        Some(&w0.admin),
        Some(json!({ "xref_dir": w0.root.join("xref") })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(error_text(&v).contains("--import-root"), "{v}");

    let w = world("ok", vec![std::env::temp_dir()]).await;
    let (st, v) = call(&w.app, "GET", "/imports/code", Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["roots"].as_array().unwrap().len(), 1);
    assert!(v["running"].is_null());

    // Outside the root, missing, or empty: refused before any job starts.
    for (body, needle) in [
        (
            json!({ "xref_dir": std::env::temp_dir().join("..") }),
            "outside",
        ),
        (json!({ "xref_dir": w.root.join("nope") }), "nope"),
        (
            json!({ "df": [{ "path": w.root.join("appdb.df"), "db": " " }] }),
            "database name",
        ),
        (
            json!({ "docs": { "dir": w.root.join("docs"), "concept_type": "Screen", "key": "(" } }),
            "regex",
        ),
        (json!({}), "nothing to import"),
    ] {
        let (st, v) = call(&w.app, "POST", "/imports/code", Some(&w.admin), Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(error_text(&v).contains(needle), "{v}");
    }

    // The four steps, in order, as one job.
    let (st, v) = call(
        &w.app,
        "POST",
        "/imports/code",
        Some(&w.admin),
        Some(json!({
            "xref_dir": w.root.join("xref"),
            "xref_roots": ["src"],
            "df": [{ "path": w.root.join("appdb.df"), "db": "appdb" }],
            "abl_dir": w.root.join("abl"),
            "docs": { "dir": w.root.join("docs"), "concept_type": "Screen", "key": r"\(([a-z]{2}\d{3}[a-z0-9]*)\)" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let id = v["job"].as_u64().unwrap();
    let (st, v) = call(&w.app, "GET", "/imports/code", Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK);
    let job = wait_job(&w, id).await;
    assert_eq!(job["status"], "done", "{job}");
    assert_eq!(job["kind"], "import");
    // Four steps and the index rebuild: the bar ends on the rebuild.
    assert_eq!(job["progress"], 5);
    assert_eq!(job["total"], 5);
    assert_eq!(job["message"], "search index rebuilt");
    assert_eq!(job["result"]["steps"][1]["db"], "appdb");
    let steps: Vec<&str> = job["result"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["xref", "df", "abl", "docs"]);
    assert!(
        job["result"]["steps"][0]["concepts"].as_u64().unwrap() > 0,
        "{job}"
    );
    assert!(
        job["result"]["steps"][1]["tables"].as_u64().unwrap() > 0,
        "{job}"
    );
    // `running` named the job while it ran, or is null now; either way it is a number or null.
    assert!(v["running"].is_null() || v["running"] == json!(id));

    // The sheets are there and the index knows them.
    let (st, v) = call(
        &w.app,
        "GET",
        "/concepts?type=Table&limit=5",
        Some(&w.admin),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!v["concepts"].as_array().unwrap().is_empty(), "{v}");
    let (st, v) = call(
        &w.app,
        "POST",
        "/retrieve",
        Some(&w.admin),
        Some(json!({ "query": "gl100", "limit": 3 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // A re-import is an upsert: nothing new, nothing lost.
    let (st, v) = call(
        &w.app,
        "POST",
        "/imports/code",
        Some(&w.admin),
        Some(json!({ "df": [{ "path": w.root.join("appdb.df"), "db": "appdb" }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let again = wait_job(&w, v["job"].as_u64().unwrap()).await;
    assert_eq!(again["status"], "done", "{again}");
    assert_eq!(again["result"]["steps"][0]["concepts"], 0, "{again}");
}

/// A query value: everything but unreserved characters percent-encoded.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn the_picker_browses_the_roots_and_nothing_outside() {
    let w = world("browse", vec![std::env::temp_dir()]).await;
    // No path: the roots.
    let (st, v) = call(&w.app, "GET", "/imports/browse", Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(v["parent"].is_null());
    assert_eq!(v["entries"].as_array().unwrap().len(), 1);
    assert_eq!(v["entries"][0]["dir"], true);
    let root_shown = v["entries"][0]["path"].as_str().unwrap().to_string();
    assert!(!root_shown.starts_with(r"\\?\"), "{root_shown}");

    // A root: its parent is "" (back to the roots); folders first, by name.
    let uri = format!("/imports/browse?path={}", enc(&root_shown));
    let (st, v) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["parent"], "");
    assert_eq!(v["truncated"], false);

    // The corpus: three folders then the dump; each entry carries its path.
    let uri = format!("/imports/browse?path={}", enc(&w.root.to_string_lossy()));
    let (st, v) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let names: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["abl", "docs", "xref", "appdb.df"]);
    assert_eq!(v["entries"][3]["dir"], false);
    assert!(v["entries"][3]["path"]
        .as_str()
        .unwrap()
        .ends_with("appdb.df"));
    assert_ne!(v["parent"], "");

    // Outside the roots, a file, a missing folder: refused.
    for (path, needle) in [
        (
            std::env::temp_dir()
                .join("..")
                .to_string_lossy()
                .into_owned(),
            "outside",
        ),
        (
            w.root.join("appdb.df").to_string_lossy().into_owned(),
            "not a folder",
        ),
        (w.root.join("nope").to_string_lossy().into_owned(), "nope"),
    ] {
        let uri = format!("/imports/browse?path={}", enc(&path));
        let (st, v) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(error_text(&v).contains(needle), "{v}");
    }

    // Listings stop at the cap.
    let big = w.root.join("big");
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..2_001 {
        std::fs::write(big.join(format!("f{i:04}.txt")), b"").unwrap();
    }
    let uri = format!("/imports/browse?path={}", enc(&big.to_string_lossy()));
    let (st, v) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["entries"].as_array().unwrap().len(), 2_000);
    assert_eq!(v["truncated"], true);

    // Without a root, and for a non-administrator: refused.
    let w0 = world("browse-none", Vec::new()).await;
    let (st, v) = call(
        &w0.app,
        "GET",
        "/imports/browse?path=x",
        Some(&w0.admin),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, _) = call(&w.app, "GET", "/imports/browse", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// One folder scanned: the four steps found by convention, the dumps
/// with a database name proposed, the compile roots read back from the
/// cross-references against the sources found.
#[tokio::test]
async fn one_folder_is_scanned_into_the_four_steps() {
    let w = world("scan", vec![std::env::temp_dir()]).await;
    // The source the fixture's cross-reference names, under the sources.
    let cls = w.root.join("abl/net/pr/gui");
    std::fs::create_dir_all(&cls).unwrap();
    std::fs::write(
        cls.join("schedule.cls"),
        "CLASS Net.pr.Gui.Schedule: END CLASS.",
    )
    .unwrap();
    std::fs::write(w.root.join("msec_definition.df"), "").unwrap();
    let uri = format!("/imports/scan?path={}", enc(&w.root.to_string_lossy()));
    let (st, v) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(v["xref_dir"].as_str().unwrap().ends_with("xref"), "{v}");
    assert!(v["xref_files"].as_u64().unwrap() >= 5, "{v}");
    assert_eq!(v["xref_roots"], json!(["d:/vendor/app/erp2"]), "{v}");
    assert!(v["abl_dir"].as_str().unwrap().ends_with("abl"), "{v}");
    assert!(v["abl_files"].as_u64().unwrap() >= 1);
    assert!(v["docs_dir"].as_str().unwrap().ends_with("docs"), "{v}");
    assert!(v["docs_files"].as_u64().unwrap() >= 1);
    let dfs: Vec<(String, String)> = v["df"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["path"]
                    .as_str()
                    .unwrap()
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap()
                    .to_string(),
                d["db"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        dfs,
        [
            ("appdb.df".to_string(), "appdb".to_string()),
            ("msec_definition.df".to_string(), "msec".to_string())
        ]
    );
    assert_eq!(v["truncated"], false);
    // A file, outside the roots, no administrator: refused.
    let uri = format!(
        "/imports/scan?path={}",
        enc(&w.root.join("appdb.df").to_string_lossy())
    );
    let (st, _) = call(&w.app, "GET", &uri, Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = call(&w.app, "GET", "/imports/scan?path=x", Some(&w.admin), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = call(
        &w.app,
        "GET",
        &format!("/imports/scan?path={}", enc(&w.root.to_string_lossy())),
        None,
        None,
    )
    .await;
    assert_ne!(st, StatusCode::OK);
}

#[tokio::test]
async fn only_administrators_and_one_at_a_time() {
    let w = world("auth", vec![std::env::temp_dir()]).await;
    let (st, _) = call(&w.app, "GET", "/imports/code", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = call(&w.app, "POST", "/imports/code", None, Some(json!({}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // While a job runs under the label, a second one is refused.
    let st_ = w.state.clone();
    let hold = Arc::new(tokio::sync::Notify::new());
    let gate = hold.clone();
    let id = st_
        .jobs
        .start("import", "code", "test", move |_job| async move {
            gate.notified().await;
            Ok(Value::Null)
        });
    let (st, v) = call(
        &w.app,
        "POST",
        "/imports/code",
        Some(&w.admin),
        Some(json!({ "df": [{ "path": w.root.join("appdb.df"), "db": "appdb" }] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(error_text(&v).contains(&format!("job {id}")), "{v}");
    hold.notify_one();
    wait_job(&w, id).await;
}
