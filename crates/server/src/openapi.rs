// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Hand-written OpenAPI 3.0 description of the ontology server, plus a
// Swagger UI page served from `/docs`. Kept manual to avoid pulling in
// proc-macro derive crates for every handler signature.

use axum::{response::Html, Json};
use serde_json::Value;
use std::sync::OnceLock;

/// Serve `/openapi.json` — the machine-readable spec.
pub async fn openapi_spec() -> Json<Value> {
    Json(spec().clone())
}

/// Serve `/docs` — Swagger UI bound to `/openapi.json`.
pub async fn swagger_ui() -> Html<&'static str> {
    Html(SWAGGER_UI_HTML)
}

fn spec() -> &'static Value {
    static SPEC: OnceLock<Value> = OnceLock::new();
    SPEC.get_or_init(|| {
        let raw = SPEC_JSON.replace("__VERSION__", env!("CARGO_PKG_VERSION"));
        serde_json::from_str(&raw).expect("OpenAPI spec must be valid JSON")
    })
}

const SWAGGER_UI_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <title>ai-ontology.com — API docs</title>
    <link
      rel="stylesheet"
      href="https://unpkg.com/swagger-ui-dist@5.17.14/swagger-ui.css"
    />
    <style>body { margin: 0; } #swagger-ui { box-sizing: border-box; }</style>
  </head>
  <body>
    <div id="swagger-ui"></div>
    <script src="https://unpkg.com/swagger-ui-dist@5.17.14/swagger-ui-bundle.js"></script>
    <script src="https://unpkg.com/swagger-ui-dist@5.17.14/swagger-ui-standalone-preset.js"></script>
    <script>
      window.ui = SwaggerUIBundle({
        url: "./openapi.json",
        dom_id: "#swagger-ui",
        deepLinking: true,
        presets: [SwaggerUIBundle.presets.apis, SwaggerUIStandalonePreset],
        layout: "StandaloneLayout",
        persistAuthorization: true,
      });
    </script>
  </body>
</html>
"##;

