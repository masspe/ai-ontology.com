// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Rendering tests of the graph canvas: the React Flow scene is mounted for
// real (jsdom, no layout engine) and driven through the node / pane DOM
// events React Flow wires: click, double-click, hover, pane click, and the
// imperative handle (fit / zoom / focusNode).

import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { renderPage } from "../test/render";
import GraphCanvas, { EDGE_DRAW_MAX, EDGE_LABEL_MAX, HUB_LINKS, type GraphCanvasHandle } from "./GraphCanvas";
import type { Subgraph } from "../api";

const subgraph: Subgraph = {
  concepts: [
    { id: 1, concept_type: "Person", name: "Alice" },
    { id: 2, concept_type: "Company", name: "ACME" },
    { id: 3, concept_type: "Person", name: "Bob" },
    { id: 4, concept_type: "City", name: "Geneva" },
  ],
  relations: [
    { id: 10, relation_type: "worksAt", source: 1, target: 2 },
    { id: 11, relation_type: "knows", source: 1, target: 3 },
    { id: 12, relation_type: "basedIn", source: 2, target: 4 },
  ],
};

const node = (id: number) => screen.getByTestId(`rf__node-${id}`);
const edge = (id: number) => screen.getByTestId(`rf__edge-r${id}`);
const edgePath = (id: number) => edge(id).querySelector("path") as SVGPathElement;
const pane = () => document.querySelector(".react-flow__pane") as HTMLElement;

// The palette colours as jsdom serialises them in inline styles.
const BLUE = "rgb(10, 159, 174)"; // #0A9FAE, first of the palette
const VIOLET = "rgb(200, 63, 56)"; // #C83F38, second
const GREEN = "rgb(52, 112, 204)"; // #3470CC, third
const RED = "rgb(255, 0, 0)"; // #ff0000
const GREY = "rgb(185, 192, 201)"; // --border-strong fallback, unfocused edge
const DIM = "rgb(216, 220, 226)"; // --border fallback, dimmed edge

/**
 * React Flow only sizes a node (and therefore draws its edges) when its
 * ResizeObserver reports the node element. jsdom never lays anything out, so
 * this stub reports every observed element straight away.
 */
class FiringResizeObserver {
  constructor(private readonly cb: ResizeObserverCallback) {}
  observe(target: Element): void {
    const entry = { target, contentRect: target.getBoundingClientRect() } as unknown as ResizeObserverEntry;
    queueMicrotask(() => this.cb([entry], this as unknown as ResizeObserver));
  }
  unobserve(): void {}
  disconnect(): void {}
}

/** Enough of DOMMatrixReadOnly for React Flow to read the viewport zoom. */
class DOMMatrixStub {
  m22 = 1;
  constructor(transform?: string) {
    const m = /scale\(([\d.]+)\)/.exec(transform ?? "");
    if (m) this.m22 = Number(m[1]);
  }
}

beforeEach(() => {
  // React Flow measures its container and its nodes; jsdom has no layout, so
  // every element reports a fixed box.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    x: 0, y: 0, top: 0, left: 0, right: 800, bottom: 600, width: 800, height: 600, toJSON: () => ({}),
  } as DOMRect);
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 800 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 600 });
  vi.stubGlobal("ResizeObserver", FiringResizeObserver);
  vi.stubGlobal("DOMMatrixReadOnly", DOMMatrixStub);
  // Edge labels measure their text box; jsdom has no SVG geometry.
  Object.defineProperty(SVGElement.prototype, "getBBox", {
    configurable: true,
    value: () => ({ x: 0, y: 0, width: 40, height: 12 }),
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  delete (SVGElement.prototype as unknown as { getBBox?: unknown }).getBBox;
});

/**
 * React Flow draws only what is inside the viewport (`onlyRenderVisibleElements`);
 * a wide layout under jsdom would leave its far nodes unmeasured and their
 * links undrawn. A huge pane keeps every node of a big fixture on screen.
 */
function widePane(): void {
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 100_000 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 100_000 });
}

