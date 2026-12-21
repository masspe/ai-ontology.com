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
  return { ...actual, codeImportInfo: vi.fn(), startCodeImport: vi.fn(), listJobs: vi.fn(), scanCodeImport: vi.fn() };
});
import * as api from "../api";
const m = api as unknown as Record<string, ReturnType<typeof vi.fn>>;

const done = {
  id: 7, kind: "import", label: "code", status: "done", progress: 4, total: 4, message: "search index rebuilt", log: ["xref: {}", "search index rebuilt"],
  result: { steps: [
    { step: "xref", concepts: 12, relations: 30, updated: 0, unchanged: 0, bytes: 2048, refused: 0 },
    { step: "df", concepts: 3, relations: 9, updated: 2, unchanged: 1, tables: 3, db: "appdb" },
    { step: "docs", concepts: 0, relations: 0, updated: 0, unchanged: 0, files: 5, attached: 0, unmatched: 5 },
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
    expect(go).toBeEnabled();
    m.listJobs.mockResolvedValue({ jobs: [{ ...done, status: "running", progress: 1, log: ["reading the cross-references in /corpus/xref"], result: undefined }] });
    fireEvent.click(go);
    expect(m.startCodeImport).toHaveBeenCalledWith({
      xref_dir: "/corpus/xref", xref_roots: ["src", "lib"],
      df: [{ path: "/corpus/appdb.df", db: "appdb" }],
      abl_dir: "/corpus/src",
      docs: { dir: "/corpus/help", concept_type: "Screen", key: "\\(([a-z]{2}\\d{3}[a-z0-9]*)\\)" },
    });
    expect(await screen.findByRole("button", { name: "En cours…" })).toBeDisabled();
    const bar = await screen.findByRole("progressbar", {}, { timeout: 3000 });
    await waitFor(() => expect(bar).toHaveAttribute("aria-valuenow", "25"), { timeout: 3000 });
    expect(screen.getByText("étape 2 / 4")).toBeInTheDocument();
    expect(screen.getByText(/reading the cross-references/)).toBeInTheDocument();
    m.listJobs.mockResolvedValue({ jobs: [done] });
    await waitFor(() => expect(screen.queryByRole("progressbar")).toBeNull(), { timeout: 3000 });
    expect(screen.getByText("✓ Terminé")).toHaveClass("badge-success");
    // The totals over the steps replace the last log line; the log is gone.
    expect(screen.getByText(/15 fiches créées, 39 liens, 2 mises à jour, 1 inchangées\./)).toBeInTheDocument();
    expect(screen.queryByText(/search index rebuilt/)).toBeNull();
    // Not one help page found its sheet: said in words.
    expect(screen.getByText(/Aucune page d'aide n'a trouvé sa fiche/)).toBeInTheDocument();
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows).toHaveLength(3);
    expect(rows[0]).toHaveTextContent("Références croisées123000");
    expect(rows[0]).toHaveTextContent("2048 octets · 0 fichiers refusés");
    expect(rows[1]).toHaveTextContent("Schéma appdb");
    expect(rows[1]).toHaveTextContent("3 tables");
    expect(rows[2]).toHaveTextContent("Aide");
    expect(rows[2]).toHaveTextContent("5 fichiers · 0 rattachés · 5 sans fiche");
    expect(screen.getByRole("button", { name: "Lancer l'import" })).toBeEnabled();
  });

  it("scans one folder into the four paths, lets the database names be fixed, and sends them", async () => {
    m.scanCodeImport.mockResolvedValue({
      xref_dir: "/corpus/erp/xref", xref_files: 6880, xref_roots: ["d:/vendor/app/erp", "d:/vendor/app/erp2"],
      df: [{ path: "/corpus/erp/dumps/appdb201026.df", db: "appdb" }, { path: "/corpus/erp/dumps/secdefinition.df", db: "secdefinition" }],
      abl_dir: "/corpus/erp/src", abl_files: 8351, docs_dir: "/corpus/erp/src/help/Doc/F", docs_files: 498, truncated: false,
    });
    m.startCodeImport.mockResolvedValue({ job: 7 });
    renderPage(<ImportCode />);
    await screen.findByText("Chemins sur le serveur, sous : /corpus");
    const go = () => screen.getByRole("button", { name: "Analyser" });
    expect(go()).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Dossier du logiciel"), { target: { value: "/corpus/erp" } });
    fireEvent.click(go());
    expect(await screen.findByRole("status")).toHaveTextContent("6880 fichiers de références croisées · 2 dictionnaires (.df) · 8351 fichiers source · 498 pages d'aide");
    expect(m.scanCodeImport).toHaveBeenCalledWith("/corpus/erp");
    // The paths are filled; the proposed database name of a dump is fixed by hand.
    expect(screen.getByLabelText("Dossier des références croisées (XREF)")).toHaveValue("/corpus/erp/xref");
    expect(screen.getByLabelText(/PROPATH/)).toHaveValue("d:/vendor/app/erp, d:/vendor/app/erp2");
    expect(screen.getByLabelText("Dossier de l'aide")).toHaveValue("/corpus/erp/src/help/Doc/F");
    fireEvent.change(screen.getByLabelText("Base de secdefinition.df"), { target: { value: "sec" } });
    fireEvent.click(screen.getByRole("button", { name: "Lancer l'import" }));
    expect(m.startCodeImport).toHaveBeenCalledWith({
      xref_dir: "/corpus/erp/xref", xref_roots: ["d:/vendor/app/erp", "d:/vendor/app/erp2"],
      df: [{ path: "/corpus/erp/dumps/appdb201026.df", db: "appdb" }, { path: "/corpus/erp/dumps/secdefinition.df", db: "sec" }],
      abl_dir: "/corpus/erp/src",
      docs: { dir: "/corpus/erp/src/help/Doc/F", concept_type: "Screen", key: "\\(([a-z]{2}\\d{3}[a-z0-9]*)\\)" },
    });
    // A folder with nothing recognised, a scan that stopped early, a refused scan.
    m.scanCodeImport.mockResolvedValue({ xref_dir: "/x", xref_files: 3, xref_roots: [], df: [], abl_dir: null, abl_files: 0, docs_dir: null, docs_files: 0, truncated: true });
    fireEvent.click(go());
    expect(await screen.findByText(/Aucune racine de compilation reconnue/)).toBeInTheDocument();
    expect(screen.getByText(/Dossier très grand/)).toBeInTheDocument();
    expect(screen.getByLabelText("Fichier .df")).toHaveValue("");
    m.scanCodeImport.mockRejectedValue(new Error("/corpus/erp is outside the import roots"));
    fireEvent.click(go());
    expect(await screen.findByText(/outside the import roots/)).toHaveClass("error-banner");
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
