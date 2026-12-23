// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

import { Link } from "react-router-dom";
import { forwardRef, useCallback, useEffect, useImperativeHandle, useMemo, useRef } from "react";
import ReactFlow, {
  Background,
  Controls,
  Edge,
  MarkerType,
  MiniMap,
  Node,
  ReactFlowProvider,
  useEdgesState,
  useNodesState,
  useReactFlow,
} from "reactflow";
import dagre from "dagre";
import "reactflow/dist/style.css";
import type { Subgraph } from "../api";
import { t } from "../lib/i18n";
import { cssVar } from "../lib/theme";

export type LayoutDir = "LR" | "TB" | "RL" | "BT";

export interface GraphCanvasHandle {
  fit: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  focusNode: (id: string) => void;
}

interface Props {
  subgraph: Subgraph | null;
  layoutDir?: LayoutDir;
  showLabels?: boolean;
  highlightPaths?: boolean;
  selectedNodeId?: string | null;
  conceptTypeColors?: Record<string, string>;
  /** Click on a node. The parent decides whether that selects or toggles. */
  onNodeClick?: (id: string) => void;
  /** Click on the empty canvas — used to clear the selection. */
  onPaneClick?: () => void;
  /** Double-click on a node — the parent typically centres on it. */
  onNodeDoubleClick?: (id: string) => void;
}

const NODE_W = 160;
const NODE_H = 40;
/** Past this many links the labels are noise and cost a text box each. */
export const EDGE_LABEL_MAX = 100;
/** Links drawn at most; the server sends the strongest first. */
export const EDGE_DRAW_MAX = 300;
/** A node with more links is a hub: it shows this many until selected. */
export const HUB_LINKS = 20;
const DEFAULT_PALETTE = ["#0A9FAE", "#C83F38", "#3470CC", "#C97C0E", "#8C3DA3", "#4C8C27", "#B8408C", "#B05A1C"];

/** Node styling inputs that do not move nodes around. */
interface NodeMeta {
  id: string;
  name: string;
  type: string;
  stroke: string;
  fill: string;
  /** Links folded away while the node is not selected. */
  hidden: number;
}

export function layoutGraph(nodes: Node[], edges: Edge[], dir: LayoutDir): Node[] {
  const g = new dagre.graphlib.Graph();
  g.setDefaultEdgeLabel(() => ({}));
  g.setGraph({ rankdir: dir, nodesep: 50, ranksep: 90 });
  nodes.forEach((n) => g.setNode(n.id, { width: NODE_W, height: NODE_H }));
  edges.forEach((e) => g.setEdge(e.source, e.target));
  dagre.layout(g);
  return nodes.map((n) => {
    const p = g.node(n.id);
    return { ...n, position: { x: p.x - NODE_W / 2, y: p.y - NODE_H / 2 } };
  });
}

export function softFill(hex: string): string {
  // Lighten by mixing with white at ~85%
  const m = /^#?([a-f\d]{6})$/i.exec(hex);
  if (!m) return "#dbeafe";
  const v = parseInt(m[1]!, 16);
  const r = (v >> 16) & 255;
  const g = (v >> 8) & 255;
  const b = v & 255;
  const mix = (c: number) => Math.round(c + (255 - c) * 0.82);
  return `rgb(${mix(r)}, ${mix(g)}, ${mix(b)})`;
}

