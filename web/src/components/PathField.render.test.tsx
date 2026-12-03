// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The path field: « … » opens the picker on the field's folder (or the
// roots), folders navigate, ↑ climbs, a folder or a file is picked, the
// server's refusal and a truncated listing are shown, Escape closes.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import PathField from "./PathField";
import { fireEvent, renderPage, screen, waitFor, within } from "../test/render";
import { setLang } from "../lib/i18n";

vi.mock("../api", async () => {
  const actual = await vi.importActual<typeof import("../api")>("../api");
  return { ...actual, browseImport: vi.fn() };
});
import * as api from "../api";
const browse = api.browseImport as unknown as ReturnType<typeof vi.fn>;

const TREE: Record<string, object> = {
  "": { path: "", parent: null, entries: [{ name: "/corpus", path: "/corpus", dir: true }], truncated: false },
  "/corpus": {
    path: "/corpus", parent: "", truncated: false,
    entries: [{ name: "xref", path: "/corpus/xref", dir: true }, { name: "appdb.df", path: "/corpus/appdb.df", dir: false }],
  },
  "/corpus/xref": { path: "/corpus/xref", parent: "/corpus", entries: [], truncated: false },
  "/corpus/big": { path: "/corpus/big", parent: "/corpus", entries: [{ name: "a", path: "/corpus/big/a", dir: false }], truncated: true },
};

function Harness({ files = false, initial = "" }: { files?: boolean; initial?: string }) {
  const [v, setV] = useState(initial);
  return (
    <label>
      Chemin
      <PathField value={v} onChange={setV} files={files} placeholder="/x" />
    </label>
  );
}

beforeEach(() => {
  setLang("fr", false);
  browse.mockImplementation(async (p: string) => {
    if (p in TREE) return TREE[p];
    throw new Error(`${p} is outside the import roots`);
  });
});

describe("PathField", () => {
  it("opens on the roots, walks into a folder and picks it", async () => {
    renderPage(<Harness />);
    const input = screen.getByLabelText("Chemin");
    fireEvent.click(screen.getByRole("button", { name: "Parcourir" }));
    const dlg = await screen.findByRole("dialog", { name: "Choisir un dossier" });
    expect(dlg).toHaveTextContent("Dossiers d'import");
    expect(within(dlg).getByRole("button", { name: "Dossier parent" })).toBeDisabled();
    expect(within(dlg).getByRole("button", { name: "Choisir ce dossier" })).toBeDisabled();
    fireEvent.click(await within(dlg).findByRole("button", { name: "/corpus" }));
    expect(await within(dlg).findByRole("button", { name: "xref" })).toBeEnabled();
    // A file cannot be picked where a folder is asked.
    expect(within(dlg).getByRole("button", { name: "appdb.df" })).toBeDisabled();
    fireEvent.click(within(dlg).getByRole("button", { name: "xref" }));
    expect(await within(dlg).findByText("Dossier vide")).toBeInTheDocument();
    fireEvent.click(within(dlg).getByRole("button", { name: "Dossier parent" }));
    await within(dlg).findByRole("button", { name: "xref" });
    fireEvent.click(within(dlg).getByRole("button", { name: "Choisir ce dossier" }));
    expect(input).toHaveValue("/corpus");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("starts in the file's folder, picks a file, and shows a truncated listing", async () => {
    renderPage(<Harness files initial="/corpus/old.df" />);
    fireEvent.click(screen.getByRole("button", { name: "Parcourir" }));
    const dlg = await screen.findByRole("dialog", { name: "Choisir un fichier" });
    expect(browse).toHaveBeenCalledWith("/corpus");
    expect(within(dlg).queryByRole("button", { name: "Choisir ce dossier" })).toBeNull();
    fireEvent.click(await within(dlg).findByRole("button", { name: "appdb.df" }));
    expect(screen.getByLabelText("Chemin")).toHaveValue("/corpus/appdb.df");

    fireEvent.change(screen.getByLabelText("Chemin"), { target: { value: "/corpus/big/x" } });
    fireEvent.click(screen.getByRole("button", { name: "Parcourir" }));
    expect(await screen.findByText(/Liste tronquée/)).toBeInTheDocument();
  });

  it("falls back to the roots when the field's path is refused, shows a later refusal, and closes on Escape", async () => {
    renderPage(<Harness initial="/elsewhere" />);
    fireEvent.click(screen.getByRole("button", { name: "Parcourir" }));
    const dlg = await screen.findByRole("dialog");
    expect(await within(dlg).findByRole("button", { name: "/corpus" })).toBeInTheDocument();
    expect(within(dlg).queryByText(/outside/)).toBeNull();
    browse.mockRejectedValueOnce(new Error("/corpus: permission denied"));
    fireEvent.click(within(dlg).getByRole("button", { name: "/corpus" }));
    expect(await within(dlg).findByText(/permission denied/)).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByLabelText("Chemin")).toHaveValue("/elsewhere");
  });

  it("renders in English", async () => {
    setLang("en", false);
    renderPage(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Browse" }));
    const dlg = await screen.findByRole("dialog", { name: "Choose a folder" });
    expect(dlg).toHaveTextContent("Import folders");
    expect(within(dlg).getByRole("button", { name: "Choose this folder" })).toBeInTheDocument();
    fireEvent.click(within(dlg).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
