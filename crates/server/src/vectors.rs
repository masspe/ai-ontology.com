// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! The vector half of the search, rebuilt when someone asks, never at a
//! start: `GET /index/vectors` says which embedder the index runs on and
//! how many sheets have a vector; `POST /index/vectors` rebuilds them with
//! the provider of the settings as a job (progress, cancel, one at a
//! time); `POST /settings/embeddings/test` probes that provider with one
//! text. Once the job is over, batches go offline again, so an import or
//! a restart spends nothing until the next click.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use ontology_index::{CachedEmbedder, Embedder};
use ontology_rag::RemoteEmbedder;
use serde::Serialize;
use serde_json::{json, Value};

use crate::jobs::JobStatus;
use crate::sources::admin_only;
use crate::{ApiError, AppState, AuthContext, LlmOverrides};

pub const KIND: &str = "vectors";

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/index/vectors", get(status).post(start))
        .route("/settings/embeddings/test", post(test))
        .with_state(state)
}

/// The rebuild running, if one is: one at a time, whatever the model.
fn running(s: &AppState) -> Option<u64> {
    s.jobs
        .list()
        .into_iter()
        .find(|j| j.kind == KIND && j.status == JobStatus::Running)
        .map(|j| j.id)
}

async fn status(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Value>, ApiError> {
    admin_only(&ctx)?;
    let llm = s.settings.read().llm.clone();
    Ok(Json(json!({
        "provider": llm.embedding_provider,
        "model": llm.embedding_model,
        "embedder": s.index.embedder_name(),
        "dim": s.index.vector_dim(),
        "sheets": s.graph.concept_count(),
        "embedded": s.index.vectors_filled(),
        "job": running(&s),
    })))
}

#[derive(Serialize)]
struct TestResponse {
    ok: bool,
    provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    /// The vectors' length, when the provider answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    dim: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// One text to the provider the body names (or the settings'): never an
/// HTTP error for a provider-side failure, read `ok`.
async fn test(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
    Json(ov): Json<LlmOverrides>,
) -> Result<Json<TestResponse>, ApiError> {
    admin_only(&ctx)?;
    let llm = s.settings.read().llm.clone();
    let creds = match crate::embedding_creds(&llm, Some(&ov)) {
        Ok(c) => c,
        Err(error) => {
            return Ok(Json(TestResponse {
                ok: false,
                provider: ov.provider.unwrap_or(llm.embedding_provider),
                model: None,
                dim: None,
                error: Some(error),
            }))
        }
    };
    let (provider, model) = (creds.provider.clone(), creds.model.clone());
    // shortcut: every probe builds a client that lives for the process (a
    // small runtime); make the probe a plain request if the button is hit
    // often.
    let probed = tokio::task::spawn_blocking(move || {
        RemoteEmbedder::connect(creds.api_key, creds.base_url, creds.model)
    })
    .await
    .map_err(|e| ApiError::Store(e.to_string()))?;
    Ok(Json(match probed {
        Ok(e) => TestResponse {
            ok: true,
            provider,
            model: Some(model),
            dim: Some(e.dim()),
            error: None,
        },
        Err(e) => TestResponse {
            ok: false,
            provider,
            model: Some(model),
            dim: None,
            error: Some(e.to_string()),
        },
    }))
}

/// Rebuild the vectors with the provider of the settings: the client is
/// connected here (a bad key or model is this error, not a failed job),
/// the index switches to it at once — the words keep finding every sheet
/// while the rows fill — and the job reports a sheet count as it goes.
async fn start(
    State(s): State<AppState>,
    ctx: Option<Extension<AuthContext>>,
) -> Result<Json<Value>, ApiError> {
    let by = admin_only(&ctx)?;
    if let Some(id) = running(&s) {
        return Err(ApiError::BadRequest(format!(
            "the vectors are already being computed (job {id})"
        )));
    }
    let llm = s.settings.read().llm.clone();
    let creds = crate::embedding_creds(&llm, None).map_err(ApiError::BadRequest)?;
    let model = creds.model.clone();
    let remote = tokio::task::spawn_blocking(move || {
        RemoteEmbedder::connect(creds.api_key, creds.base_url, creds.model)
    })
    .await
    .map_err(|e| ApiError::Store(e.to_string()))?
    .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let path = crate::embedding_cache_path(s.data_dir.as_deref(), &remote.name());
    crate::prune_embedding_caches(&path);
    let cached = Arc::new(CachedEmbedder::open(Arc::new(remote), path));
    s.index.set_embedder(cached.clone());

    let st = s.clone();
    let label = model.clone();
    let id = s.jobs.start(KIND, &label, &by, move |job| async move {
        job.log(format!("computing the vectors with {model}"));
        let index = st.index.clone();
        let h = job.clone();
        let embedded = tokio::task::spawn_blocking(move || {
            index.reindex_vectors(
                &|done, total| h.progress(done as u64, Some(total as u64)),
                &|| h.cancelled(),
            )
        })
        .await
        .map_err(|e| e.to_string());
        // Whatever happened, no batch asks the provider from here on.
        cached.set_batches_online(false);
        st.index.flush();
        let embedded = embedded?;
        let filled = st.index.vectors_filled();
        job.log(format!("{filled} sheets have a vector"));
        Ok(json!({
            "model": model,
            "dim": st.index.vector_dim(),
            "sheets": embedded,
            "embedded": filled,
        }))
    });
    Ok(Json(json!({ "job": id })))
}
