// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! The vectors rebuilt on demand: `GET /index/vectors`, the probe, the job
//! with its progress and cache, and a start that reads the cache without a
//! request. The provider is a loopback server that counts what it is asked.

mod hardening_common;

use hardening_common::*;
use http::StatusCode;
use ontology_graph::OntologyGraph;
use ontology_server::{build_router, configured_embedder, AppState, Settings};
use ontology_storage::{MemoryStore, Store};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// `POST /v1/embeddings` answers a 3-vector per input (its length, 1, 0.5)
/// and counts the requests; `/bad/v1/embeddings` is a 401.
async fn fake_provider() -> (String, Arc<AtomicUsize>) {
    use axum::{routing::post, Json, Router};
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    let embeddings = move |Json(body): Json<Value>| {
        let seen = seen.clone();
        async move {
            seen.fetch_add(1, Ordering::Relaxed);
            let data: Vec<Value> = body["input"]
                .as_array()
                .map(|xs| {
                    xs.iter()
                        .enumerate()
                        .map(|(i, x)| {
                            json!({ "index": i, "embedding": [x.as_str().map_or(0, str::len) as f32, 1.0, 0.5] })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Json(json!({ "data": data }))
        }
    };
    async fn unauthorized() -> (StatusCode, &'static str) {
        (StatusCode::UNAUTHORIZED, "{\"error\":\"bad key\"}")
    }
    let router = Router::new()
        .route("/v1/embeddings", post(embeddings))
        .route("/bad/v1/embeddings", post(unauthorized));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, hits)
}

fn tempdir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ontology-vectors-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn wait_job(state: &AppState, id: u64) -> Value {
    for _ in 0..3000 {
        let j = state.jobs.get(id).unwrap();
        if j.status != ontology_server::jobs::JobStatus::Running {
            return serde_json::to_value(j).unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("job {id} still running");
}

async fn app_with_sheets(data_dir: &std::path::Path) -> (axum::Router, AppState) {
    let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let graph = OntologyGraph::with_arc(ontology());
    let mut state = state_with(store, graph);
    state.data_dir = Some(data_dir.to_path_buf());
    let app = build_router(state.clone());
    for name in ["alpha", "beta", "gamma"] {
        let (st, v) = call(
            &app,
            "POST",
            "/concepts",
            Some(json!({ "id": 0, "concept_type": "Topic", "name": name })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    (app, state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_vectors_are_rebuilt_on_demand_and_a_start_reads_the_cache_without_a_request() {
    let (base, hits) = fake_provider().await;
    let dir = tempdir("job");
    let (app, state) = app_with_sheets(&dir).await;

    // Before any provider: the built-in vectors, every sheet scored.
    let (st, v) = call(&app, "GET", "/index/vectors", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(v["embedder"].as_str().unwrap().starts_with("hash-"), "{v}");
    assert_eq!(v["sheets"], 3);
    assert_eq!(v["embedded"], 3);
    assert_eq!(v["provider"], "none");
    assert!(v["job"].is_null());

    // Without a provider: nothing to probe, nothing to start.
    let (_, v) = call(&app, "POST", "/settings/embeddings/test", Some(json!({}))).await;
    assert_eq!(v["ok"], false, "{v}");
    assert!(v["error"].as_str().unwrap().contains("no provider"), "{v}");
    let (st, v) = call(&app, "POST", "/index/vectors", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    let (st, v) = call(
        &app,
        "PATCH",
        "/settings",
        Some(json!({ "llm": {
            "openai_api_key": "k-1", "openai_base_url": base,
            "embedding_provider": "openai", "embedding_model": "emb-3"
        } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // The probe: one text, the dimension back; a chat-only provider is refused
    // before any request; the form's values are used unsaved.
    let (_, v) = call(&app, "POST", "/settings/embeddings/test", Some(json!({}))).await;
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["dim"], 3);
    assert_eq!(v["model"], "emb-3");
    assert_eq!(v["provider"], "openai");
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    let (_, v) = call(
        &app,
        "POST",
        "/settings/embeddings/test",
        Some(json!({ "provider": "anthropic", "model": "x" })),
    )
    .await;
    assert_eq!(v["ok"], false, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Anthropic"), "{v}");
    let (_, v) = call(
        &app,
        "POST",
        "/settings/embeddings/test",
        Some(json!({ "base_url": format!("{base}/bad") })),
    )
    .await;
    assert_eq!(v["ok"], false, "{v}");
    assert!(v["error"].as_str().unwrap().contains("401"), "{v}");
    assert_eq!(
        hits.load(Ordering::Relaxed),
        1,
        "the 401 route is not counted"
    );

    // The job: the index switches to the provider, every sheet gets a vector.
    let (st, v) = call(&app, "POST", "/index/vectors", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let id = v["job"].as_u64().unwrap();
    let job = wait_job(&state, id).await;
    assert_eq!(job["status"], "done", "{job}");
    assert_eq!(job["kind"], "vectors");
    assert_eq!(job["label"], "emb-3");
    assert_eq!(job["progress"], 3);
    assert_eq!(job["total"], 3);
    assert_eq!(job["result"]["embedded"], 3, "{job}");
    assert_eq!(job["result"]["dim"], 3);
    assert_eq!(hits.load(Ordering::Relaxed), 3, "probe + one batch");

    let (_, v) = call(&app, "GET", "/index/vectors", None).await;
    assert_eq!(v["embedder"], format!("emb-3@{base}"), "{v}");
    assert_eq!(v["dim"], 3);
    assert_eq!(v["embedded"], 3);
    assert!(v["job"].is_null());
    let cache = dir.join("embeddings");
    assert!(
        std::fs::read_dir(&cache).unwrap().count() == 1,
        "one cache file"
    );

    // Again: the cache answers, only the probe goes out.
    let (_, v) = call(&app, "POST", "/index/vectors", None).await;
    let job = wait_job(&state, v["job"].as_u64().unwrap()).await;
    assert_eq!(job["status"], "done", "{job}");
    assert_eq!(hits.load(Ordering::Relaxed), 4);

    // A new sheet after the job scores by its words until the next click:
    // the batch is offline, a single sheet typed in still asks.
    let before = hits.load(Ordering::Relaxed);
    let (st, v) = call(
        &app,
        "POST",
        "/concepts",
        Some(json!({ "id": 0, "concept_type": "Topic", "name": "delta" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(hits.load(Ordering::Relaxed), before + 1);
    state.index.reindex_all();
    assert_eq!(
        hits.load(Ordering::Relaxed),
        before + 1,
        "a reindex asks nothing"
    );
    let (_, v) = call(&app, "GET", "/index/vectors", None).await;
    assert_eq!(v["sheets"], 4);
    assert_eq!(v["embedded"], 4, "delta was embedded on arrival");

    // A start: the cache header gives the model and dimension, no request;
    // what the cache knows is served, the rest is a zero vector.
    let settings: Settings = state.settings.read().clone();
    let e = configured_embedder(&settings, Some(&dir)).unwrap().unwrap();
    assert_eq!(e.name(), format!("emb-3@{base}"));
    assert_eq!(e.dim(), 3);
    let at_start = hits.load(Ordering::Relaxed);
    let vs = e.embed_batch(&["alpha", "never seen"]);
    assert_eq!(vs[0], vec![5.0, 1.0, 0.5]);
    assert_eq!(vs[1], vec![0.0; 3]);
    assert_eq!(
        hits.load(Ordering::Relaxed),
        at_start,
        "no request at a start"
    );

    // No cache yet (another model): said, the built-in one serves.
    let mut other = settings.clone();
    other.llm.embedding_model = "emb-new".into();
    let err = configured_embedder(&other, Some(&dir)).err().unwrap();
    assert!(err.contains("no vectors computed yet"), "{err}");
    other.llm.embedding_provider = "none".into();
    assert!(configured_embedder(&other, Some(&dir)).unwrap().is_none());
    other.llm.embedding_provider = "anthropic".into();
    other.llm.anthropic_api_key = "k-2".into();
    let err = configured_embedder(&other, Some(&dir)).err().unwrap();
    assert!(err.contains("no embeddings API"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_that_refuses_is_a_bad_request_not_a_failed_job() {
    let (base, _hits) = fake_provider().await;
    let dir = tempdir("refused");
    let (app, _state) = app_with_sheets(&dir).await;
    call(
        &app,
        "PATCH",
        "/settings",
        Some(json!({ "llm": {
            "openai_api_key": "k-1", "openai_base_url": format!("{base}/bad"),
            "embedding_provider": "openai", "embedding_model": "emb-3"
        } })),
    )
    .await;
    let (st, v) = call(&app, "POST", "/index/vectors", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v.to_string().contains("401"), "{v}");
    let (_, v) = call(&app, "GET", "/index/vectors", None).await;
    assert!(
        v["embedder"].as_str().unwrap().starts_with("hash-"),
        "the index did not switch"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
