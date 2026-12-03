// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The types page: the model is loaded and the card shows its tabs; a
// change reloads the model; a failed load is shown; English.

import { beforeEach, describe, expect, it, vi } from "vitest";
import Types from "./Types";
import { renderPage, screen, waitFor } from "../test/render";
import { setLang } from "../lib/i18n";

vi.mock("../api", async () => {
  const actual = await vi.importActual<typeof import("../api")>("../api");
  return { ...actual, getOntology: vi.fn(), listConcepts: vi.fn(), replaceOntology: vi.fn() };
});
import * as api from "../api";
const m = api as unknown as Record<string, ReturnType<typeof vi.fn>>;

const ontology = { concept_types: { Note: { name: "Note" } }, relation_types: {} };

beforeEach(() => {
  setLang("fr", false);
  m.getOntology.mockResolvedValue(ontology);
  m.listConcepts.mockResolvedValue({ total: 0, concepts: [], next_cursor: null });
  m.replaceOntology.mockImplementation(async (o: unknown) => o);
});

describe("Types page", () => {
  it("loads the model, shows the four tabs, and reloads after a change", async () => {
    const { user } = renderPage(<Types />);
    expect(screen.getByRole("heading", { name: "Types du modèle" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Types de fiche (1)" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Types de règle (0)" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Types d'action (0)" })).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Types de règle (0)" }));
    await user.click(screen.getByRole("button", { name: "Ajouter un type de règle" }));
    await user.type(screen.getByLabelText("Nom"), "verif");
    await user.click(screen.getByRole("button", { name: "Enregistrer" }));
    await waitFor(() => expect(m.getOntology).toHaveBeenCalledTimes(2));
  });

  it("shows why the model could not be loaded", async () => {
    m.getOntology.mockRejectedValue(new Error("HTTP 503"));
    renderPage(<Types />);
    expect(await screen.findByText("HTTP 503")).toHaveClass("error-banner");
  });

  it("renders in English", async () => {
    setLang("en", false);
    renderPage(<Types />);
    expect(screen.getByRole("heading", { name: "Model types" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Action types (0)" })).toBeInTheDocument();
  });
});
