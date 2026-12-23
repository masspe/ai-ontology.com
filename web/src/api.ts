// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Typed REST client for the ontology-server HTTP API.
// Shares JWT storage with the auth-server SPA client (`msBE`): the same token
// authenticates both backends. Any 401 funnels through the unauthorized
// handler so the user is logged out and bounced to /login.

/* eslint-disable @typescript-eslint/no-explicit-any */

import { t } from "./lib/i18n";

const ENV_BASE = (import.meta.env.VITE_API_BASE as string | undefined) ?? "";

const PROVIDER_CONFIG_KEY = "ontology.providerConfig";

/** Best-effort read of the providerConfig store without importing the lib
 *  (kept here to avoid a circular dependency). Returns `null` on any error. */
function readProviderConfig(): { ontologyApiUrl?: string; ontologyBearerToken?: string } | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(PROVIDER_CONFIG_KEY);
    if (!raw) return null;
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

/** Resolve the API base URL: legacy localStorage override → providerConfig → vite env → same-origin. */
export function apiBase(): string {
  if (typeof window !== "undefined") {
    const override = window.localStorage.getItem("ontology.apiBase");
    if (override && override.trim()) return override.replace(/\/$/, "");
    const pc = readProviderConfig();
    if (pc?.ontologyApiUrl && pc.ontologyApiUrl.trim()) {
      return pc.ontologyApiUrl.trim().replace(/\/$/, "");
    }
  }
  return ENV_BASE.replace(/\/$/, "");
}

/**
 * Resolve the bearer token. Prefer the JWT minted by the auth-server
 * (`msBE.token`) so the Rust API enforces the same identity. Falls back to
 * the legacy `ontology.apiToken` service token, then to the providerConfig
 * store, for back-compat.
 */
export function apiToken(): string | null {
  if (typeof window === "undefined") return null;
  const jwt = window.localStorage.getItem("msBE.token");
  if (jwt && jwt.trim()) return jwt;
  const legacy = window.localStorage.getItem("ontology.apiToken");
  if (legacy && legacy.trim()) return legacy;
  const pc = readProviderConfig();
  if (pc?.ontologyBearerToken && pc.ontologyBearerToken.trim()) {
    return pc.ontologyBearerToken.trim();
  }
  return null;
}

// ---- 401 handler -----------------------------------------------------------
// Mirror the contract from msBE: on 401 we clear auth state and redirect to
// /login?next=<current>. The handler is overridable so non-browser callers
// (tests, SSR) can plug in their own behavior.
let onUnauthorized: () => void = () => {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.removeItem("msBE.token");
    window.localStorage.removeItem("msBE.user");
  } catch {
    /* ignore */
  }
  const path = window.location.pathname;
  if (path !== "/login" && path !== "/signup") {
    const next = encodeURIComponent(window.location.pathname + window.location.search);
    window.location.assign(`/login?next=${next}`);
  }
};
export function setUnauthorizedHandler(fn: () => void): void {
  onUnauthorized = fn;
}

function headers(json = false): HeadersInit {
  const h: Record<string, string> = {};
  if (json) h["content-type"] = "application/json";
  const t = apiToken();
  if (t) h["authorization"] = `Bearer ${t}`;
  return h;
}