function CanvasInner({
  subgraph,
  layoutDir = "LR",
  showLabels = true,
  highlightPaths = false,
  selectedNodeId = null,
  conceptTypeColors,
  onNodeClick,
  onPaneClick,
  onNodeDoubleClick,
  apiRef,
}: Props & { apiRef: React.MutableRefObject<GraphCanvasHandle | null> }) {
  const rf = useReactFlow();

  // 1. Layout and static styling — only when the data, the direction or the
  //    colours change. A selection must never re-run dagre (the canvas would
  //    reshuffle) nor rebuild every node: React Flow re-renders exactly the
  //    objects whose identity changes, so the effects below replace only
  //    those. Hover changes nothing at all: 250 sheets restyled on every
  //    mouse move is what froze the page.
  const { baseNodes, allEdges, metaById, hiddenEdgeIds } = useMemo(() => {
    const metaById = new Map<string, NodeMeta>();
    const hiddenEdgeIds = new Set<string>();
    if (!subgraph) {
      return { baseNodes: [] as Node[], allEdges: [] as Edge[], metaById, hiddenEdgeIds };
    }
    const fallback: Record<string, string> = {};
    let idx = 0;
    const colorOf = (t: string): string => {
      if (conceptTypeColors && conceptTypeColors[t]) return conceptTypeColors[t]!;
      return (fallback[t] ??= DEFAULT_PALETTE[idx++ % DEFAULT_PALETTE.length]!);
    };
    const quiet = cssVar("--border-strong", "#b9c0c9");
    // A hub keeps its first HUB_LINKS links on screen (the server sends the
    // strongest first); the rest are drawn only while the hub is selected.
    const degree = new Map<string, number>();
    const hiddenBy = new Map<string, number>();
    const es: Edge[] = subgraph.relations.map((r) => {
      const source = String(r.source);
      const target = String(r.target);
      const id = `r${r.id}`;
      for (const end of [source, target]) {
        const d = (degree.get(end) ?? 0) + 1;
        degree.set(end, d);
        if (d > HUB_LINKS) {
          hiddenEdgeIds.add(id);
          hiddenBy.set(end, (hiddenBy.get(end) ?? 0) + 1);
        }
      }
      return {
        id,
        source,
        target,
        label: r.relation_type,
        type: "smoothstep",
        className: "gv-edge",
        labelBgStyle: { fill: cssVar("--panel", "#ffffff"), fillOpacity: 0.95 },
        labelBgPadding: [4, 2] as [number, number],
        labelBgBorderRadius: 4,
        markerEnd: { type: MarkerType.ArrowClosed, width: 14, height: 14, color: quiet },
        style: { stroke: quiet, strokeWidth: 1.4 },
      };
    });
    const ns: Node[] = subgraph.concepts.map((c) => {
      const id = String(c.id);
      const stroke = colorOf(c.concept_type);
      const fill = softFill(stroke);
      metaById.set(id, { id, name: c.name, type: c.concept_type, stroke, fill, hidden: hiddenBy.get(id) ?? 0 });
      return {
        id,
        position: { x: 0, y: 0 },
        data: { label: "" },
        className: "gv-node",
        style: {
          background: fill,
          border: `1.5px solid ${stroke}`,
          borderRadius: 999,
          padding: "6px 14px",
          fontSize: 12,
          fontWeight: 600,
          color: stroke,
          width: NODE_W,
          height: NODE_H,
          textAlign: "center" as const,
          cursor: "pointer",
        },
      };
    });
    return { baseNodes: layoutGraph(ns, es, layoutDir), allEdges: es, metaById, hiddenEdgeIds };
  }, [subgraph, layoutDir, conceptTypeColors]);

  // 2. Focus set: the selected node and its neighbours.
  const focusId = selectedNodeId;
  const neighbors = useMemo(() => {
    const set = new Set<string>();
    if (!focusId) return set;
    for (const e of allEdges) {
      if (e.source === focusId) set.add(e.target);
      if (e.target === focusId) set.add(e.source);
    }
    set.add(focusId);
    return set;
  }, [allEdges, focusId]);

  const [nodes, setNodes, onNodesChange] = useNodesState(baseNodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState([]);

  // 3. Selection: a class and a label. Returns the same object when nothing
  //    changes, so React Flow re-renders only the nodes that did.
  const decorate = useCallback(
    (n: Node): Node => {
      const m = metaById.get(n.id);
      if (!m) return n;
      const selected = n.id === focusId;
      const dim = highlightPaths && focusId != null && !neighbors.has(n.id);
      const label = !showLabels ? "" : selected || m.hidden === 0 ? m.name : `${m.name} +${m.hidden}`;
      const className = `gv-node${selected ? " gv-selected" : ""}${dim ? " gv-dim" : ""}`;
      return n.className === className && n.data.label === label ? n : { ...n, className, data: { label } };
    },
    [metaById, focusId, neighbors, highlightPaths, showLabels],
  );

  // New layout: take the computed positions and fit the viewport. `rf` is
  // read through a ref: its identity changes once the viewport initialises,
  // and that must not reset the nodes.
  const rfRef = useRef(rf);
  rfRef.current = rf;
  useEffect(() => {
    setNodes(baseNodes.map(decorate));
    const id = window.setTimeout(() => rfRef.current.fitView({ padding: 0.15, duration: 250 }), 30);
    return () => window.clearTimeout(id);
    // Only the layout is a trigger here; a selection change is applied below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [baseNodes, setNodes]);

  // Selection change only: keep whatever positions the user dragged nodes to.
  useEffect(() => {
    setNodes((prev) => prev.map(decorate));
  }, [decorate, setNodes]);

  // 4. Edges drawn: the selected node's links always, then the rest minus
  //    the folded ones, EDGE_DRAW_MAX at most. Same identity rule.
  useEffect(() => {
    const touching: Edge[] = [];
    const rest: Edge[] = [];
    for (const e of allEdges) {
      if (focusId != null && (e.source === focusId || e.target === focusId)) touching.push(e);
      else if (!hiddenEdgeIds.has(e.id)) rest.push(e);
    }
    const drawn = touching.concat(rest.slice(0, Math.max(0, EDGE_DRAW_MAX - touching.length)));
    const focusSet = new Set(touching.map((e) => e.id));
    const accent = focusId != null ? metaById.get(focusId)?.stroke : undefined;
    const quiet = cssVar("--border-strong", "#b9c0c9");
    const dimmed = cssVar("--border", "#d8dce2");
    const muted = cssVar("--muted", "#5b6470");
    const labels = showLabels && allEdges.length <= EDGE_LABEL_MAX;
    setEdges((prev) => {
      const old = new Map(prev.map((e) => [e.id, e] as const));
      return drawn.map((e) => {
        const focus = focusSet.has(e.id);
        const dim = highlightPaths && focusId != null && !focus;
        const stroke = focus ? (accent ?? quiet) : dim ? dimmed : quiet;
        const label = labels ? e.label : undefined;
        const className = `gv-edge${focus ? " gv-focus" : ""}${dim ? " gv-dim" : ""}`;
        const o = old.get(e.id);
        if (o && o.className === className && o.label === label && o.style?.stroke === stroke) return o;
        return {
          ...e,
          className,
          label,
          labelStyle: { fontSize: 10, fill: focus ? stroke : muted, fontWeight: 600 },
          markerEnd: { type: MarkerType.ArrowClosed, width: 14, height: 14, color: stroke },
          style: { stroke, strokeWidth: focus ? 2.2 : 1.4 },
        };
      });
    });
  }, [allEdges, hiddenEdgeIds, metaById, focusId, highlightPaths, showLabels, setEdges]);

  useImperativeHandle(
    apiRef,
    () => ({
      fit: () => rf.fitView({ padding: 0.15, duration: 250 }),
      zoomIn: () => rf.zoomIn({ duration: 200 }),
      zoomOut: () => rf.zoomOut({ duration: 200 }),
      focusNode: (id: string) => {
        const n = rf.getNode(id);
        if (n) rf.setCenter(n.position.x + NODE_W / 2, n.position.y + NODE_H / 2, { zoom: 1.4, duration: 300 });
      },
    }),
    [apiRef, rf]
  );

  if (!subgraph || subgraph.concepts.length === 0) {
    return (
      <div className="empty">
        {t("Rien à afficher : le graphe est vide.")} <Link to="/files">{t("Déposez des fichiers")}</Link> {t("ou")}{" "}
        <Link to="/builder">{t("définissez le modèle")}</Link> {t("pour le remplir.")}
      </div>
    );
  }

  return (
    <ReactFlow
      nodes={nodes}
      edges={edges}
      onNodesChange={onNodesChange}
      onEdgesChange={onEdgesChange}
      onNodeClick={(_, n) => onNodeClick?.(n.id)}
      onNodeDoubleClick={(_, n) => onNodeDoubleClick?.(n.id)}
      onPaneClick={() => onPaneClick?.()}
      nodesConnectable={false}
      elementsSelectable
      onlyRenderVisibleElements
      fitView
      minZoom={0.1}
      maxZoom={2.5}
      proOptions={{ hideAttribution: true }}
    >
      <Background gap={20} color={cssVar("--border", "#d8dce2")} />
      <Controls showInteractive={false} position="bottom-left" />
      <MiniMap
        pannable
        zoomable
        position="bottom-right"
        nodeColor={(n) => metaById.get(n.id)?.stroke ?? cssVar("--border-strong", "#b9c0c9")}
        nodeStrokeWidth={2}
        maskColor={cssVar("--mask", "rgba(238, 240, 243, 0.7)")}
        style={{ width: 140, height: 90 }}
      />
    </ReactFlow>
  );
}

const GraphCanvas = forwardRef<GraphCanvasHandle, Props>(function GraphCanvas(props, ref) {
  const apiRef = useRef<GraphCanvasHandle | null>(null);
  useImperativeHandle(ref, () => apiRef.current ?? { fit: () => {}, zoomIn: () => {}, zoomOut: () => {}, focusNode: () => {} }, []);
  return (
    <ReactFlowProvider>
      <CanvasInner {...props} apiRef={apiRef} />
    </ReactFlowProvider>
  );
});

export default GraphCanvas;
