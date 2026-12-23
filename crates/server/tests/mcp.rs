// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! `POST /mcp`: the protocol handshake, the three tools, and what a client
//! gets back — text with #ids, a few lines, never the store.

mod hardening_common;

use axum::Router;
use hardening_common::*;
use http::StatusCode;
use serde_json::{json, Value};

async fn rpc(app: &Router, body: Value) -> (StatusCode, Value) {
    call(app, "POST", "/mcp", Some(body)).await
}

fn text(v: &Value) -> String {
    v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn the_endpoint_initialises_lists_and_runs_the_three_tools() {
    let (app, _g, _s) = flaky_app();
    let a = create_topic(&app, "Grand livre gl100").await;
    let b = create_topic(&app, "Journaux").await;
    relate(&app, "related_to", a, b).await;

    let (st, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["id"], 1);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "ai-ontology");
    assert!(v["result"]["capabilities"]["tools"].is_object());

    // A notification: acknowledged, no body.
    let (st, _) = rpc(
        &app,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);

    let (_, v) = rpc(
        &app,
        json!({ "jsonrpc": "2.0", "id": "p", "method": "ping" }),
    )
    .await;
    assert_eq!(
        (v["id"].as_str(), v["result"].is_object()),
        (Some("p"), true)
    );

    let (_, v) = rpc(
        &app,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["search", "sheet", "ask"]);
    for t in v["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
    }

    // search: one line per sheet with its #id, then how to go on.
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "search", "arguments": { "query": "grand livre", "top_k": 2 } } })).await;
    let t = text(&v);
    assert!(
        t.contains(&format!("#{a} (Topic) Grand livre gl100")),
        "{t}"
    );
    assert!(t.contains("`sheet` with an #id"), "{t}");
    assert!(v["result"].get("isError").is_none());

    // sheet: the properties and the links, both ways.
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "sheet", "arguments": { "id": b } } })).await;
    let t = text(&v);
    assert!(t.starts_with(&format!("#{b} (Topic) Journaux")), "{t}");
    assert!(
        t.contains(&format!("← related_to #{a} (Topic) Grand livre gl100")),
        "{t}"
    );
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "sheet", "arguments": { "id": a } } })).await;
    assert!(
        text(&v).contains(&format!("→ related_to #{b} (Topic) Journaux")),
        "{}",
        text(&v)
    );

    // ask: the answer (the echo model repeats the prompt) then the cited sheets.
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "ask", "arguments": { "question": "où est le grand livre ?" } } })).await;
    let t = text(&v);
    assert!(
        t.contains("[echo]") && t.contains("où est le grand livre ?"),
        "{t}"
    );
}

#[tokio::test]
async fn a_bad_call_is_a_readable_result_and_a_bad_method_a_protocol_error() {
    let (app, _g, _s) = flaky_app();
    let (st, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 1, "method": "nope" })).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["error"]["code"], -32601, "{v}");
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "delete_everything" } })).await;
    assert_eq!(v["error"]["code"], -32602, "{v}");
    // Missing arguments and an unknown sheet: `isError`, with the reason.
    for (name, args, reason) in [
        ("search", json!({}), "`query` is required"),
        ("sheet", json!({ "id": "x" }), "`id` is required"),
        ("sheet", json!({ "id": 424242 }), "no sheet #424242"),
        ("ask", json!({ "question": "  " }), "`question` is required"),
    ] {
        let (st, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": args } })).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["result"]["isError"], true, "{v}");
        assert!(text(&v).contains(reason), "{name}: {}", text(&v));
    }
    // An empty search answers in words.
    let (_, v) = rpc(&app, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "search", "arguments": { "query": "zzz" } } })).await;
    assert!(text(&v).starts_with("No sheet matches."), "{}", text(&v));
    // The endpoint is a read: a read-only key may use it.
    assert!(!ontology_server::audit::is_mutating(
        &http::Method::POST,
        "/mcp"
    ));
}