export class ApiError extends Error {
  status: number;
  body: unknown;
  constructor(message: string, status: number, body: unknown) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

/**
 * A `fetch` that never reached the server (connection refused, DNS, CORS
 * block, aborted) surfaces in browsers as a bare "NetworkError" /
 * "Failed to fetch". Say what was dialled and the most likely cause: with
 * `npm run dev` the Rust API compiles for a minute or two before it listens.
 */
export function unreachableMessage(url: string, e: unknown): string {
  const detail = e instanceof Error ? e.message : String(e);
  const target = url.startsWith("http") ? new URL(url).origin : t("le proxy Vite");
  return t("API injoignable sur {target} ({detail}). Le serveur est-il démarré ? Avec `npm run dev` il compile d'abord (1 à 2 minutes) : réessaie ensuite. L'adresse se règle dans Réglages → Connexion serveur.", { target, detail });
}

/** `fetch` whose network-level failures become readable `ApiError`s. */
export async function fetchOrExplain(url: string, init?: RequestInit): Promise<Response> {
  try {
    return await fetch(url, init);
  } catch (e: unknown) {
    throw new ApiError(unreachableMessage(url, e), 0, null);
  }
}

async function http<T>(path: string, init: RequestInit = {}): Promise<T> {
  const url = `${apiBase()}${path}`;
  // Merge in Authorization automatically when the caller didn't already set
  // one — guarantees the JWT is forwarded on every request without sprinkling
  // `headers()` at every call site.
  const merged: RequestInit = { ...init };
  const hasAuth = merged.headers
    ? new Headers(merged.headers).has("authorization")
    : false;
  if (!hasAuth) {
    const auto = new Headers(merged.headers ?? {});
    const tok = apiToken();
    if (tok) auto.set("authorization", `Bearer ${tok}`);
    merged.headers = auto;
  }

  const res = await fetchOrExplain(url, merged);
  if (res.status === 401) {
    onUnauthorized();
    throw new ApiError("Unauthorized", 401, null);
  }
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    let body: unknown = null;
    try {
      body = await res.json();
      if (body && typeof body === "object" && "error" in body) {
        msg = (body as { error: string }).error;
      }
    } catch {
      try {
        msg = await res.text();
      } catch {
        /* ignore */
      }
    }
    throw new ApiError(msg, res.status, body);
  }
  if (res.status === 204) return undefined as unknown as T;
  return (await res.json()) as T;
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export interface Stats {
  concepts: number;
  relations: number;
  rules: number;
  actions: number;
  concept_types: number;
  relation_types: number;
  rule_types: number;
  action_types: number;
  deltas: {
    concepts_pct: number;
    relations_pct: number;
    concept_types_pct: number;
    relation_types_pct: number;
  };
}

export interface StatsSample {
  ts: number;
  concepts: number;
  relations: number;
  concept_types: number;
  relation_types: number;
}

export interface StatsHistory {
  samples: StatsSample[];
}

export interface ConceptTypeDef {
  name: string;
  description?: string | null;
  parent?: string | null;
  properties?: Record<string, any> | null;
  disjoint_with?: string[];
  /** Below the grain people ask about: never a retrieval seed unless named in full. */
  detail?: boolean;
  /** Storage domain; absent: the parent's, else `default`. */
  ns?: string | null;
}

export interface RelationTypeDef {
  name: string;
  domain: string;
  range: string;
  cardinality: string;
  symmetric: boolean;
  description?: string;
  /** Below the grain people ask about: hidden from the graph page unless asked. */
  detail?: boolean;
}

export interface RuleTypeDef {
  name: string;
  when?: string;
  then?: string;
  applies_to?: string[];
  strict?: boolean;
  description?: string;
}

export interface ActionTypeDef {
  name: string;
  subject: string;
  object?: string | null;
  parameters?: string[];
  effect?: string;
  description?: string;
}

export interface Ontology {
  concept_types: Record<string, ConceptTypeDef>;
  relation_types: Record<string, RelationTypeDef>;
  rule_types?: Record<string, RuleTypeDef>;
  action_types?: Record<string, ActionTypeDef>;
}

export interface Concept {
  id: number;
  concept_type: string;
  name: string;
  description?: string;
  properties?: Record<string, any>;
  /** Security labels: a reader sees the sheet when their clearances cover them all. */
  labels?: string[];
}

export interface Relation {
  id: number;
  relation_type: string;
  source: number;
  target: number;
  weight?: number;
  properties?: Record<string, any>;
}

export interface Rule {
  id: number;
  rule_type: string;
  name: string;
  when?: string;
  then?: string;
  applies_to: number[];
  strict: boolean;
  description?: string;
  properties?: Record<string, any>;
}

export interface Action {
  id: number;
  action_type: string;
  name: string;
  subject: number;
  object?: number | null;
  parameters?: Record<string, any>;
  effect?: string;
  description?: string;
}

export interface Subgraph {
  concepts: Concept[];
  relations: Relation[];
}

export interface ListConceptsResponse {
  /** Exact count for an offset page; `null` on a cursor page. */
  total: number | null;
  concepts: Concept[];
  /** Cursor of the next page, `null` on the last one (T1). */
  next_cursor: string | null;
}

export interface FileRecord {
  id: number;
  name: string;
  size: number;
  kind: string;
  status: string;
  uploaded_at: number;
  concepts: number;
  relations: number;
  ontology_updates: number;
  concept_type?: string | null;
}

export interface SavedQuery {
  id: number;
  name: string;
  query: string;
  top_k: number;
  lexical_weight: number;
  concept_types: string[];
  expansion_depth: number;
  created_at: number;
  last_run_at?: number | null;
}

/**
 * Server-side LLM configuration. Raw API keys are never part of this shape:
 * the server strips every secret field from its responses and exposes a
 * masked `*_api_key_hint` instead. Send keys with `LlmSettingsPatch`.
 */
export interface LlmSettings {
  active_provider: "default" | "openai" | "anthropic" | "infomaniak" | string;
  openai_api_key_hint: string;
  openai_base_url: string;
  openai_model: string;
  anthropic_api_key_hint: string;
  anthropic_base_url: string;
  anthropic_model: string;
  infomaniak_api_key_hint: string;
  /** AI Tools product id; the OpenAI-compatible base URL is derived from it. */
  infomaniak_product_id: string;
  /** Advanced override for the derived base URL. Empty in a normal setup. */
  infomaniak_base_url: string;
  infomaniak_model: string;
  temperature: number;
  /** `none` (built-in hashing embedder), `openai`, `infomaniak`; applied at the next start. */
  embedding_provider?: string;
  embedding_model?: string;
  max_tokens: number;
  /** Storage domains whose sheets go to `on_premises_provider` only. */
  on_premises_domains?: string[];
  /** Empty: a question touching such a domain is refused. */
  on_premises_provider?: string;
}

export interface LlmSettingsPatch {
  active_provider?: string;
  openai_api_key?: string;
  openai_base_url?: string;
  openai_model?: string;
  anthropic_api_key?: string;
  anthropic_base_url?: string;
  anthropic_model?: string;
  infomaniak_api_key?: string;
  infomaniak_product_id?: string;
  infomaniak_base_url?: string;
  infomaniak_model?: string;
  temperature?: number;
  embedding_provider?: string;
  embedding_model?: string;
  max_tokens?: number;
  on_premises_domains?: string[];
  on_premises_provider?: string;
}

export interface OcrSettings {
  provider: "tesseract" | "google_vision" | string;
  auto_fallback: boolean;
  min_text_threshold: number;
  tesseract_languages: string;
  google_api_key_hint: string;
}

export interface OcrSettingsPatch {
  provider?: string;
  auto_fallback?: boolean;
  min_text_threshold?: number;
  tesseract_languages?: string;
  google_api_key?: string;
}

export interface OcrEngineProbe {
  available: boolean;
  ocrmypdf_version?: string | null;
  tesseract_version?: string | null;
  ghostscript_available: boolean;
}

export interface OcrStatus {
  tesseract: OcrEngineProbe;
  google_vision: { configured: boolean; auth: string };
}

export interface Settings {
  retrieval: {
    top_k: number;
    lexical_weight: number;
    expansion_depth: number;
  };
  /** The AI layer's switch: off, answers rest on the imported facts only. */
  ai: { use_inferences: boolean };
  ui: {
    theme: string;
    graph_layout: string;
  };
  llm: LlmSettings;
  ocr: OcrSettings;
  signin?: SigninSettings;
}

/** Settings → Sign-in: the OpenID Connect providers (secrets never served). */
export interface SigninSettings {
  public_url: string;
  providers: SigninProvider[];
}

export interface SigninProvider {
  id: string;
  label: string;
  issuer: string;
  client_id: string;
  client_secret_hint: string;
  scopes?: string;
  allowed_domains: string[];
  admin_groups: string[];
  enabled: boolean;
}

export interface SigninProviderPatch {
  id: string;
  label?: string;
  issuer?: string;
  client_id?: string;
  /** Write-only; absent or empty keeps the stored secret. */
  client_secret?: string;
  scopes?: string;
  allowed_domains?: string[];
  admin_groups?: string[];
  enabled?: boolean;
}

export interface SettingsPatch {
  retrieval?: Partial<Settings["retrieval"]>;
  ai?: Partial<Settings["ai"]>;
  ui?: Partial<Settings["ui"]>;
  llm?: LlmSettingsPatch;
  ocr?: OcrSettingsPatch;
  signin?: { public_url?: string; providers?: SigninProviderPatch[] };
}

/** One earlier exchange of a conversation, sent back with the next question. */
export interface Turn {
  question: string;
  answer: string;
  cited: number[];
}

export interface RagAnswer {
  answer: string;
  citations?: Array<{ id: number; name: string; concept_type: string }>;
  usage?: Record<string, any>;
  subgraph?: Subgraph;
}

export interface UploadResponse {
  file_id: number;
  ingested: {
    concepts: number;
    relations: number;
    ontology_updates: number;
  };
}

// ---------------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------------

export const getStats = () => http<Stats>("/stats");
export const getStatsHistory = () => http<StatsHistory>("/stats/history");
export const getOntology = () => http<Ontology>("/ontology");
export const replaceOntology = (o: Ontology) =>
  http<Ontology>("/ontology", {
    method: "PUT",
    headers: headers(true),
    body: JSON.stringify(o),
  });
export const generateOntology = (description: string) =>
  http<{ ontology: Ontology; model: string }>("/ontology/generate", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ description }),
  });

