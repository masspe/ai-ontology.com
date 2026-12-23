// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! The gauge: does retrieval point to the right place? For every dated
//! sheet of a type that names things (its `mentions_*` links — a ticket's
//! solution named a screen, a table), its own words are asked with only
//! the older sheets of the type as candidates, as on the day it came in.
//! It passes when one of the top results names one of the same things.
//! No pairs to pick, no one's time: the data judges itself. The limit,
//! stated: it measures the place, not the fix.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use ontology_graph::{ConceptId, PropertyValue, TraversalSpec};
use ontology_index::RetrievalRequest;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

use crate::jobs::{JobHandle, JobStatus};
use crate::sources::admin_only;
use crate::{ApiError, AppState, AuthContext};

#[derive(Deserialize)]
pub struct PlacesRequest {
    #[serde(rename = "type")]
    pub concept_type: String,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
}

fn default_top_k() -> usize {
    3
}

/// `POST /quality/places` (administrators): a job measuring one type; the
/// result on `GET /quality` and on the job.
pub async fn places(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<PlacesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let by = admin_only(&ctx)?;
    let ty = req.concept_type.trim().to_string();
    if !s.graph.ontology().concept_types.contains_key(&ty) {
        return Err(ApiError::BadRequest(format!("no type `{ty}`")));
    }
    if let Some(id) = s.jobs.running("quality", &ty) {
        return Err(ApiError::BadRequest(format!(
            "a measure of {ty} is already running (job {id})"
        )));
    }
    let top_k = req.top_k.clamp(1, 20);
    let st = s.clone();
    let label = ty.clone();
    let id = s.jobs.start("quality", &label, &by, move |job| async move {
        Ok(measure(&st, &ty, top_k, &job))
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": id }))))
}

/// The measure itself: `passed` of `total` dated, linked sheets; the
/// undated and the unlinked counted apart; up to twenty misses by name.
pub fn measure(s: &AppState, ty: &str, top_k: usize, job: &JobHandle) -> Value {
    let prefix = format!("mentions_{}_", ty.to_lowercase());
    let mention_types: Vec<String> = s
        .graph
        .ontology()
        .relation_types
        .keys()
        .filter(|r| r.starts_with(&prefix))
        .cloned()
        .collect();
    let named_by = |id: ConceptId| -> HashSet<ConceptId> {
        s.graph
            .outgoing_typed(id, &mention_types)
            .iter()
            .map(|r| r.target)
            .collect()
    };
    let sheets = s.graph.concepts_of_type(ty, false);
    let n = sheets.len() as u64;
    let (mut passed, mut total, mut undated, mut unlinked) = (0usize, 0usize, 0usize, 0usize);
    let mut misses: Vec<String> = Vec::new();
    for (i, c) in sheets.iter().enumerate() {
        if job.cancelled() {
            break;
        }
        job.progress(i as u64, Some(n));
        let Some(PropertyValue::Text(date)) = c.properties.get("date") else {
            undated += 1;
            continue;
        };
        let named = named_by(c.id);
        if named.is_empty() {
            unlinked += 1;
            continue;
        }
        total += 1;
        let (scored, _) = s.index.retrieve(&RetrievalRequest {
            query: format!("{} {}", c.name, c.description),
            top_k,
            concept_types: vec![ty.to_string()],
            before: Some(date.clone()),
            expansion: TraversalSpec {
                max_depth: 0,
                ..Default::default()
            },
            ..Default::default()
        });
        let hit = scored
            .iter()
            .filter(|r| r.id != c.id)
            .any(|r| named_by(r.id).iter().any(|t| named.contains(t)));
        if hit {
            passed += 1;
        } else if misses.len() < 20 {
            misses.push(c.name.clone());
        }
    }
    job.progress(n, Some(n));
    json!({
        "type": ty,
        "top_k": top_k,
        "passed": passed,
        "total": total,
        "undated": undated,
        "unlinked": unlinked,
        "misses": misses,
    })
}

/// `GET /quality`: the last finished measure of each type, newest first.
pub async fn latest(State(s): State<AppState>) -> Json<Value> {
    let mut seen: HashSet<String> = HashSet::new();
    let measures: Vec<Value> = s
        .jobs
        .list()
        .into_iter()
        .filter(|j| j.kind == "quality" && j.status == JobStatus::Done)
        .filter(|j| seen.insert(j.label.clone()))
        .filter_map(|j| {
            let mut r = j.result?;
            if let Some(o) = r.as_object_mut() {
                o.insert("finished_at".into(), json!(j.finished_at));
            }
            Some(r)
        })
        .collect();
    Json(json!({ "measures": measures }))
}
