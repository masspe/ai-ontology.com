// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import Layout from "./layout/Layout";
import Dashboard from "./pages/Dashboard";
import OntologyBuilder from "./pages/OntologyBuilder";
import Files from "./pages/Files";
import IngestWizard from "./pages/IngestWizard";
import GraphView from "./pages/GraphView";
import Concepts from "./pages/Concepts";
import ConceptSheet from "./pages/ConceptSheet";
import Rules from "./pages/Rules";
import Queries from "./pages/Queries";
import Actions from "./pages/Actions";
import Settings from "./pages/Settings";
import Access from "./pages/Access";
import Sources from "./pages/Sources";
import ImportCode from "./pages/ImportCode";
import Types from "./pages/Types";
// @ts-expect-error JSX module
import Login from "./pages/Login.jsx";
// @ts-expect-error JSX module
import Signup from "./pages/Signup.jsx";
// @ts-expect-error JSX module
import OAuthCallback from "./pages/OAuthCallback.jsx";
// @ts-expect-error JSX module
import ProtectedRoute from "./routes/ProtectedRoute.jsx";
// @ts-expect-error JSX module
import { ToastProvider } from "./components/Toast.jsx";
// @ts-expect-error JSX module
import { ConfirmProvider } from "./components/ConfirmDialog.jsx";

export default function App() {
  return (
    <BrowserRouter>
      <ToastProvider>
        <ConfirmProvider>
        <Routes>
          <Route path="/login" element={<Login />} />
          <Route path="/signup" element={<Signup />} />
          <Route path="/oauth/callback" element={<OAuthCallback />} />
          <Route element={<ProtectedRoute><Layout /></ProtectedRoute>}>
            <Route index element={<Dashboard />} />
            <Route path="builder" element={<OntologyBuilder />} />
            <Route path="files" element={<Files />} />
            <Route path="ingest" element={<IngestWizard />} />
            <Route path="graph" element={<GraphView />} />
            <Route path="concepts" element={<Concepts />} />
            <Route path="concepts/:id" element={<ConceptSheet />} />
            <Route path="rules" element={<Rules />} />
            <Route path="queries" element={<Queries />} />
            <Route path="actions" element={<Actions />} />
            <Route path="settings" element={<Settings />} />
            <Route path="access" element={<Access />} />
            <Route path="sources" element={<Sources />} />
            <Route path="import-code" element={<ImportCode />} />
            <Route path="types" element={<Types />} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Route>
        </Routes>
        </ConfirmProvider>
      </ToastProvider>
    </BrowserRouter>
  );
}