export const generateRule = (
  description: string,
  rule_type: string,
  applies_to: number[],
) =>
  http<{
    name: string;
    when: string;
    then: string;
    description: string;
    strict: boolean;
  }>("/rules/generate", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ description, rule_type, applies_to }),
  });

export const listConcepts = (params: {
  type?: string;
  q?: string;
  limit?: number;
  /** Deprecated: O(offset) on the server. Prefer `cursor`. */
  offset?: number;
  /** `next_cursor` of the previous page: the page starts strictly after it. */
  cursor?: string;
  /** `type` alone, without its subtypes (the server includes them by default). */
  include_subtypes?: boolean;
} = {}) => {
  const qs = new URLSearchParams();
  if (params.type) qs.set("type", params.type);
  if (params.include_subtypes === false) qs.set("include_subtypes", "false");
  if (params.q) qs.set("q", params.q);
  if (params.limit != null) qs.set("limit", String(params.limit));
  if (params.offset != null) qs.set("offset", String(params.offset));
  if (params.cursor) qs.set("cursor", params.cursor);
  const s = qs.toString();
  return http<ListConceptsResponse>(`/concepts${s ? `?${s}` : ""}`);
};

export const deleteConcept = (id: number) =>
  http<void>(`/concepts/${id}`, { method: "DELETE", headers: headers() });

