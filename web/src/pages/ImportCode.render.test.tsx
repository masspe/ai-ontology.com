// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The code import page: no root says how to start the server; the paths
// are sent as the job's request; the job is followed to its report; a
// running import found on arrival is followed; a refusal is shown.

import { beforeEach, describe, expect, it, vi } from "vitest";
import ImportCode from "./ImportCode";
import { fireEvent, renderPage, screen, waitFor } from "../test/render";
import { setLang } from "../lib/i18n";

vi.mock("../api", async () => {
  const actual = await vi.importActual<typeof import("../api")>("../api");
  return { ...actual, codeImportInfo: vi.fn(), startCodeImport: vi.fn(), listJobs: vi.fn() };
});
import * as api from "../api";
const m = api as unknown as Record<string, ReturnType<typeof vi.fn>>;

const done = {
  id: 7, kind: "import", label: "code", status: "done", progress: 4, total: 4, message: "rebuilding the search index", log: ["xref: {}", "rebuilding the search index"],
  result: { steps: [
    { step: "xref", concepts: 12, relations: 30, updated: 0, unchanged: 0, bytes: 2048, refused: 0 },
    { step: "df", concepts: 3, relations: 9, updated: 2, unchanged: 1, tables: 3 },
  ] },
};

beforeEach(() => {
  setLang("fr", false);
  m.codeImportInfo.mockResolvedValue({ roots: ["/corpus"], running: null });
  m.listJobs.mockResolvedValue({ jobs: [] });
});

describe("ImportCode page", () => {
  it("without an import root says how to start the server and waits", async () => {
    m.codeImportInfo.mockResolvedValue({ roots: [], running: null });
    renderPage(<ImportCode />);
    expect(await screen.findByText(/démarrez le serveur avec --import-root/)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Dossier des sources (ABL)"), { target: { value: "/corpus/src" } });
    expect(screen.getByRole("button", { name: "Lancer l'import" })).toBeDisabled();
  });

  it("sends the paths as one request, follows the job and shows the report", async () => {
    m.startCodeImport.mockResolvedValue({ job: 7 });
    renderPage(<ImportCode />);
    expect(await screen.findByText("Chemins sur le serveur, sous : /corpus")).toBeInTheDocument();
    const go = screen.getByRole("button", { name: "Lancer l'import" });
    expect(go).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Dossier des références croisées (XREF)"), { target: { value: "/corpus/xref" } });
    fireEvent.change(screen.getByLabelText(/PROPATH/), { target: { value: "src, lib" } });
    fireEvent.change(screen.getByLabelText("Fichier .df"), { target: { value: "/corpus/appdb.df" } });
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "appdb" } });
    // A second dump row, removed again: it is not sent.
    fireEvent.click(screen.getByRole("button", { name: "+ Ajouter une base" }));
    expect(screen.getAllByLabelText("Fichier .df")).toHaveLength(2);
    fireEvent.click(screen.getAllByRole("button", { name: "Retirer" })[1]);
    expect(screen.getAllByLabelText("Fichier .df")).toHaveLength(1);
    fireEvent.change(screen.getByLabelText("Dossier des sources (ABL)"), { target: { value: "/corpus/src" } });
    fireEvent.change(screen.getByLabelText("Dossier de l'aide"), { target: { value: "/corpus/help" } });
    fireEvent.change(screen.getByLabelText("Type de fiche des documents"), { target: { value: "Screen" } });
    expect(go).toBeEnabled();
    m.listJobs.mockResolvedValue({ jobs: [{ ...done, status: "running", progress: 1, log: ["reading the cross-references in /corpus/xref"], result: undefined }] });
    fireEvent.click(go);
    expect(m.startCodeImport).toHaveBeenCalledWith({
      xref_dir: "/corpus/xref", xref_roots: ["src", "lib"],
      df: [{ path: "/corpus/appdb.df", db: "appdb" }],
      abl_dir: "/corpus/src",
      docs: { dir: "/corpus/help", concept_type: "Screen", key: undefined },
    });
    expect(await screen.findByRole("button", { name: "En cours…" })).toBeDisabled();
    const bar = await screen.findByRole("progressbar", {}, { timeout: 3000 });
    await waitFor(() => expect(bar).toHaveAttribute("aria-valuenow", "25"), { timeout: 3000 });
    expect(screen.getByText("étape 2 / 4")).toBeInTheDocument();
    expect(screen.getByText(/reading the cross-references/)).toBeInTheDocument();
    m.listJobs.mockResolvedValue({ jobs: [done] });
    await waitFor(() => expect(screen.queryByRole("progressbar")).toBeNull(), { timeout: 3000 });
    expect(screen.getByText("✓ OK")).toHaveClass("badge-success");
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("xref123000");
    expect(rows[0]).toHaveTextContent("2048 octets · 0 fichiers refusés");
    expect(rows[1]).toHaveTextContent("3 tables");
    expect(screen.getByRole("button", { name: "Lancer l'import" })).toBeEnabled();
  });

  it("follows an import already running when the page opens, and shows a failure", async () => {
    m.codeImportInfo.mockResolvedValue({ roots: ["/corpus"], running: 9 });
    m.listJobs.mockResolvedValue({ jobs: [{ ...done, id: 9, status: "failed", message: "/corpus/x.df: not found", result: undefined }] });
    renderPage(<ImportCode />);
    expect(await screen.findByRole("progressbar")).toBeInTheDocument();
    expect(await screen.findByText("✕ Échec", {}, { timeout: 3000 })).toHaveClass("badge-danger");
    expect(screen.getByText(/x\.df: not found/)).toBeInTheDocument();
  });

  it("shows the server's reason when the import is refused", async () => {
    m.startCodeImport.mockRejectedValue(new Error("/elsewhere/xref is outside the import roots"));
    renderPage(<ImportCode />);
    await screen.findByText("Chemins sur le serveur, sous : /corpus");
    fireEvent.change(screen.getByLabelText("Dossier des références croisées (XREF)"), { target: { value: "/elsewhere/xref" } });
    fireEvent.click(screen.getByRole("button", { name: "Lancer l'import" }));
    expect(await screen.findByText(/outside the import roots/)).toHaveClass("error-banner");
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("renders in English", async () => {
    setLang("en", false);
    renderPage(<ImportCode />);
    expect(await screen.findByText("Server paths, under: /corpus")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "A software's code" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start the import" })).toBeInTheDocument();
  });
});
