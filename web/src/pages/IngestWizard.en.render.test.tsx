// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The ingest wizard in English.

import { beforeEach, describe, expect, it, vi } from "vitest";
import IngestWizard from "./IngestWizard";
import { renderPage, screen } from "../test/render";
import { setLang } from "../lib/i18n";

vi.mock("../lib/extractText", () => ({
  prepareForIngest: vi.fn(),
  terminateOcrWorker: vi.fn(() => Promise.resolve()),
}));

beforeEach(() => {
  setLang("en", false);
});

describe("IngestWizard, English", () => {
  it("renders the upload step in English", async () => {
    renderPage(<IngestWizard />);
    expect(await screen.findByRole("heading", { name: "Import a document" })).toBeInTheDocument();
    expect(screen.getByText("Document language (ISO-639-1)")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Analyse the document" })).toBeDisabled();
  });
});