export interface DeleteConceptsResult {
  /** Sheets named or matched (a dry run counts, deletes nothing). */
  matched: number;
  deleted: number;
  relations: number;
  missing: number[];
}

/** Delete many concepts (and their relations) in one request. */
export const deleteConcepts = (ids: number[]) =>
  http<DeleteConceptsResult>("/concepts/delete", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ ids }),
  });

/** Every sheet matching a type (with its subtypes), a name substring or a
 * `source` tag — the ones the caller sees; `dryRun` only counts them. */
export const deleteConceptsBy = (filter: { concept_type?: string; q?: string; source?: string }, dryRun = false) =>
  http<DeleteConceptsResult>("/concepts/delete", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ ids: [], filter, dry_run: dryRun }),
  });

/** Start over: empties the store, the graph, the schema and the index. */
export const resetAll = () => http<void>("/reset", { method: "POST", headers: headers() });

export const createConcept = (c: {
  concept_type: string;
  name: string;
  description?: string;
  properties?: Record<string, any>;
}) =>
  http<{ id: number }>("/concepts", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ id: 0, ...c }),
  });

export const updateConcept = (
  id: number,
  patch: { name?: string; description?: string; properties?: Record<string, any>; labels?: string[] },
) =>
  http<Concept>(`/concepts/${id}`, {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });

export const getConcept = (id: number) => http<Concept>(`/concepts/${id}`);

// ---- Rules ---------------------------------------------------------------

export const listRules = () => http<Rule[]>("/rules");
export const getRule = (id: number) => http<Rule>(`/rules/${id}`);
export const createRule = (r: Omit<Rule, "id"> & { id?: number }) =>
  http<{ id: number }>("/rules", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ id: 0, ...r }),
  });
export const deleteRule = (id: number) =>
  http<void>(`/rules/${id}`, { method: "DELETE", headers: headers() });
export const updateRule = (
  id: number,
  patch: Partial<Omit<Rule, "id" | "rule_type">>,
) =>
  http<Rule>(`/rules/${id}`, {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });

// ---- Actions -------------------------------------------------------------

export const listActions = () => http<Action[]>("/actions");
export const getAction = (id: number) => http<Action>(`/actions/${id}`);
export const createAction = (a: Omit<Action, "id"> & { id?: number }) =>
  http<{ id: number }>("/actions", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ id: 0, ...a }),
  });
export const deleteAction = (id: number) =>
  http<void>(`/actions/${id}`, { method: "DELETE", headers: headers() });

/** A write an action asked for on a data source: it runs once another administrator approves it. */
export interface Approval {
  id: number;
  action_id: number;
  action_type: string;
  action_name: string;
  source_id: number;
  source_name: string;
  statement_id: number;
  /** The statement as it will run, values filled in. */
  sql: string;
  max_rows: number;
  requested_by: string;
  requested_at: string;
  status: "pending" | "running" | "done" | "failed" | "rejected";
  decided_by?: string | null;
  decided_at?: string | null;
  rows_affected?: number | null;
  error?: string | null;
}
export const runAction = (id: number) =>
  http<Approval>(`/actions/${id}/run`, { method: "POST", headers: headers() });
export const listApprovals = () => http<{ approvals: Approval[] }>("/approvals");
export const decideApproval = (id: number, decision: "approve" | "reject") =>
  http<Approval>(`/approvals/${id}/${decision}`, { method: "POST", headers: headers() });
export const updateAction = (
  id: number,
  patch: Partial<Omit<Action, "id" | "action_type">>,
) =>
  http<Action>(`/actions/${id}`, {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });

// ---- Relations -----------------------------------------------------------

export interface ListRelationsResponse {
  total: number | null;
  relations: Relation[];
  next_cursor: string | null;
}

export const listRelations = (
  params: {
    source?: number;
    target?: number;
    type?: string;
    limit?: number;
    /** Deprecated: prefer `cursor`. */
    offset?: number;
    cursor?: string;
  } = {},
) => {
  const qs = new URLSearchParams();
  if (params.source != null) qs.set("source", String(params.source));
  if (params.target != null) qs.set("target", String(params.target));
  if (params.type) qs.set("type", params.type);
  if (params.limit != null) qs.set("limit", String(params.limit));
  if (params.offset != null) qs.set("offset", String(params.offset));
  if (params.cursor) qs.set("cursor", params.cursor);
  const s = qs.toString();
  return http<ListRelationsResponse>(`/relations${s ? `?${s}` : ""}`);
};

export const getRelation = (id: number) =>
  http<Relation>(`/relations/${id}`);