describe("GraphCanvas", () => {
  it("shows the empty state without a subgraph or without concepts", () => {
    const { rerender } = renderPage(<GraphCanvas subgraph={null} />);
    expect(screen.getByText(/le graphe est vide/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Déposez des fichiers" })).toHaveAttribute("href", "/files");
    rerender(<GraphCanvas subgraph={{ concepts: [], relations: [] }} />);
    expect(screen.getByText(/le graphe est vide/)).toBeInTheDocument();
  });

  it("renders one node per concept with its label, and one labelled edge per relation", async () => {
    render(<GraphCanvas subgraph={subgraph} />);
    expect(await screen.findByText("Alice")).toBeInTheDocument();
    for (const c of subgraph.concepts) expect(node(c.id)).toBeInTheDocument();
    expect(screen.getByText("Geneva")).toBeInTheDocument();
    expect(document.querySelectorAll(".react-flow__node")).toHaveLength(4);
    // Edges appear once the nodes are measured.
    expect(await screen.findByTestId("rf__edge-r10")).toBeInTheDocument();
    expect(document.querySelectorAll(".react-flow__edge")).toHaveLength(3);
    expect(screen.getByText("worksAt")).toBeInTheDocument();
  });

  it("hides node and edge labels when asked", async () => {
    render(<GraphCanvas subgraph={subgraph} showLabels={false} />);
    await screen.findByTestId("rf__edge-r10");
    expect(screen.queryByText("Alice")).toBeNull();
    expect(screen.queryByText("worksAt")).toBeNull();
  });

  it("drops the edge labels past EDGE_LABEL_MAX links, keeping the node labels", async () => {
    const concepts = Array.from({ length: EDGE_LABEL_MAX + 2 }, (_, i) => ({ id: i + 1, concept_type: "T", name: `n${i + 1}` }));
    const relations = Array.from({ length: EDGE_LABEL_MAX + 1 }, (_, i) => ({
      id: i + 1,
      relation_type: "linked",
      source: 1,
      target: i + 2,
    }));
    render(<GraphCanvas subgraph={{ concepts, relations }} />);
    await screen.findByTestId("rf__edge-r1");
    expect(screen.getByText(`n1 +${EDGE_LABEL_MAX + 1 - HUB_LINKS}`)).toBeInTheDocument();
    expect(screen.queryByText("linked")).toBeNull();
  });

  it("colours nodes by concept type: explicit colours first, then a stable fallback palette", async () => {
    const { rerender } = render(<GraphCanvas subgraph={subgraph} conceptTypeColors={{ Person: "#ff0000" }} />);
    await screen.findByTestId("rf__node-1");
    // Person → explicit red; Company / City → first two palette entries.
    expect(node(1).style.border).toContain(RED);
    expect(node(3).style.border).toContain(RED);
    expect(node(2).style.border).toContain(BLUE);
    expect(node(4).style.border).toContain(VIOLET);
    // Without a map every type comes from the palette, in first-seen order.
    rerender(<GraphCanvas subgraph={subgraph} />);
    expect(node(1).style.border).toContain(BLUE);
    expect(node(2).style.border).toContain(VIOLET);
    expect(node(4).style.border).toContain(GREEN);
  });

  it("reports node clicks, double-clicks and pane clicks to the parent", async () => {
    const onNodeClick = vi.fn();
    const onNodeDoubleClick = vi.fn();
    const onPaneClick = vi.fn();
    render(
      <GraphCanvas subgraph={subgraph} onNodeClick={onNodeClick} onNodeDoubleClick={onNodeDoubleClick} onPaneClick={onPaneClick} />,
    );
    await screen.findByTestId("rf__node-1");
    fireEvent.click(node(2));
    expect(onNodeClick).toHaveBeenCalledWith("2");
    fireEvent.doubleClick(node(3));
    expect(onNodeDoubleClick).toHaveBeenCalledWith("3");
    fireEvent.click(pane());
    expect(onPaneClick).toHaveBeenCalledTimes(1);
  });

  it("tolerates missing callbacks", async () => {
    render(<GraphCanvas subgraph={subgraph} />);
    await screen.findByTestId("rf__node-1");
    expect(() => {
      fireEvent.click(node(1));
      fireEvent.doubleClick(node(1));
      fireEvent.click(pane());
    }).not.toThrow();
  });

  it("emphasises the selected node and its edges by class, keeping the others' identity", async () => {
    const { rerender } = render(<GraphCanvas subgraph={subgraph} selectedNodeId={null} />);
    await screen.findByTestId("rf__edge-r10");
    expect(node(1)).not.toHaveClass("gv-selected");
    expect(node(1).style.border.startsWith("1.5px")).toBe(true);
    // No focus: every edge is grey and static.
    expect(edge(10)).not.toHaveClass("gv-focus");
    expect(edgePath(10).style.stroke).toBe(GREY);
    const untouchedBefore = node(4);
    rerender(<GraphCanvas subgraph={subgraph} selectedNodeId="1" />);
    expect(node(1)).toHaveClass("gv-selected");
    // The border is static: the emphasis is an outline from the stylesheet.
    expect(node(1).style.border.startsWith("1.5px")).toBe(true);
    expect(node(1).style.boxShadow).toBe("");
    // The selected node's edges take its colour; others stay grey, nothing animates.
    expect(await screen.findByTestId("rf__edge-r10")).toHaveClass("gv-focus");
    expect(edgePath(10).style.stroke).toBe(BLUE);
    expect(edge(12)).not.toHaveClass("gv-focus");
    expect(edgePath(12).style.stroke).toBe(GREY);
    expect(document.querySelector(".animated")).toBeNull();
    // A node outside the change keeps its DOM element: it was not re-rendered.
    expect(node(4)).toBe(untouchedBefore);
  });

  it("dims everything outside the focus set when highlightPaths is on", async () => {
    render(<GraphCanvas subgraph={subgraph} highlightPaths selectedNodeId="4" />);
    await screen.findByTestId("rf__edge-r10");
    // 4 (Geneva) is linked to 2 (ACME) only: 1 and 3 are dimmed.
    expect(node(4)).not.toHaveClass("gv-dim");
    expect(node(2)).not.toHaveClass("gv-dim");
    expect(node(1)).toHaveClass("gv-dim");
    expect(node(3)).toHaveClass("gv-dim");
    // Same for edges: 2→4 stays sharp, 1→2 and 1→3 fade to the dim grey.
    expect(edge(12)).not.toHaveClass("gv-dim");
    expect(edge(10)).toHaveClass("gv-dim");
    expect(edgePath(10).style.stroke).toBe(DIM);
  });

  it("changes nothing on hover: no node is restyled, no element re-rendered", async () => {
    render(<GraphCanvas subgraph={subgraph} highlightPaths />);
    await screen.findByTestId("rf__node-1");
    const before = subgraph.concepts.map((c) => node(c.id));
    fireEvent.mouseEnter(node(1));
    for (const c of subgraph.concepts) {
      expect(node(c.id)).not.toHaveClass("gv-dim");
      expect(node(c.id)).not.toHaveClass("gv-selected");
    }
    fireEvent.mouseLeave(node(1));
    expect(subgraph.concepts.map((c) => node(c.id))).toEqual(before);
  });

  it("does not dim anything when highlightPaths is off, even with a selection", async () => {
    render(<GraphCanvas subgraph={subgraph} highlightPaths={false} selectedNodeId="4" />);
    await screen.findByTestId("rf__node-1");
    for (const c of subgraph.concepts) expect(node(c.id)).not.toHaveClass("gv-dim");
    expect(edge(10)).not.toHaveClass("gv-dim");
  });

  it("folds a hub past HUB_LINKS links and unfolds it while it is selected", async () => {
    const extra = HUB_LINKS + 5;
    const concepts = [{ id: 1, concept_type: "T", name: "hub" }, ...Array.from({ length: extra }, (_, i) => ({ id: i + 2, concept_type: "T", name: `n${i + 2}` }))];
    const relations = Array.from({ length: extra }, (_, i) => ({ id: i + 1, relation_type: "l", source: 1, target: i + 2 }));
    const sg = { concepts, relations };
    widePane();
    const { rerender } = render(<GraphCanvas subgraph={sg} />);
    const edgeCount = () => document.querySelectorAll(".react-flow__edge").length;
    await waitFor(() => {
      expect(edgeCount()).toBe(HUB_LINKS);
      expect(screen.getByText("hub +5")).toBeInTheDocument();
    });
    // The leaf at the far end keeps its node; only its link is folded.
    expect(node(extra + 1)).toBeInTheDocument();
    expect(screen.queryByTestId(`rf__edge-r${extra}`)).toBeNull();
    rerender(<GraphCanvas subgraph={sg} selectedNodeId="1" />);
    await waitFor(() => {
      expect(edgeCount()).toBe(extra);
      expect(edge(extra)).toHaveClass("gv-focus");
      expect(screen.getByText("hub")).toBeInTheDocument();
    });
    // Selecting a leaf shows its one folded link too, on top of the hub's visible ones.
    rerender(<GraphCanvas subgraph={sg} selectedNodeId={String(extra + 1)} />);
    await waitFor(() => {
      expect(edgeCount()).toBe(HUB_LINKS + 1);
      expect(edge(extra)).toHaveClass("gv-focus");
    });
  });

  it("draws at most EDGE_DRAW_MAX links, the selected node's first", async () => {
    // Two ranks fully connected: 20 × 16 = 320 links, no node past HUB_LINKS.
    const L = 20;
    const R = 16;
    const concepts = Array.from({ length: L + R }, (_, i) => ({ id: i + 1, concept_type: "T", name: `n${i + 1}` }));
    const relations: Subgraph["relations"] = [];
    for (let i = 0; i < L; i++) for (let j = 0; j < R; j++) relations.push({ id: i * R + j + 1, relation_type: "l", source: i + 1, target: L + j + 1 });
    expect(relations.length).toBeGreaterThan(EDGE_DRAW_MAX);
    const sg = { concepts, relations };
    widePane();
    const { rerender } = render(<GraphCanvas subgraph={sg} />);
    const edgeCount = () => document.querySelectorAll(".react-flow__edge").length;
    await waitFor(() => expect(edgeCount()).toBe(EDGE_DRAW_MAX));
    // The last left node's links are beyond the cap until that node is selected.
    expect(screen.queryByTestId(`rf__edge-r${L * R}`)).toBeNull();
    rerender(<GraphCanvas subgraph={sg} selectedNodeId={String(L)} />);
    await waitFor(() => {
      expect(edge(L * R)).toHaveClass("gv-focus");
      expect(edgeCount()).toBe(EDGE_DRAW_MAX);
    });
  });

  it("re-lays the graph out when the direction changes", async () => {
    const { rerender } = render(<GraphCanvas subgraph={subgraph} layoutDir="LR" />);
    await screen.findByTestId("rf__node-1");
    const before = node(1).style.transform;
    rerender(<GraphCanvas subgraph={subgraph} layoutDir="TB" />);
    await waitFor(() => expect(node(1).style.transform).not.toBe(before));
  });

  it("exposes fit / zoomIn / zoomOut / focusNode through the ref", async () => {
    const ref = createRef<GraphCanvasHandle>();
    render(<GraphCanvas ref={ref} subgraph={subgraph} />);
    await screen.findByTestId("rf__node-1");
    expect(ref.current).not.toBeNull();
    expect(() => {
      act(() => {
        ref.current!.fit();
        ref.current!.zoomIn();
        ref.current!.zoomOut();
        ref.current!.focusNode("2");
        ref.current!.focusNode("does-not-exist");
      });
    }).not.toThrow();
  });

  it("falls back to no-op handle methods before the scene mounts", () => {
    const ref = createRef<GraphCanvasHandle>();
    renderPage(<GraphCanvas ref={ref} subgraph={null} />);
    expect(ref.current).not.toBeNull();
    expect(() => {
      ref.current!.fit();
      ref.current!.zoomIn();
      ref.current!.zoomOut();
      ref.current!.focusNode("1");
    }).not.toThrow();
  });
});