const SPEC_JSON: &str = r##"{
    "openapi": "3.0.3",
    "info": {
        "title": "ai-ontology.com API",
        "version": "__VERSION__",
        "description": "Graph + RAG API for the ai-ontology.com stack. All endpoints except `/healthz`, `/openapi.json` and `/docs` require a bearer token when the server is started with `--bearer-token` or with `--jwt-*` flags.",
        "license": {
            "name": "AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial",
            "url": "https://www.gnu.org/licenses/agpl-3.0.html"
        }
    },
    "servers": [
        { "url": "/", "description": "This server" }
        ],
        "security": [{ "bearerAuth": [] }],
        "components": {
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "JWT or static token"
                }
            },
            "schemas": {
                "Error": {
                    "type": "object",
                    "properties": {
                        "error": { "type": "string" }
                    },
                    "required": ["error"]
                },
                "Stats": {
                    "type": "object",
                    "properties": {
                        "concepts": { "type": "integer" },
                        "relations": { "type": "integer" },
                        "rules": { "type": "integer" },
                        "actions": { "type": "integer" },
                        "concept_types": { "type": "integer" },
                        "relation_types": { "type": "integer" }
                    }
                },
                "PropertyValue": {
                    "oneOf": [
                        { "type": "string" },
                        { "type": "number" },
                        { "type": "boolean" }
                    ],
                    "description": "Free-form scalar property: text / number / boolean."
                },
                "Concept": {
                    "type": "object",
                    "required": ["concept_type", "name"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "concept_type": { "type": "string" },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "ConceptPatch": {
                    "type": "object",
                    "description": "Partial update for a concept. `concept_type` is immutable.",
                    "properties": {
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "Relation": {
                    "type": "object",
                    "required": ["relation_type", "source", "target"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "relation_type": { "type": "string" },
                        "source": { "type": "integer", "format": "int64" },
                        "target": { "type": "integer", "format": "int64" },
                        "weight": { "type": "number", "format": "float", "default": 1.0 },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "RelationPatch": {
                    "type": "object",
                    "properties": {
                        "weight": { "type": "number", "format": "float" },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "Rule": {
                    "type": "object",
                    "required": ["rule_type", "name", "when", "then"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "rule_type": { "type": "string" },
                        "name": { "type": "string" },
                        "when": { "type": "string", "description": "Antecedent / condition expression." },
                        "then": { "type": "string", "description": "Consequent / conclusion expression." },
                        "applies_to": {
                            "type": "array",
                            "items": { "type": "integer", "format": "int64" }
                        },
                        "strict": { "type": "boolean" },
                        "description": { "type": "string" },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "RulePatch": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "when": { "type": "string" },
                        "then": { "type": "string" },
                        "applies_to": {
                            "type": "array",
                            "items": { "type": "integer", "format": "int64" }
                        },
                        "strict": { "type": "boolean" },
                        "description": { "type": "string" },
                        "properties": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        }
                    }
                },
                "Action": {
                    "type": "object",
                    "required": ["action_type", "name", "subject"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "action_type": { "type": "string" },
                        "name": { "type": "string" },
                        "subject": { "type": "integer", "format": "int64" },
                        "object": { "type": "integer", "format": "int64", "nullable": true },
                        "parameters": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        },
                        "effect": { "type": "string" },
                        "description": { "type": "string" }
                    }
                },
                "ActionPatch": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "subject": { "type": "integer", "format": "int64" },
                        "object": { "type": "integer", "format": "int64", "nullable": true },
                        "parameters": {
                            "type": "object",
                            "additionalProperties": { "$ref": "#/components/schemas/PropertyValue" }
                        },
                        "effect": { "type": "string" },
                        "description": { "type": "string" }
                    }
                },
                "Ontology": {
                    "type": "object",
                    "properties": {
                        "concept_types": { "type": "object", "additionalProperties": true },
                        "relation_types": { "type": "object", "additionalProperties": true },
                        "rule_types": { "type": "object", "additionalProperties": true },
                        "action_types": { "type": "object", "additionalProperties": true }
                    }
                },
                "RetrievalRequest": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "top_k": { "type": "integer", "default": 8 },
                        "depth": { "type": "integer", "default": 1 }
                    }
                },
                "RagAnswer": {
                    "type": "object",
                    "properties": {
                        "answer": { "type": "string" },
                        "citations": { "type": "array", "items": { "type": "object" } },
                        "subgraph": { "type": "object" }
                    }
                }
            }
        },
        "paths": {
            "/healthz": {
                "get": {
                    "summary": "Liveness probe",
                    "security": [],
                    "tags": ["meta"],
                    "responses": { "200": { "description": "ok" } }
                }
            },
            "/readyz": {
                "get": {
                    "summary": "Readiness probe: 200 once the store is replayed and requests are served, 503 with Retry-After while `serve` starts",
                    "security": [],
                    "tags": ["meta"],
                    "responses": {
                        "200": { "description": "ready" },
                        "503": { "description": "starting: the store is being replayed" }
                    }
                }
            },
            "/openapi.json": {
                "get": {
                    "summary": "Machine-readable OpenAPI spec",
                    "security": [],
                    "tags": ["meta"],
                    "responses": { "200": { "description": "OpenAPI 3.0 document" } }
                }
            },
            "/docs": {
                "get": {
                    "summary": "Swagger UI",
                    "security": [],
                    "tags": ["meta"],
                    "responses": { "200": { "description": "HTML page" } }
                }
            },
            "/stats": {
                "get": {
                    "summary": "Graph counts snapshot",
                    "tags": ["meta"],
                    "responses": {
                        "200": {
                            "description": "Counts",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Stats" } } }
                        }
                    }
                }
            },
            "/stats/history": {
                "get": {
                    "summary": "Time-series of stats snapshots",
                    "tags": ["meta"],
                    "responses": { "200": { "description": "Array of snapshots" } }
                }
            },
            "/quality": {
                "get": {
                    "summary": "The last right-place measure of each type (passed / total, undated, unlinked, misses)",
                    "tags": ["meta"],
                    "responses": { "200": { "description": "{ measures: [...] }" } }
                }
            },
            "/mcp": {
                "post": {
                    "summary": "Model Context Protocol over HTTP (JSON-RPC 2.0, one request per POST): initialize, ping, tools/list, tools/call with the read-only tools search, sheet and ask; a notification is answered 202",
                    "tags": ["meta"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object" } } } },
                    "responses": { "200": { "description": "A JSON-RPC response" }, "202": { "description": "A notification, acknowledged" } }
                }
            },
            "/quality/places": {
                "post": {
                    "summary": "Measure a type: each dated sheet that names things is asked against the older sheets only; passes when a top result names one of the same things (administrators; a job)",
                    "tags": ["meta"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": { "type": { "type": "string" }, "top_k": { "type": "integer", "default": 3 } }, "required": ["type"] } } } },
                    "responses": { "202": { "description": "{ job }" }, "400": { "description": "Unknown type, or a measure of it already running" } }
                }
            },
            "/metrics": {
                "get": {
                    "summary": "Prometheus text metrics",
                    "tags": ["meta"],
                    "responses": { "200": { "description": "text/plain metrics" } }
                }
            },
            "/ontology": {
                "get": {
                    "summary": "Get the active ontology schema",
                    "tags": ["ontology"],
                    "responses": {
                        "200": {
                            "description": "Ontology",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Ontology" } } }
                        }
                    }
                },
                "put": {
                    "summary": "Replace the active ontology schema",
                    "tags": ["ontology"],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Ontology" } } }
                    },
                    "responses": { "200": { "description": "Updated" } }
                }
            },
            "/ontology/generate": {
                "post": {
                    "summary": "LLM-generate an ontology from a description",
                    "tags": ["ontology"],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "description": { "type": "string" },
                                        "apply": { "type": "boolean", "default": false }
                                    },
                                    "required": ["description"]
                                }
                            }
                        }
                    },
                    "responses": { "200": { "description": "Generated ontology" } }
                }
            },
            "/concepts": {
                "get": {
                    "summary": "List concepts",
                    "tags": ["concepts"],
                    "parameters": [
                        { "name": "type",   "in": "query", "schema": { "type": "string" } },
                        { "name": "q",      "in": "query", "schema": { "type": "string" } },
                        { "name": "limit",  "in": "query", "schema": { "type": "integer", "default": 200 } },
                        { "name": "cursor", "in": "query", "schema": { "type": "string" }, "description": "Opaque cursor from a previous next_cursor; the page starts strictly after it. O(log N + page) wherever it starts." },
                        { "name": "offset", "in": "query", "deprecated": true, "schema": { "type": "integer", "default": 0 }, "description": "Deprecated: O(offset). Use cursor." },
                        { "name": "track_total", "in": "query", "schema": { "type": "boolean", "default": true } },
                        { "name": "include_subtypes", "in": "query", "schema": { "type": "boolean", "default": true } }
                    ],
                    "responses": { "200": { "description": "{ total (null on a cursor page), concepts, next_cursor (null on the last page) }" } }
                },
                "post": {
                    "summary": "Create a concept",
                    "tags": ["concepts"],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Concept" } } }
                    },
                    "responses": {
                        "200": { "description": "Created", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Concept" } } } }
                    }
                }
            },
            "/concepts/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get a concept",    "tags": ["concepts"], "responses": { "200": { "description": "Concept" }, "404": { "description": "Not found" } } },
                "patch":  {
                    "summary": "Update a concept", "tags": ["concepts"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ConceptPatch" } } } },
                    "responses": { "200": { "description": "Updated" } }
                },
                "delete": { "summary": "Delete a concept", "tags": ["concepts"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/relations": {
                "get": {
                    "summary": "List relations",
                    "tags": ["relations"],
                    "parameters": [
                        { "name": "source", "in": "query", "schema": { "type": "integer" } },
                        { "name": "target", "in": "query", "schema": { "type": "integer" } },
                        { "name": "type",   "in": "query", "schema": { "type": "string" } },
                        { "name": "limit",  "in": "query", "schema": { "type": "integer", "default": 100 } },
                        { "name": "cursor", "in": "query", "schema": { "type": "string" }, "description": "Opaque cursor from a previous next_cursor; the page starts strictly after it." },
                        { "name": "offset", "in": "query", "deprecated": true, "schema": { "type": "integer", "default": 0 }, "description": "Deprecated: O(offset). Use cursor." },
                        { "name": "track_total", "in": "query", "schema": { "type": "boolean", "default": true } }
                    ],
                    "responses": { "200": { "description": "{ total (null on a cursor page), relations, next_cursor (null on the last page) }" } }
                },
                "post": {
                    "summary": "Create a relation",
                    "tags": ["relations"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Relation" } } } },
                    "responses": { "200": { "description": "Created" } }
                }
            },
            "/relations/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get a relation",    "tags": ["relations"], "responses": { "200": { "description": "Relation" } } },
                "patch":  {
                    "summary": "Update a relation", "tags": ["relations"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RelationPatch" } } } },
                    "responses": { "200": { "description": "Updated" } }
                },
                "delete": { "summary": "Delete a relation", "tags": ["relations"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/rules": {
                "get":  { "summary": "List rules",  "tags": ["rules"], "responses": { "200": { "description": "List" } } },
                "post": {
                    "summary": "Create a rule", "tags": ["rules"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Rule" } } } },
                    "responses": { "200": { "description": "Created" } }
                }
            },
            "/rules/generate": {
                "post": {
                    "summary": "LLM-generate a rule from a prompt",
                    "tags": ["rules"],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "description": { "type": "string" },
                                        "rule_type": { "type": "string" },
                                        "applies_to": {
                                            "type": "array",
                                            "items": { "type": "integer", "format": "int64" },
                                            "minItems": 1
                                        }
                                    },
                                    "required": ["description", "rule_type", "applies_to"]
                                }
                            }
                        }
                    },
                    "responses": { "200": { "description": "Generated rule fields" } }
                }
            },
            "/rules/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get a rule",    "tags": ["rules"], "responses": { "200": { "description": "Rule" } } },
                "patch":  {
                    "summary": "Update a rule", "tags": ["rules"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RulePatch" } } } },
                    "responses": { "200": { "description": "Updated" } }
                },
                "delete": { "summary": "Delete a rule", "tags": ["rules"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/actions": {
                "get":  { "summary": "List actions",  "tags": ["actions"], "responses": { "200": { "description": "List" } } },
                "post": {
                    "summary": "Create an action", "tags": ["actions"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Action" } } } },
                    "responses": { "200": { "description": "Created" } }
                }
            },
            "/actions/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get an action",    "tags": ["actions"], "responses": { "200": { "description": "Action" } } },
                "patch":  {
                    "summary": "Update an action", "tags": ["actions"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ActionPatch" } } } },
                    "responses": { "200": { "description": "Updated" } }
                },
                "delete": { "summary": "Delete an action", "tags": ["actions"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/actions/{id}/run": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "post": {
                    "summary": "Ask for the action to be written back to its source: files a pending approval, runs nothing",
                    "tags": ["actions"],
                    "responses": { "201": { "description": "The pending approval, its statement filled in" }, "400": { "description": "No statement, or several, bound to the action's type on a source that allows writes" }, "403": { "description": "Not a signed-in administrator account" }, "422": { "description": "A value cannot be written, or the action already awaits an approval" } }
                }
            },
            "/approvals": {
                "get": { "summary": "Write-back approvals, newest first (administrators)", "tags": ["actions"], "responses": { "200": { "description": "List" } } }
            },
            "/approvals/{id}/approve": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "post": {
                    "summary": "Approve as another administrator: the statement runs once, in a transaction, within its row-count guard",
                    "tags": ["actions"],
                    "responses": { "200": { "description": "The approval, `done` with the rows changed or `failed` with the reason" }, "403": { "description": "The one who asked, or not a signed-in administrator account" }, "422": { "description": "Already decided, or the source or its statement changed since" } }
                }
            },
            "/approvals/{id}/reject": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "post": { "summary": "Reject a pending approval: nothing runs", "tags": ["actions"], "responses": { "200": { "description": "The approval, `rejected`" }, "422": { "description": "Already decided" } } }
            },
            "/retrieve": {
                "post": {
                    "summary": "Hybrid (lexical+vector) retrieval over the graph",
                    "tags": ["rag"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RetrievalRequest" } } } },
                    "responses": { "200": { "description": "Seeds + subgraph" } }
                }
            },
            "/subgraph": {
                "post": {
                    "summary": "Expand a subgraph around given seeds",
                    "tags": ["rag"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object" } } } },
                    "responses": { "200": { "description": "Subgraph" } }
                }
            },
            "/ask": {
                "post": {
                    "summary": "RAG question answering",
                    "tags": ["rag"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RetrievalRequest" } } } },
                    "responses": {
                        "200": { "description": "Answer", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RagAnswer" } } } }
                    }
                }
            },
            "/ask/stream": {
                "post": {
                    "summary": "RAG QA streamed as Server-Sent Events",
                    "tags": ["rag"],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RetrievalRequest" } } } },
                    "responses": { "200": { "description": "text/event-stream" } }
                }
            },
            "/path": {
                "post": {
                    "summary": "Shortest path between two concepts",
                    "tags": ["rag"],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "source": { "type": "integer" },
                                        "target": { "type": "integer" },
                                        "max_depth": { "type": "integer", "default": 6 }
                                    },
                                    "required": ["source", "target"]
                                }
                            }
                        }
                    },
                    "responses": { "200": { "description": "Path or null" } }
                }
            },
            "/compact": {
                "post": {
                    "summary": "Rewrite the store from the live graph (whole-store compaction)",
                    "tags": ["admin"],
                    "responses": { "204": { "description": "Compacted" } }
                }
            },
            "/audit": {
                "get": {
                    "summary": "The last audit entries (who wrote what, when): successful POST/PUT/PATCH/DELETE with their caller; administrators only with the built-in login",
                    "tags": ["admin"],
                    "parameters": [{ "name": "limit", "in": "query", "schema": { "type": "integer", "default": 100, "maximum": 1000 } }],
                    "responses": { "200": { "description": "{ entries: [{ ts, who, method, path, status, request_id }] }" }, "403": { "description": "Not an administrator" } }
                }
            },
            "/backup": {
                "post": {
                    "summary": "Copy the store to the backup directory configured at start (serve --backup-dir); sealed partitions already there are skipped",
                    "tags": ["admin"],
                    "responses": {
                        "200": { "description": "Report: files, copied, bytes, records" },
                        "400": { "description": "No backup directory configured" }
                    }
                }
            },
            "/reset": {
                "post": {
                    "summary": "Start over: empty the store, the graph, the schema and the index. Irreversible.",
                    "tags": ["admin"],
                    "responses": { "204": { "description": "Everything removed" } }
                }
            },
            "/concepts/delete": {
                "post": {
                    "summary": "Delete many concepts (and their relations) under one durability barrier",
                    "tags": ["concepts"],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "type": "object", "properties": { "ids": { "type": "array", "items": { "type": "integer" } } }, "required": ["ids"] } } }
                    },
                    "responses": { "200": { "description": "{deleted, relations, missing}" } }
                }
            },
            "/upload": {
                "post": {
                    "summary": "Upload + ingest a CSV / JSONL / TXT / XLSX file",
                    "tags": ["ingest"],
                    "requestBody": {
                        "required": true,
                        "content": { "multipart/form-data": { "schema": { "type": "object", "properties": { "file": { "type": "string", "format": "binary" } } } } }
                    },
                    "responses": { "200": { "description": "Ingest report" } }
                }
            },
            "/export": {
                "get": {
                    "summary": "Export the graph",
                    "tags": ["ingest"],
                    "parameters": [
                        { "name": "format", "in": "query", "schema": { "type": "string", "enum": ["json", "jsonl", "csv"] } }
                    ],
                    "responses": { "200": { "description": "Exported payload" } }
                }
            },
            "/files":      { "get": { "summary": "List ingested files",  "tags": ["ingest"], "responses": { "200": { "description": "List" } } } },
            "/files/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get an ingested file's record", "tags": ["ingest"], "responses": { "200": { "description": "File" } } },
                "delete": { "summary": "Delete an ingested file",      "tags": ["ingest"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/queries": {
                "get":  { "summary": "List saved queries",  "tags": ["queries"], "responses": { "200": { "description": "List" } } },
                "post": { "summary": "Create a saved query","tags": ["queries"], "responses": { "200": { "description": "Created" } } }
            },
            "/queries/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "get":    { "summary": "Get a saved query",    "tags": ["queries"], "responses": { "200": { "description": "Query" } } },
                "patch":  { "summary": "Update a saved query", "tags": ["queries"], "responses": { "200": { "description": "Updated" } } },
                "delete": { "summary": "Delete a saved query", "tags": ["queries"], "responses": { "204": { "description": "Deleted" } } }
            },
            "/queries/{id}/run": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "post": { "summary": "Execute a saved query", "tags": ["queries"], "responses": { "200": { "description": "Result" } } }
            },
            "/settings": {
                "get":   { "summary": "Get runtime settings (secrets redacted)", "tags": ["admin"], "responses": { "200": { "description": "Settings" } } },
                "patch": { "summary": "Patch runtime settings", "tags": ["admin"], "responses": { "200": { "description": "Updated" } } }
            },
            "/settings/llm/test": {
                "post": { "summary": "Probe the LLM provider; accepts unsaved credentials", "tags": ["admin"], "responses": { "200": { "description": "Result, ok=false on failure" } } }
            },
            "/settings/llm/models": {
                "get":  { "summary": "Model catalogue for the stored provider config", "tags": ["admin"], "responses": { "200": { "description": "Models" } } },
                "post": { "summary": "Model catalogue, with unsaved credentials in the body", "tags": ["admin"], "responses": { "200": { "description": "Models" } } }
            },
            "/settings/llm/infomaniak/products": {
                "post": { "summary": "Resolve the Infomaniak AI Tools product id(s) a token can reach", "tags": ["admin"], "responses": { "200": { "description": "Products" } } }
            },
            "/settings/ocr/status": {
                "get": { "summary": "Availability of the OCR engines (tesseract / ocrmypdf / ghostscript, Google Vision key)", "tags": ["admin"], "responses": { "200": { "description": "Engine probes" } } }
            },
            "/settings/embeddings/test": {
                "post": { "summary": "Probe the embedding provider with one text; accepts an unsaved provider and model", "tags": ["admin"], "responses": { "200": { "description": "Result, ok=false on failure" } } }
            },
            "/index/vectors": {
                "get":  { "summary": "The embedder the index runs on and how many sheets have a vector", "tags": ["admin"], "responses": { "200": { "description": "Status" } } },
                "post": { "summary": "Rebuild the vectors with the embedding provider of the settings, as a job", "tags": ["admin"], "responses": { "200": { "description": "Job id" } } }
            },
            "/ingest/analyze": {
                "post": {
                    "summary": "LLM-analyze an uploaded document into an ontology proposal (nothing is written)",
                    "tags": ["ingest"],
                    "parameters": [
                        { "name": "job", "in": "query", "schema": { "type": "boolean" }, "description": "true: the reading runs as a job (kind `analyze`, progress = pieces of the document, cancellable through /jobs); the answer is {job: id} and the proposal is the job's result" }
                    ],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["file"],
                                    "properties": {
                                        "file": { "type": "string", "format": "binary", "description": "Text, CSV, spreadsheet (.xlsx/.xls/.ods) or .docx; office formats are flattened to text server-side" },
                                        "provider": { "type": "string", "description": "LLM provider override; omitted or `default` uses the configured one" },
                                        "model": { "type": "string" },
                                        "language_hint": { "type": "string", "description": "ISO language code; skips detection" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": { "description": "OntologyProposal annotated with per-item conflicts" },
                        "400": { "description": "Missing `file` or unusable provider configuration", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
                        "422": { "description": "Empty or binary file, or unparseable LLM output", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
                        "502": { "description": "LLM call failed", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } }
                    }
                }
            },
            "/ingest/apply": {
                "post": {
                    "summary": "Write a reviewed proposal into the graph, item by item, in one write transaction",
                    "tags": ["ingest"],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "required": ["proposal"],
                                    "properties": {
                                        "proposal": { "type": "object", "description": "The (possibly edited) proposal returned by /ingest/analyze" },
                                        "decisions": {
                                            "type": "array",
                                            "items": {
                                                "type": "object",
                                                "required": ["client_ref", "action"],
                                                "properties": {
                                                    "client_ref": { "type": "string" },
                                                    "action": { "type": "string", "enum": ["create_new", "merge", "skip"] }
                                                }
                                            }
                                        },
                                        "strict": { "type": "boolean", "default": false, "description": "Abort at the first failing item" },
                                        "default_action": { "type": "string", "enum": ["create_new", "merge", "skip"], "default": "skip" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": { "description": "ApplyReport: per-client_ref outcome plus created / merged / skipped / failed counts. Per-item failures are reported here, not as an error status." },
                        "500": { "description": "The schema snapshot could not be journaled; type declarations were rolled back", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } }
                    }
                }
            },
            "/feedbacks": {
                "get":  { "summary": "List submitted feedback (in-memory)", "tags": ["admin"], "responses": { "200": { "description": "List" } } },
                "post": {
                    "summary": "Submit feedback (bug report, suggestion); captures the recent server log tail",
                    "tags": ["admin"],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "required": ["title"],
                                    "properties": {
                                        "kind": { "type": "string", "enum": ["bug", "error", "evolution", "improvement"], "default": "bug" },
                                        "title": { "type": "string" },
                                        "description": { "type": "string" },
                                        "screenshot": { "type": "string", "description": "data:image/png;base64,… URL" },
                                        "frontend_logs": { "type": "string" },
                                        "user_agent": { "type": "string" },
                                        "url": { "type": "string" },
                                        "reporter_email": { "type": "string" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": { "200": { "description": "Stored feedback" } }
                }
            },
            "/feedbacks/{id}": {
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                "delete": { "summary": "Delete a feedback entry", "tags": ["admin"], "responses": { "204": { "description": "Deleted" }, "404": { "description": "Not found" } } }
            },
            "/logs/tail": {
                "get": {
                    "summary": "Recent server log lines (ring buffer, newest last)",
                    "tags": ["admin"],
                    "parameters": [
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 200, "maximum": 500 } }
                    ],
                    "responses": { "200": { "description": "{lines: [...]}" } }
                }
            }
        }
    }"##;