export const createRelation = (r: {
  relation_type: string;
  source: number;
  target: number;
  weight?: number;
  properties?: Record<string, any>;
}) =>
  http<{ id: number }>("/relations", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({ id: 0, weight: r.weight ?? 1.0, ...r }),
  });

export const updateRelation = (
  id: number,
  patch: { weight?: number; properties?: Record<string, any> },
) =>
  http<Relation>(`/relations/${id}`, {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });

export const deleteRelation = (id: number) =>
  http<void>(`/relations/${id}`, { method: "DELETE", headers: headers() });

export const ask = (req: {
  query: string;
  top_k?: number;
  lexical_weight?: number;
  concept_types?: string[];
  expansion?: { max_depth?: number; max_nodes?: number };
  history?: Turn[];
}) =>
  http<RagAnswer>("/ask", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify({
      history: req.history ?? [],
      query: req.query,
      top_k: req.top_k ?? 8,
      lexical_weight: req.lexical_weight ?? 0.5,
      concept_types: req.concept_types ?? [],
      expansion: { max_depth: req.expansion?.max_depth ?? 2, max_nodes: req.expansion?.max_nodes ?? 64 },
    }),
  });

export interface AskStreamHandlers {
  onRetrieved?: (subgraph: Subgraph) => void;
  onToken?: (text: string) => void;
  onEnd?: (info: Record<string, any>) => void;
  onError?: (err: string) => void;
}

export async function askStream(
  req: { query: string; top_k?: number; lexical_weight?: number; concept_types?: string[]; history?: Turn[] },
  handlers: AskStreamHandlers,
  signal?: AbortSignal,
): Promise<void> {
  const url = `${apiBase()}/ask/stream`;
  const res = await fetchOrExplain(url, {
    method: "POST",
    headers: { ...headers(true), accept: "text/event-stream" },
    body: JSON.stringify({
      history: req.history ?? [],
      query: req.query,
      top_k: req.top_k ?? 8,
      lexical_weight: req.lexical_weight ?? 0.5,
      concept_types: req.concept_types ?? [],
      expansion: { max_depth: 2, max_nodes: 64 },
    }),
    signal,
  });
  if (res.status === 401) {
    onUnauthorized();
    throw new ApiError("Unauthorized", 401, null);
  }
  if (!res.ok || !res.body) {
    throw new ApiError(`stream failed: ${res.status} ${res.statusText}`, res.status, null);
  }
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    const events = buffer.split("\n\n");
    buffer = events.pop() ?? "";
    for (const raw of events) {
      const lines = raw.split("\n");
      let event = "message";
      let data = "";
      for (const line of lines) {
        if (line.startsWith("event:")) event = line.slice(6).trim();
        else if (line.startsWith("data:")) data += line.slice(5).trim();
      }
      if (!data) continue;
      try {
        const parsed = JSON.parse(data);
        if (event === "retrieved" && parsed.subgraph) handlers.onRetrieved?.(parsed.subgraph);
        else if (event === "token") handlers.onToken?.(parsed.text ?? parsed.delta ?? "");
        else if (event === "end") handlers.onEnd?.(parsed);
        else if (event === "error") handlers.onError?.(parsed.message ?? "stream error");
      } catch {
        /* ignore */
      }
    }
  }
}

export async function upload(
  file: File,
  opts: { kind: string; conceptType?: string; name?: string },
): Promise<UploadResponse> {
  const form = new FormData();
  form.append("file", file, file.name);
  form.append("kind", opts.kind);
  if (opts.conceptType) form.append("concept_type", opts.conceptType);
  if (opts.name) form.append("name", opts.name);
  const url = `${apiBase()}/upload`;
  const h: Record<string, string> = {};
  const t = apiToken();
  if (t) h["authorization"] = `Bearer ${t}`;
  const res = await fetchOrExplain(url, { method: "POST", body: form, headers: h });
  if (res.status === 401) {
    onUnauthorized();
    throw new ApiError("Unauthorized", 401, null);
  }
  if (!res.ok) {
    throw new ApiError(`upload failed: ${res.status} ${res.statusText}`, res.status, null);
  }
  return (await res.json()) as UploadResponse;
}

export const getSubgraph = (req: {
  seed_concept_ids?: number[];
  seed_query?: string;
  seed_concept_types?: string[];
  limit?: number;
  expansion_depth?: number;
  relation_types?: string[];
  exclude_relation_types?: string[];
  max_edges?: number;
}) =>
  http<{ subgraph: Subgraph }>("/subgraph", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(req),
  });

export const exportGraphUrl = (format: "jsonl" | "json" = "jsonl") =>
  `${apiBase()}/export?format=${format}`;

export const getFiles = () => http<{ files: FileRecord[] }>("/files");
export const deleteFile = (id: number) =>
  http<void>(`/files/${id}`, { method: "DELETE", headers: headers() });

