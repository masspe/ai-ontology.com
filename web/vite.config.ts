// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
// 
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// API base URL the React app talks to. Override at build time with
// VITE_API_BASE — useful when serving the bundle from a different host
// than the ontology server.
// Vite dev server proxies all API calls to the ontology backend so the
// React app can use same-origin URLs ("/stats", "/ask", …) without CORS
// or VITE_API_BASE config. Override the target with ONTOLOGY_API_URL.
const API_TARGET = process.env.ONTOLOGY_API_URL || "http://127.0.0.1:5000";
const AUTH_TARGET = process.env.AUTH_API_URL || "http://127.0.0.1:4000";

const API_PATHS = [
  "/healthz",
  "/stats",
  "/metrics",
  "/ontology",
  "/concepts",
  "/relations",
  "/retrieve",
  "/subgraph",
  "/ask",
  "/path",
  "/compact",
  "/upload",
  "/export",
  "/files",
  "/queries",
  "/settings",
  "/ingest",
  "/rules",
  "/actions",
  "/sources",
  "/jobs",
  "/approvals",
  "/audit",
  "/readyz",
  "/backup",
  "/reset",
  "/imports",
  "/feedbacks",
  "/logs",
  "/docs",
  "/openapi",
  // A regex: the prefix "/index" would also catch /index.html.
  "^/index/",
];

// A page load of an app route that is also an API path (`/sources`,
// `/actions`, …) gets the app, not the API's JSON.
const bypass = (req: { headers: { accept?: string } }) =>
  req.headers.accept?.includes("text/html") ? "/index.html" : undefined;

export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    // The finance example is imported from ../examples at build time
    // (src/lib/example.ts); the dev server must be allowed to read it.
    fs: { allow: [".."] },
    proxy: {
      ...Object.fromEntries(
        API_PATHS.map((p) => [p, { target: API_TARGET, changeOrigin: true, ws: true, bypass }]),
      ),
      "/auth": { target: AUTH_TARGET, changeOrigin: true, ws: true },
    },
  },
});
