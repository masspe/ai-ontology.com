// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The "⋯" menu: opens on its button, runs a choice and closes, closes on
// Escape and on a click elsewhere.
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import RowMenu from "./RowMenu";

describe("RowMenu", () => {
  it("opens, runs the chosen action and closes", () => {
    const edit = vi.fn();
    render(<RowMenu items={[{ label: "Modifier", onClick: edit }, { label: "Supprimer", onClick: () => {}, danger: true }]} />);
    const more = screen.getByRole("button", { name: "Plus d'actions" });
    expect(screen.queryByRole("menu")).toBeNull();
    fireEvent.click(more);
    expect(more).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("menuitem", { name: "Supprimer" })).toHaveClass("row-menu-danger");
    fireEvent.click(screen.getByRole("menuitem", { name: "Modifier" }));
    expect(edit).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("closes on Escape and on a click elsewhere", () => {
    render(
      <div>
        <p>elsewhere</p>
        <RowMenu label="More" items={[{ label: "A", onClick: () => {} }]} />
      </div>,
    );
    const more = screen.getByRole("button", { name: "More" });
    fireEvent.click(more);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    fireEvent.click(more);
    fireEvent.mouseDown(screen.getByRole("menuitem", { name: "A" }));
    expect(screen.getByRole("menu")).toBeInTheDocument();
    fireEvent.mouseDown(screen.getByText("elsewhere"));
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