/** A background job (a sync, a re-index): status, progress, the log's tail. */
export interface Job {
  id: number;
  kind: string;
  label: string;
  status: "running" | "done" | "failed" | "cancelled" | "interrupted";
  created_at: string;
  finished_at?: string;
  progress: number;
  total?: number;
  message: string;
  log: string[];
  result?: unknown;
  by: string;
}

export const listJobs = (active = false) =>
  http<{ jobs: Job[] }>(`/jobs${active ? "?active=true" : ""}`);
export const getJob = (id: number) => http<Job>(`/jobs/${id}`);
export const cancelJob = (id: number) =>
  http<{ ok: boolean }>(`/jobs/${id}`, { method: "DELETE", headers: headers() });
/** The finished jobs leave the list; the running ones stay. */
export const clearJobs = () => http<{ cleared: number }>("/jobs", { method: "DELETE", headers: headers() });

// ---- Code import ----------------------------------------------------------

/** What `POST /imports/code` reads, as paths on the server's disk. */
export interface CodeImportSpec {
  xref_dir?: string;
  xref_roots?: string[];
  df?: { path: string; db: string }[];
  abl_dir?: string;
  docs?: { dir: string; concept_type: string; key?: string; fallback_type?: string };
}
/** The folders the server may import from, and the import running if one is. */
export const codeImportInfo = () => http<{ roots: string[]; running: number | null }>("/imports/code");
/** One folder looked at: what it holds for each step of the code import. */
export interface CodeImportScan {
  xref_dir: string | null;
  xref_files: number;
  xref_roots: string[];
  df: { path: string; db: string }[];
  abl_dir: string | null;
  abl_files: number;
  docs_dir: string | null;
  docs_files: number;
  truncated: boolean;
}
export const scanCodeImport = (path: string) => http<CodeImportScan>(`/imports/scan?path=${encodeURIComponent(path)}`);
export const startCodeImport = (spec: CodeImportSpec) => http<{ job: number }>("/imports/code", jsonInit("POST", spec));
/** One folder of the import roots as the path picker shows it. */
export interface Browse {
  path: string;
  /** The folder above; "" back at a root; null when listing the roots. */
  parent: string | null;
  entries: { name: string; path: string; dir: boolean }[];
  truncated: boolean;
}
/** The folders and files at `path` under the import roots; "" lists the roots. */
export const browseImport = (path: string) => http<Browse>(`/imports/browse?path=${encodeURIComponent(path)}`);

// ---- Data sources ---------------------------------------------------------

/** A foreign-key column that becomes a link to a sheet of `target_type`. */
export interface RelationRule {
  column: string;
  relation_type: string;
  target_type: string;
  create_target?: boolean;
}

/** A table (or SELECT) of a source and how it becomes sheets. */
export interface MappingSpec {
  id: number;
  name: string;
  from: string;
  concept_type: string;
  /** One column, or several comma-separated (a composite key). */
  key_column: string;
  name_column?: string | null;
  description_column?: string | null;
  date_column?: string | null;
  /** Columns read at sync time for the links only, never kept. */
  scan_columns?: string[];
  property_columns: string[];
  relations: RelationRule[];
  ns?: string | null;
  watermark_column?: string | null;
  /** A SELECT run live for a cited sheet; `{name}`, `{column}` from the sheet. */
  detail_sql?: string | null;
  last_watermark?: unknown;
  schedule_minutes: number;
  last_run_at?: string | null;
  last_status: string;
  last_report?: unknown;
}

/** A source as the API serves it: never its password. */
export interface DataSource {
  id: number;
  name: string;
  kind: string;
  location: string;
  /** ODBC: a data source name of the server's machine, or a driver. */
  dsn: string;
  driver: string;
  host: string;
  port: number;
  database: string;
  user: string;
  password_hint: string;
  encrypt: boolean;
  trust_cert: boolean;
  allow_private_hosts: boolean;
  timeout_secs: number;
  created_at: string;
  mappings: MappingSpec[];
  queries: NamedQuery[];
}

/** A live lookup: a question matching `trigger` runs `sql` with the
 * trigger's named groups bound, and the rows join the prompt. */
export interface NamedQuery {
  id: number;
  name: string;
  description: string;
  trigger: string;
  sql: string;
  max_rows: number;
  admin_only: boolean;
  enabled: boolean;
}

export type NamedQueryPatch = Partial<Omit<NamedQuery, "id">>;

export interface SourcePatch {
  name?: string;
  kind?: string;
  location?: string;
  dsn?: string;
  driver?: string;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  /** Write-only; empty keeps the stored one. */
  password?: string;
  encrypt?: boolean;
  trust_cert?: boolean;
  allow_private_hosts?: boolean;
  timeout_secs?: number;
}

export interface MappingPatch {
  name?: string;
  from?: string;
  concept_type?: string;
  key_column?: string;
  name_column?: string | null;
  description_column?: string | null;
  date_column?: string | null;
  scan_columns?: string[];
  detail_sql?: string | null;
  property_columns?: string[];
  relations?: RelationRule[];
  ns?: string | null;
  watermark_column?: string | null;
  schedule_minutes?: number;
  reset_watermark?: boolean;
}

