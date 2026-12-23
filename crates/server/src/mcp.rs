// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Any model, through MCP. `POST /mcp` speaks the Model Context Protocol
//! over HTTP: one JSON-RPC 2.0 request per POST, the response as JSON, a
//! notification acknowledged with 202. Three read-only tools — `search`,
//! `sheet`, `ask` — over the same graph, the same clearances (an API key's)
//! and the same on-premises rule as the web page. A client gets a few
//! kilobytes of cited facts back, never a database. No session, no
//! stream: what a tool needs, nothing a tool does not.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use ontology_graph::{ConceptId, Relation};
use ontology_index::RetrievalRequest;
use serde_json::{json, Value};

use crate::{
    answer_question, audit, domains_of, ensure_visible, visibility_for, AppState, AuthContext,
};

/// The protocol revision answered to `initialize`.
const PROTOCOL: &str = "2025-06-18";
/// Links listed per direction on a sheet.
const LINKS_MAX: usize = 50;

type ToolOutcome = Result<(String, Option<audit::AuditNote>), String>;

pub async fn handle(
    State(s): State<AppState>,
    ctx: Option<axum::Extension<AuthContext>>,
    Json(req): Json<Value>,
) -> Response {
    // A notification carries no id: acknowledged, nothing to say.
    let Some(id) = req.get("id").cloned().filter(|v| !v.is_null()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let (result, note) = match method {
        "initialize" => (
            Ok(json!({
                "protocolVersion": PROTOCOL,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "ai-ontology", "version": env!("CARGO_PKG_VERSION") }
            })),
            None,
        ),
        "ping" => (Ok(json!({})), None),
        "tools/list" => (Ok(json!({ "tools": tools() })), None),
        "tools/call" => call_tool(&s, ctx.as_deref(), &params).await,
        _ => (Err((-32601, format!("method not found: {method}"))), None),
    };
    let body = match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    };
    let mut resp = Json(body).into_response();
    if let Some(n) = note {
        resp.extensions_mut().insert(n);
    }
    resp
}

fn tools() -> Value {
    json!([
        {
            "name": "search",
            "description": "Find the sheets a question is about (screens, programs, tables, tickets, work entries, people, …) by words and by meaning, with the links around them. One line per sheet with its #id. Use `sheet` for one of them, `ask` for a written answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "top_k": { "type": "integer", "default": 8, "description": "How many sheets, 1 to 50" },
                    "types": { "type": "array", "items": { "type": "string" }, "description": "Only these sheet types" },
                    "client": { "type": "string", "description": "The client the question is about: its sheets come first among near-equal results" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "sheet",
            "description": "One sheet by its #id: type, name, description, properties, and its links (what it names, what names it).",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer" } },
                "required": ["id"]
            }
        },
        {
            "name": "ask",
            "description": "A written answer grounded in the graph, with the #ids it cites and the live rows of the sources when a cited sheet has them. Costs one model call; prefer `search` when the sheets alone will do.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "client": { "type": "string", "description": "The client the question is about" }
                },
                "required": ["question"]
            }
        }
    ])
}

async fn call_tool(
    s: &AppState,
    ctx: Option<&AuthContext>,
    params: &Value,
) -> (Result<Value, (i64, String)>, Option<audit::AuditNote>) {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let out = match name {
        "search" => search(s, ctx, &args),
        "sheet" => sheet(s, ctx, &args),
        "ask" => ask(s, ctx, &args).await,
        _ => return (Err((-32602, format!("unknown tool: {name}"))), None),
    };
    match out {
        Ok((text, note)) => (
            Ok(json!({ "content": [{ "type": "text", "text": text }] })),
            note,
        ),
        // A tool's failure is a result the model can read, not a protocol error.
        Err(e) => (
            Ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
            None,
        ),
    }
}

fn required_text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("`{key}` is required"))
}

fn excerpt(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        format!("{}…", one.chars().take(max).collect::<String>())
    }
}

fn search(s: &AppState, ctx: Option<&AuthContext>, args: &Value) -> ToolOutcome {
    let query = required_text(args, "query")?.to_string();
    let req = RetrievalRequest {
        query: query.clone(),
        top_k: args
            .get("top_k")
            .and_then(Value::as_u64)
            .unwrap_or(8)
            .clamp(1, 50) as usize,
        concept_types: args
            .get("types")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default(),
        client: args.get("client").and_then(Value::as_str).map(String::from),
        visible: visibility_for(s, ctx),
        ..Default::default()
    };
    let (scored, subgraph) = s.index.retrieve(&req);
    let mut text = String::new();
    for sc in &scored {
        if let Some(c) = subgraph.concepts.iter().find(|c| c.id == sc.id) {
            text.push_str(&format!(
                "#{} ({}) {} — {}\n",
                c.id.0,
                c.concept_type,
                c.name,
                excerpt(&c.description, 200)
            ));
        }
    }
    if text.is_empty() {
        text.push_str("No sheet matches.\n");
    }
    text.push_str(&format!(
        "{} sheets and {} links around them. `sheet` with an #id for one; `ask` for a written answer.\n",
        subgraph.concepts.len(),
        subgraph.relations.len()
    ));
    let domains = domains_of(s, subgraph.concepts.iter().map(|c| c.concept_type.as_str()));
    Ok((text, Some(audit::AuditNote::ask(&query, &domains))))
}

fn sheet(s: &AppState, ctx: Option<&AuthContext>, args: &Value) -> ToolOutcome {
    let id = ConceptId(
        args.get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "`id` is required".to_string())?,
    );
    let who = visibility_for(s, ctx);
    ensure_visible(who.as_ref(), id, "sheet").map_err(|e| e.to_string())?;
    let c = s
        .graph
        .get_concept(id)
        .map_err(|_| format!("no sheet #{}", id.0))?;
    let mut text = format!(
        "#{} ({}) {}\n{}\n",
        id.0, c.concept_type, c.name, c.description
    );
    let mut props: Vec<_> = c.properties.iter().collect();
    props.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in props {
        text.push_str(&format!(
            "{k} = {}\n",
            serde_json::to_value(v).unwrap_or(Value::Null)
        ));
    }
    let line = |r: &Relation, other: ConceptId, arrow: &str| -> Option<String> {
        if who.as_ref().is_some_and(|v| !v.allows(other)) {
            return None;
        }
        let (ty, name) = s.graph.concept_header(other)?;
        Some(format!(
            "{arrow} {} #{} ({ty}) {name}\n",
            r.relation_type, other.0
        ))
    };
    for r in s.graph.outgoing(id).iter().take(LINKS_MAX) {
        text.extend(line(r, r.target, "→"));
    }
    for r in s.graph.incoming(id).iter().take(LINKS_MAX) {
        text.extend(line(r, r.source, "←"));
    }
    Ok((text, None))
}

async fn ask(s: &AppState, ctx: Option<&AuthContext>, args: &Value) -> ToolOutcome {
    let question = required_text(args, "question")?.to_string();
    let req = ontology_rag::AskRequest {
        retrieval: RetrievalRequest {
            query: question.clone(),
            client: args.get("client").and_then(Value::as_str).map(String::from),
            ..Default::default()
        },
        history: Vec::new(),
    };
    let (ans, domains) = answer_question(s, ctx, req)
        .await
        .map_err(|e| e.to_string())?;
    let mut text = ans.answer.trim().to_string();
    text.push('\n');
    for id in &ans.cited {
        if let Some((ty, name)) = s.graph.concept_header(*id) {
            text.push_str(&format!("#{} ({ty}) {name}\n", id.0));
        }
    }
    Ok((text, Some(audit::AuditNote::ask(&question, &domains))))
}