const jsonInit = (method: string, body: unknown): RequestInit => ({
  method,
  headers: headers(true),
  body: JSON.stringify(body),
});

export const listSources = () => http<{ sources: DataSource[] }>("/sources");
/** The ODBC drivers and data source names of the server's machine. */
export const odbcCatalog = () =>
  http<{ available: boolean; drivers: string[]; dsns: { name: string; driver: string }[] }>("/sources/odbc");
/** A CSV from this computer, kept on the server: answers the path for the source. */
export const uploadSourceFile = (file: File) => {
  const form = new FormData();
  form.append("file", file, file.name);
  return http<{ path: string; bytes: number }>("/sources/files", { method: "POST", body: form, headers: headers() });
};
export const createSource = (p: SourcePatch) => http<DataSource>("/sources", jsonInit("POST", p));
export const updateSource = (id: number, p: SourcePatch) => http<DataSource>(`/sources/${id}`, jsonInit("PATCH", p));
export const deleteSource = (id: number) => http<void>(`/sources/${id}`, { method: "DELETE", headers: headers() });
export const testSource = (id: number) =>
  http<{ ok: boolean; ms?: number; error?: string }>(`/sources/${id}/test`, { method: "POST", headers: headers() });
export const listSourceTables = (id: number) =>
  http<{ tables: { schema?: string | null; name: string }[] }>(`/sources/${id}/tables`);
/** The indexes of a table, unique first: a key to pick, a watermark to check. */
export const listSourceIndexes = (id: number, table: string) =>
  http<{ indexes: { name: string; columns: string[]; unique: boolean }[] }>(`/sources/${id}/indexes?table=${encodeURIComponent(table)}`);
export const listSourceColumns = (id: number, table: string) =>
  http<{ columns: { name: string; data_type: string }[] }>(`/sources/${id}/columns?table=${encodeURIComponent(table)}`);
export const createMapping = (id: number, p: MappingPatch) => http<MappingSpec>(`/sources/${id}/mappings`, jsonInit("POST", p));
export const updateMapping = (id: number, mid: number, p: MappingPatch) =>
  http<MappingSpec>(`/sources/${id}/mappings/${mid}`, jsonInit("PATCH", p));
export const deleteMapping = (id: number, mid: number) =>
  http<void>(`/sources/${id}/mappings/${mid}`, { method: "DELETE", headers: headers() });
export const previewMapping = (id: number, mid: number) =>
  http<{ columns: { name: string; data_type: string }[]; rows: unknown[][]; sheets: { name: string; description: string; properties: Record<string, unknown> }[]; links: number; skipped: number }>(
    `/sources/${id}/mappings/${mid}/preview`,
    { method: "POST", headers: headers() },
  );
export const runMapping = (id: number, mid: number) =>
  http<{ job: number }>(`/sources/${id}/mappings/${mid}/run`, { method: "POST", headers: headers() });
export const createNamedQuery = (id: number, p: NamedQueryPatch) => http<NamedQuery>(`/sources/${id}/queries`, jsonInit("POST", p));
export const updateNamedQuery = (id: number, qid: number, p: NamedQueryPatch) =>
  http<NamedQuery>(`/sources/${id}/queries/${qid}`, jsonInit("PATCH", p));
export const deleteNamedQuery = (id: number, qid: number) =>
  http<void>(`/sources/${id}/queries/${qid}`, { method: "DELETE", headers: headers() });
export const tryNamedQuery = (id: number, qid: number, question: string) =>
  http<{ matched: boolean; sql?: string; columns?: { name: string }[]; rows?: unknown[][]; context?: string }>(
    `/sources/${id}/queries/${qid}/try`,
    jsonInit("POST", { question }),
  );

export const getQueries = () => http<{ queries: SavedQuery[] }>("/queries");
export const createQuery = (q: {
  name: string;
  query: string;
  top_k?: number;
  lexical_weight?: number;
  concept_types?: string[];
  expansion_depth?: number;
}) =>
  http<SavedQuery>("/queries", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(q),
  });
export const updateQuery = (id: number, patch: Partial<SavedQuery>) =>
  http<SavedQuery>(`/queries/${id}`, {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });
export const deleteQuery = (id: number) =>
  http<void>(`/queries/${id}`, { method: "DELETE", headers: headers() });
export const runQuery = (id: number) =>
  http<RagAnswer>(`/queries/${id}/run`, { method: "POST", headers: headers() });

// ---- Feedback --------------------------------------------------------------

export type FeedbackKind = "bug" | "error" | "evolution" | "improvement";

export interface Feedback {
  id: number;
  created_at: number;
  kind: FeedbackKind | string;
  title: string;
  description: string;
  screenshot?: string | null;
  frontend_logs: string;
  backend_logs: string;
  user_agent?: string | null;
  url?: string | null;
  reporter_email?: string | null;
}

export interface CreateFeedbackInput {
  kind: FeedbackKind | string;
  title: string;
  description?: string;
  screenshot?: string | null;
  frontend_logs?: string;
  user_agent?: string | null;
  url?: string | null;
  reporter_email?: string | null;
}

export const listFeedbacks = () => http<Feedback[]>("/feedbacks");
/** A thumb on an answer, kept with the feedback: the question, up or down, the sheets cited. */
export const rateAnswer = (question: string, cited: number[], up: boolean) =>
  createFeedback({ kind: "answer", title: question, description: `${up ? "up" : "down"} cited=${cited.join(",")}` });

/** The right-place measure of one type (see Sources › Mesurer le bon endroit). */
export interface QualityMeasure {
  type: string;
  top_k: number;
  passed: number;
  total: number;
  undated: number;
  unlinked: number;
  misses: string[];
  finished_at?: string | null;
}
export const getQuality = () => http<{ measures: QualityMeasure[] }>("/quality");
export const measurePlaces = (type: string) =>
  http<{ job: number }>("/quality/places", { method: "POST", headers: headers(true), body: JSON.stringify({ type }) });
export const createFeedback = (f: CreateFeedbackInput) =>
  http<Feedback>("/feedbacks", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(f),
  });
export const deleteFeedback = (id: number) =>
  http<void>(`/feedbacks/${id}`, { method: "DELETE", headers: headers() });

export const tailServerLogs = (limit = 200) =>
  http<{ lines: string[] }>(`/logs/tail?limit=${limit}`);

/**
 * Unsaved provider credentials, merged over the stored settings for one
 * request and never persisted. Lets the UI validate a key, resolve a product
 * id or list models before the user commits to saving.
 */
export interface LlmOverrides {
  provider?: string;
  api_key?: string;
  base_url?: string;
  product_id?: string;
  model?: string;
}

/** One entry of a provider's model catalogue. */
export interface LlmModelInfo {
  /** Value to send as the model name. */
  id: string;
  /** Display label; equals `id` unless the provider ships a nicer name. */
  label: string;
  /** Context window, when the provider advertises one. */
  max_input_tokens?: number;
  /** Provider-declared family — Infomaniak uses `"llm"`, `"image"`, … */
  kind?: string;
  beta?: boolean;
}

export interface LlmModelsResponse {
  models: LlmModelInfo[];
  /** Endpoint that was queried. Useful when a 404 needs explaining. */
  endpoint?: string;
  error?: string;
}

export interface LlmTestResponse {
  ok: boolean;
  provider: string;
  endpoint?: string;
  model?: string;
  error?: string;
}

export interface InfomaniakProduct {
  product_id: string;
  name?: string;
}

export interface InfomaniakProductsResponse {
  products: InfomaniakProduct[];
  error?: string;
}

/** Probe a provider. Never throws on a provider-side failure: read `ok`. */
export const testLlm = (ov: LlmOverrides = {}) =>
  http<LlmTestResponse>("/settings/llm/test", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(ov),
  });

/** The vector half of the search: the embedder in use, the sheets with a vector. */
export interface VectorsStatus {
  provider: string;
  model: string;
  /** `hash-<dim>` for the built-in vectors, `<model>@<base url>` for a provider's. */
  embedder: string;
  dim: number;
  sheets: number;
  embedded: number;
  /** The rebuild running, if one is. */
  job: number | null;
}

export const getVectors = () => http<VectorsStatus>("/index/vectors");
/** Rebuild the vectors with the provider of the settings: a job to follow. */
export const startVectors = () =>
  http<{ job: number }>("/index/vectors", { method: "POST", headers: headers() });

export interface EmbeddingsTestResponse {
  ok: boolean;
  provider: string;
  model?: string;
  dim?: number;
  error?: string;
}

/** One text to the embedding provider. Never throws on a provider-side failure: read `ok`. */
export const testEmbeddings = (ov: LlmOverrides = {}) =>
  http<EmbeddingsTestResponse>("/settings/embeddings/test", jsonInit("POST", ov));

/** Model catalogue, optionally using credentials that are not saved yet. */
export const listLlmModels = (ov: LlmOverrides = {}) =>
  http<LlmModelsResponse>("/settings/llm/models", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(ov),
  });

/** Resolve the Infomaniak AI Tools product id(s) a token can reach. */
export const listInfomaniakProducts = (api_key?: string) =>
  http<InfomaniakProductsResponse>("/settings/llm/infomaniak/products", {
    method: "POST",
    headers: headers(true),
    body: JSON.stringify(api_key ? { api_key } : {}),
  });

export const getSettings = () => http<Settings>("/settings");
export const getOcrStatus = () => http<OcrStatus>("/settings/ocr/status");
export const patchSettings = (patch: SettingsPatch) =>
  http<Settings>("/settings", {
    method: "PATCH",
    headers: headers(true),
    body: JSON.stringify(patch),
  });
