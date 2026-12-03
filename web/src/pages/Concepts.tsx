// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

import { useEffect, useMemo, useState, type ReactNode, useRef } from "react";
import { Link, useSearchParams } from "react-router-dom";
import Card from "../components/Card";
import Sparkline from "../components/Sparkline";
// @ts-expect-error JSX module
import { useToast } from "../components/Toast.jsx";
// @ts-expect-error JSX module
import { useConfirm } from "../components/ConfirmDialog.jsx";
import {
  createConcept,
  createRelation,
  deleteConcept,
  deleteConcepts,
  deleteConceptsBy,
  deleteRelation,
  generateOntology,
  getOntology,
  getStats,
  getStatsHistory,
  getSubgraph,
  listConcepts,
  listRelations,
  updateConcept,
  type Concept,
  type ConceptTypeDef,
  type Ontology,
  type Relation,
  type Stats,
  type StatsHistory,
  exportGraphUrl,
} from "../api";
import { getLang, t } from "../lib/i18n";

// ---------------------------------------------------------------------------
// Constants & helpers
// ---------------------------------------------------------------------------

/** Sheets per load; the next load appends when the list scrolls near its end. */
const PAGE_SIZE = 200;

function fmtNum(n: number): string {
  return n.toLocaleString("en-US");
}

// Cap how much of a concept description ever reaches the DOM. Failed text
// extraction can leave multi-megabyte binary blobs (e.g. raw .xlsx/.zip bytes)
// in `description`; rendering one untruncated — as a text node *and* a `title`
// attribute — freezes the browser. CSS clipping doesn't help: the full string
// still lives in the DOM. So we truncate the actual values we render.
export function truncate(s: string, max: number): string {
  return s.length > max ? s.slice(0, max) + "…" : s;
}

function fmtDate(ts?: number | null): string {
  if (!ts) return "—";
  return new Date(ts * 1000).toLocaleDateString(getLang() === "fr" ? "fr-CH" : "en-GB", {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

// `key` is the filter value (the server's status word); `label` is what the user sees.
export function conceptStatus(c: Concept): { key: string; label: string; cls: string } {
  const raw = (c.properties?.status as string | undefined)?.toLowerCase();
  if (raw === "reviewed") return { key: "reviewed", label: t("Vérifiée"), cls: "badge-accent" };
  if (raw === "draft") return { key: "draft", label: t("Brouillon"), cls: "badge-warn" };
  if (raw === "archived") return { key: "archived", label: t("Archivée"), cls: "badge-danger" };
  return { key: "active", label: t("Active"), cls: "badge-success" };
}

export function conceptUpdatedAt(c: Concept): number | null {
  const v = c.properties?.updated_at ?? c.properties?.created_at;
  if (typeof v === "number") return v;
  if (typeof v === "string") {
    const t = Date.parse(v);
    return isNaN(t) ? null : Math.floor(t / 1000);
  }
  return null;
}

export function conceptDomain(c: Concept, types: Record<string, ConceptTypeDef>): string {
  // Walk up the parent chain to find the root concept type, fall back to the
  // direct type if there's no parent.
  const direct = c.concept_type;
  let cur = direct;
  const seen = new Set<string>();
  while (cur && !seen.has(cur)) {
    seen.add(cur);
    const def = types[cur];
    if (!def?.parent) return cur;
    cur = def.parent;
  }
  return direct;
}

export function conceptIconColor(name: string): string {
  // Deterministic pastel based on the name's char codes.
  const palette = ["#2563eb", "#7c3aed", "#16a34a", "#d97706", "#dc2626", "#0ea5e9", "#db2777"];
  let h = 0;
  for (let i = 0; i < name.length; i++) h = (h * 31 + name.charCodeAt(i)) >>> 0;
  return palette[h % palette.length];
}

export function initials(name: string): string {
  return name
    .split(/\s+/)
    .map((w) => w[0])
    .filter(Boolean)
    .slice(0, 2)
    .join("")
    .toUpperCase();
}

// ---------------------------------------------------------------------------
// Inline SVG icons
// ---------------------------------------------------------------------------

const Icon = {
  layers: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M12 2 2 7l10 5 10-5-10-5z" />
      <path d="m2 17 10 5 10-5" />
      <path d="m2 12 10 5 10-5" />
    </svg>
  ),
  group: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
      <circle cx="9" cy="7" r="4" />
      <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
      <path d="M16 3.13a4 4 0 0 1 0 7.75" />
    </svg>
  ),
  share: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="18" cy="5" r="3" />
      <circle cx="6" cy="12" r="3" />
      <circle cx="18" cy="19" r="3" />
      <path d="m8.59 13.51 6.83 3.98" />
      <path d="m15.41 6.51-6.82 3.98" />
    </svg>
  ),
  shield: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />
      <path d="m9 12 2 2 4-4" />
    </svg>
  ),
  search: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="11" cy="11" r="7" />
      <path d="m21 21-4.3-4.3" />
    </svg>
  ),
  plus: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M12 5v14" />
      <path d="M5 12h14" />
    </svg>
  ),
  expand: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M15 3h6v6" />
      <path d="M9 21H3v-6" />
      <path d="M21 3l-7 7" />
      <path d="M3 21l7-7" />
    </svg>
  ),
  edit: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M12 20h9" />
      <path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4z" />
    </svg>
  ),
  upload: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
      <path d="m17 8-5-5-5 5" />
      <path d="M12 3v12" />
    </svg>
  ),
  spark: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="m12 3 1.9 5.8H20l-4.9 3.6L17 18.2 12 14.6 7 18.2l1.9-5.8L4 8.8h6.1z" />
    </svg>
  ),
  pencil: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5z" />
    </svg>
  ),
  check: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="m20 6-11 11-5-5" />
    </svg>
  ),
  chevDown: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="m6 9 6 6 6-6" />
    </svg>
  ),
  chevRight: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="m9 6 6 6-6 6" />
    </svg>
  ),
  dots: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="12" cy="5" r="1.5" />
      <circle cx="12" cy="12" r="1.5" />
      <circle cx="12" cy="19" r="1.5" />
    </svg>
  ),
  download: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
      <path d="m7 10 5 5 5-5" />
      <path d="M12 15V3" />
    </svg>
  ),
  trash: (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M3 6h18" />
      <path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
      <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" />
      <path d="M10 11v6" />
      <path d="M14 11v6" />
    </svg>
  ),
};

// ---------------------------------------------------------------------------
// Stat tile (reused style from Dashboard)
// ---------------------------------------------------------------------------

interface RichStatProps {
  label: string;
  value: number;
  display?: string;
  deltaPct?: number;
  icon: ReactNode;
  tone: "blue" | "violet" | "amber" | "green";
  spark: number[];
  sparkColor: string;
}

function RichStat({ label, value, display, deltaPct, icon, tone, spark, sparkColor }: RichStatProps) {
  const cls = deltaPct == null ? "flat" : deltaPct > 0.05 ? "up" : deltaPct < -0.05 ? "down" : "flat";
  const arrow = cls === "up" ? "↑" : cls === "down" ? "↓" : "•";
  return (
    <div className="card stat-rich">
      <div className={`stat-icon tone-${tone}`}>{icon}</div>
      <div className="stat-body">
        <div className="stat-label">{label}</div>
        <div className="stat-value">{display ?? fmtNum(value)}</div>
        {deltaPct != null && (
          <div className={`stat-delta ${cls}`}>
            <span>{arrow} {Math.abs(deltaPct).toFixed(0)} %</span>
            <span className="muted">{t("vs le mois dernier")}</span>
          </div>
        )}
      </div>
      <div className="stat-spark">
        <Sparkline values={spark.length > 1 ? spark : [0, 0]} stroke={sparkColor} />
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Concept hierarchy tree
// ---------------------------------------------------------------------------

interface TreeNode {
  name: string;
  children: TreeNode[];
}

export function buildHierarchy(types: Record<string, ConceptTypeDef>): TreeNode[] {
  const nodes: Record<string, TreeNode> = {};
  const names = Object.keys(types);
  for (const n of names) nodes[n] = { name: n, children: [] };
  const roots: TreeNode[] = [];
  for (const n of names) {
    const parent = types[n].parent;
    if (parent && nodes[parent]) nodes[parent].children.push(nodes[n]);
    else roots.push(nodes[n]);
  }
  const sortRec = (n: TreeNode) => {
    n.children.sort((a, b) => a.name.localeCompare(b.name));
    n.children.forEach(sortRec);
  };
  roots.sort((a, b) => a.name.localeCompare(b.name));
  roots.forEach(sortRec);
  return roots;
}

function HierarchyNode({ node, depth }: { node: TreeNode; depth: number }) {
  const [open, setOpen] = useState(depth < 2);
  const hasChildren = node.children.length > 0;
  return (
    <div className="tree-node" style={{ paddingLeft: depth * 14 }}>
      <div className="tree-row">
        {hasChildren ? (
          <button
            type="button"
            className="tree-toggle"
            onClick={() => setOpen((v) => !v)}
            aria-label={open ? t("Replier") : t("Déplier")}
          >
            <span className="tree-toggle-icon">{open ? Icon.chevDown : Icon.chevRight}</span>
          </button>
        ) : (
          <span className="tree-toggle tree-toggle-empty" />
        )}
        <span className="tree-bullet" style={{ background: conceptIconColor(node.name) }} />
        <span className="tree-label">{node.name}</span>
      </div>
      {hasChildren && open && (
        <div>
          {node.children.map((c) => (
            <HierarchyNode key={c.name} node={c} depth={depth + 1} />
          ))}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Main page
// ---------------------------------------------------------------------------

export default function Concepts() {
  const confirm = useConfirm();
  const [editingConcept, setEditingConcept] = useState<Concept | null>(null);
  const [stats, setStats] = useState<Stats | null>(null);
  const [history, setHistory] = useState<StatsHistory | null>(null);
  const [ontology, setOntology] = useState<Ontology | null>(null);
  const [coverage, setCoverage] = useState<number | null>(null);

  const [search, setSearch] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [params] = useSearchParams();
  const [typeFilter, setTypeFilter] = useState<string>(params.get("type") ?? "");
  const [statusFilter, setStatusFilter] = useState<string>("");
  const [sort, setSort] = useState<"updated" | "name" | "type">("updated");

  const [concepts, setConcepts] = useState<Concept[]>([]);
  const [total, setTotal] = useState(0);
  // The list accumulates: the first load (no cursor) reports `total`;
  // each later one starts after `nextCursor` and appends.
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const listBox = useRef<HTMLDivElement>(null);
  const sentinel = useRef<HTMLDivElement>(null);
  // Bumped after every mutation so the list effect re-fetches; setting the
  // search to its own value (the previous trick) does not re-run effects.
  const [reloadTick, setReloadTick] = useState(0);
  // Multi-selection for bulk actions (ids across the current page).
  const [checked, setChecked] = useState<Set<number>>(() => new Set());

  const [selected, setSelected] = useState<Concept | null>(null);
  const [recent, setRecent] = useState<Concept[]>([]);
  const [domainCounts, setDomainCounts] = useState<Record<string, number>>({});

  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);

  // ---- Debounce search ----
  useEffect(() => {
    const t = setTimeout(() => setDebouncedSearch(search.trim()), 300);
    return () => clearTimeout(t);
  }, [search]);


  // ---- Load stats/history/ontology + coverage ----
  const refreshSidecar = async () => {
    try {
      const [s, h, o, sg] = await Promise.all([
        getStats(),
        getStatsHistory(),
        getOntology(),
        getSubgraph({ limit: 500, expansion_depth: 1 }),
      ]);
      setStats(s);
      setHistory(h);
      setOntology(o);
      // Coverage = fraction of returned concepts that have at least one relation
      const linked = new Set<number>();
      for (const r of sg.subgraph.relations) {
        linked.add(r.source);
        linked.add(r.target);
      }
      const totalNodes = sg.subgraph.concepts.length;
      if (totalNodes > 0) {
        setCoverage(Math.round((linked.size / totalNodes) * 100));
      } else {
        setCoverage(null);
      }
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  useEffect(() => {
    refreshSidecar();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ---- Recent activity (most-recent ids) ----
  const refreshRecent = async () => {
    try {
      const r = await listConcepts({ limit: 500 });
      const sorted = [...r.concepts].sort((a, b) => b.id - a.id).slice(0, 5);
      setRecent(sorted);
    } catch {
      /* non-fatal */
    }
  };
  useEffect(() => {
    refreshRecent();
  }, []);

  // ---- Domain counts from ontology types ----
  useEffect(() => {
    if (!ontology) return;
    let cancelled = false;
    (async () => {
      const types = Object.keys(ontology.concept_types);
      const counts: Record<string, number> = {};
      // Use the root domain (top-level ancestor) as the grouping bucket.
      const rootOf = (t: string): string => {
        const seen = new Set<string>();
        let cur = t;
        while (cur && !seen.has(cur)) {
          seen.add(cur);
          const p = ontology.concept_types[cur]?.parent;
          if (!p) return cur;
          cur = p;
        }
        return t;
      };
      await Promise.all(
        types.map(async (t) => {
          try {
            const r = await listConcepts({ type: t, limit: 1 });
            const root = rootOf(t);
            counts[root] = (counts[root] ?? 0) + (r.total ?? 0);
          } catch {
            /* ignore */
          }
        }),
      );
      if (!cancelled) setDomainCounts(counts);
    })();
    return () => {
      cancelled = true;
    };
  }, [ontology]);

  // Server supports the type filter and the name search natively. The
  // status filter is client-side (the server has no status field) and so
  // is the order, over everything loaded.
  const arrange = (rows: Concept[]) => {
    if (statusFilter) rows = rows.filter((c) => conceptStatus(c).key === statusFilter);
    if (sort === "name") return [...rows].sort((a, b) => a.name.localeCompare(b.name));
    if (sort === "type") return [...rows].sort((a, b) => a.concept_type.localeCompare(b.concept_type));
    return [...rows].sort((a, b) => (conceptUpdatedAt(b) ?? 0) - (conceptUpdatedAt(a) ?? 0));
  };

  // ---- The first load, again whenever the filters change ----
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const r = await listConcepts({
          type: typeFilter || undefined,
          q: debouncedSearch || undefined,
          limit: PAGE_SIZE,
          cursor: undefined,
        });
        if (cancelled) return;
        const rows = arrange(r.concepts);
        setConcepts(rows);
        if (r.total != null) setTotal(r.total);
        setNextCursor(r.next_cursor);
        listBox.current?.scrollTo?.({ top: 0 });
        setSelected((prev) => prev ?? rows[0] ?? null);
      } catch (e: unknown) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [debouncedSearch, typeFilter, statusFilter, sort, reloadTick]);

  // ---- The next load: appended after what is there ----
  const loadMore = async () => {
    if (!nextCursor || loadingMore) return;
    setLoadingMore(true);
    try {
      const r = await listConcepts({
        type: typeFilter || undefined,
        q: debouncedSearch || undefined,
        limit: PAGE_SIZE,
        cursor: nextCursor,
      });
      setConcepts((prev) => {
        const have = new Set(prev.map((c) => c.id));
        return arrange([...prev, ...r.concepts.filter((c) => !have.has(c.id))]);
      });
      setNextCursor(r.next_cursor);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoadingMore(false);
    }
  };

  // The row under the list asks for more as it scrolls into view.
  useEffect(() => {
    const el = sentinel.current;
    if (!el || !nextCursor) return;
    const io = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) void loadMore();
    }, { root: listBox.current });
    io.observe(el);
    return () => io.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nextCursor, loadingMore, concepts.length]);

  // Drop selections that no longer exist on screen.
  useEffect(() => {
    setChecked((prev) => {
      if (prev.size === 0) return prev;
      const visible = new Set(concepts.map((c) => c.id));
      const next = new Set([...prev].filter((id) => visible.has(id)));
      return next.size === prev.size ? prev : next;
    });
  }, [concepts]);

  // ---- Actions ----
  const openCreate = () => {
    const types = ontology ? Object.keys(ontology.concept_types) : [];
    if (types.length === 0) {
      setError(t("Aucun type de fiche n'est défini pour l'instant. Créez-en un d'abord dans le modèle de données."));
      return;
    }
    setError(null);
    setCreateOpen(true);
  };

  const handleCreateSubmit = async (data: {
    name: string;
    concept_type: string;
    description: string;
  }) => {
    setBusy(true);
    setError(null);
    try {
      // A sheet typed by hand belongs to the person layer (plan K.3).
      await createConcept({ ...data, properties: { origin: "person" } });
      setInfo(t("Fiche « {name} » créée.", { name: data.name }));
      setCreateOpen(false);
      setReloadTick((t) => t + 1);
      await Promise.all([refreshSidecar(), refreshRecent()]);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleEdit = (c: Concept) => {
    setEditingConcept(c);
  };

  const submitEdit = async (data: { name: string; description: string }) => {
    if (!editingConcept) return;
    setBusy(true);
    try {
      const updated = await updateConcept(editingConcept.id, {
        name: data.name,
        description: data.description,
      });
      setInfo(t("Fiche « {name} » mise à jour.", { name: updated.name }));
      setSelected(updated);
      setEditingConcept(null);
      setConcepts((prev) => prev.map((c) => (c.id === updated.id ? updated : c)));
      setReloadTick((t) => t + 1);
      await refreshRecent();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async (c: Concept) => {
    const ok = await confirm({
      title: t("Supprimer la fiche"),
      message: t("Supprimer la fiche « {name} » ? Cette action est irréversible.", { name: c.name }),
      confirmLabel: t("Supprimer"),
      cancelLabel: t("Annuler"),
      danger: true,
    });
    if (!ok) return;
    setBusy(true);
    try {
      await deleteConcept(c.id);
      setInfo(t("Fiche « {name} » supprimée.", { name: c.name }));
      removeFromView([c.id]);
      await Promise.all([refreshSidecar(), refreshRecent()]);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  // Take deleted rows out of the table at once, then re-fetch the page so
  // the counts and the next rows fill in — no manual refresh needed.
  const removeFromView = (ids: number[]) => {
    const gone = new Set(ids);
    setConcepts((prev) => prev.filter((c) => !gone.has(c.id)));
    setTotal((t) => Math.max(0, t - ids.length));
    setSelected((prev) => (prev && gone.has(prev.id) ? null : prev));
    setChecked((prev) => {
      const next = new Set([...prev].filter((id) => !gone.has(id)));
      return next.size === prev.size ? prev : next;
    });
    setReloadTick((t) => t + 1);
  };

  const toggleChecked = (id: number) => {
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const allOnPageChecked = concepts.length > 0 && concepts.every((c) => checked.has(c.id));
  const toggleAllOnPage = () => {
    setChecked((prev) => {
      const next = new Set(prev);
      if (allOnPageChecked) concepts.forEach((c) => next.delete(c.id));
      else concepts.forEach((c) => next.add(c.id));
      return next;
    });
  };

  const handleBulkDelete = async () => {
    const ids = [...checked];
    if (ids.length === 0) return;
    const ok = await confirm({
      title: t("Supprimer les fiches sélectionnées"),
      message: ids.length > 1
        ? t("Supprimer {n} fiches et tous les liens qui y sont attachés ? Cette action est irréversible.", { n: ids.length })
        : t("Supprimer {n} fiche et tous les liens qui y sont attachés ? Cette action est irréversible.", { n: ids.length }),
      confirmLabel: t("Supprimer {n}", { n: ids.length }),
      cancelLabel: t("Annuler"),
      danger: true,
    });
    if (!ok) return;
    setBusy(true);
    setError(null);
    try {
      const r = await deleteConcepts(ids);
      const rel =
        r.relations > 1 ? ` ${t("et {n} liens", { n: r.relations })}`
        : r.relations > 0 ? ` ${t("et {n} lien", { n: r.relations })}`
        : "";
      setInfo(
        r.deleted > 1
          ? t("Supprimé : {n} fiches{rel}.", { n: r.deleted, rel })
          : t("Supprimé : {n} fiche{rel}.", { n: r.deleted, rel }),
      );
      removeFromView(ids);
      await Promise.all([refreshSidecar(), refreshRecent()]);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  // ---- Derived data ----
  const sparkConcepts = useMemo(
    () => (history?.samples ?? []).map((s) => s.concepts),
    [history],
  );
  const sparkRelations = useMemo(
    () => (history?.samples ?? []).map((s) => s.relations),
    [history],
  );
  const sparkTypes = useMemo(
    () => (history?.samples ?? []).map((s) => s.concept_types),
    [history],
  );
  const sparkCoverage = useMemo(() => {
    // Coverage trend: fraction of relations / concepts at each sample.
    return (history?.samples ?? []).map((s) =>
      s.concepts > 0 ? Math.min(100, Math.round((s.relations / s.concepts) * 100)) : 0,
    );
  }, [history]);

  const types = ontology?.concept_types ?? {};
  const typeNames = Object.keys(types).sort();
  const hierarchy = useMemo(() => buildHierarchy(types), [types]);

  const domainList = useMemo(() => {
    const totalDom = Object.values(domainCounts).reduce((a, b) => a + b, 0);
    return Object.entries(domainCounts)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 6)
      .map(([name, count]) => ({
        name,
        count,
        pct: totalDom > 0 ? Math.round((count / totalDom) * 1000) / 10 : 0,
      }));
  }, [domainCounts]);

  // Everything the filters match, when the server can tell: the status
  // filter is client-side, so with it the filter deletion would reach
  // sheets the list does not show.
  const filterDeletable = !statusFilter && (typeFilter !== "" || debouncedSearch !== "") && total > 0;
  const handleDeleteByFilter = async () => {
    const filter = { concept_type: typeFilter || undefined, q: debouncedSearch || undefined };
    setBusy(true);
    setError(null);
    try {
      const count = (await deleteConceptsBy(filter, true)).matched;
      const ok = await confirm({
        title: t("Supprimer toutes les fiches du filtre"),
        message: t("Supprimer les {n} fiches que ce filtre atteint, chargées ou non, et tous leurs liens ? Cette action est irréversible.", { n: count }),
        confirmLabel: t("Supprimer {n}", { n: count }),
        cancelLabel: t("Annuler"),
        danger: true,
      });
      if (!ok) return;
      const r = await deleteConceptsBy(filter);
      setInfo(t("Supprimé : {n} fiches et {m} liens.", { n: r.deleted, m: r.relations }));
      setChecked(new Set());
      setSelected(null);
      setReloadTick((x) => x + 1);
      await Promise.all([refreshSidecar(), refreshRecent()]);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  // ---------------------------------------------------------------------------
  // Render
  // ---------------------------------------------------------------------------

  return (
    <>
      <div className="page-header">
        <div>
          <h2 className="page-title">{t("Fiches")}</h2>
          <p className="page-subtitle">
            {t("Toutes les fiches de vos données : parcourir, filtrer, corriger, ouvrir la page de chacune.")}
          </p>
        </div>
      </div>

      {error && <div className="error-banner">{error}</div>}
      {info && <div className="success-banner">{info}</div>}

      {/* Stat row */}
      <div className="dash-row dash-row-stats">
        <RichStat
          label={t("Fiches au total")}
          value={stats?.concepts ?? 0}
          deltaPct={stats ? stats.deltas.concepts_pct * 100 : undefined}
          icon={Icon.layers}
          tone="blue"
          spark={sparkConcepts}
          sparkColor="#2563eb"
        />
        <RichStat
          label={t("Types de fiches")}
          value={stats?.concept_types ?? 0}
          deltaPct={stats ? stats.deltas.concept_types_pct * 100 : undefined}
          icon={Icon.group}
          tone="violet"
          spark={sparkTypes}
          sparkColor="#7c3aed"
        />
        <RichStat
          label={t("Liens établis")}
          value={stats?.relations ?? 0}
          deltaPct={stats ? stats.deltas.relations_pct * 100 : undefined}
          icon={Icon.share}
          tone="amber"
          spark={sparkRelations}
          sparkColor="#d97706"
        />
        <RichStat
          label={t("Taux de couverture")}
          value={coverage ?? 0}
          display={coverage == null ? "—" : `${coverage}%`}
          icon={Icon.shield}
          tone="green"
          spark={sparkCoverage}
          sparkColor="#16a34a"
        />
      </div>

      {/* Library + Details */}
      <div className="concepts-grid">
        <Card
          title={t("Bibliothèque de fiches")}
          actions={
            <button className="btn-primary" onClick={openCreate} disabled={busy}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.plus}</span>
                {t("Créer une fiche")}
              </span>
            </button>
          }
        >
          <div className="concept-toolbar">
            <div className="search-input">
              <span className="search-icon">{Icon.search}</span>
              <input
                placeholder={t("Rechercher une fiche…")}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />
            </div>
            <select value={typeFilter} onChange={(e) => setTypeFilter(e.target.value)}>
              <option value="">{t("Tous les domaines")}</option>
              {typeNames.map((t) => (
                <option key={t} value={t}>{t}</option>
              ))}
            </select>
            <select value={statusFilter} onChange={(e) => setStatusFilter(e.target.value)}>
              <option value="">{t("Tous les statuts")}</option>
              <option value="active">{t("Active")}</option>
              <option value="reviewed">{t("Vérifiée")}</option>
              <option value="draft">{t("Brouillon")}</option>
              <option value="archived">{t("Archivée")}</option>
            </select>
            <select value={sort} onChange={(e) => setSort(e.target.value as typeof sort)}>
              <option value="updated">{t("Tri : dernière mise à jour")}</option>
              <option value="name">{t("Tri : nom")}</option>
              <option value="type">{t("Tri : type")}</option>
            </select>
          </div>

          {checked.size > 0 && (
            <div className="bulk-bar" role="toolbar" aria-label={t("Actions groupées")}>
              <span>
                <strong>{checked.size}</strong> {checked.size > 1 ? t("sélectionnées") : t("sélectionnée")}
              </span>
              <button className="btn-danger" onClick={handleBulkDelete} disabled={busy}>
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.trash}</span>
                  {t("Supprimer la sélection")}
                </span>
              </button>
              <button className="btn-outline" onClick={() => setChecked(new Set())} disabled={busy}>
                {t("Vider la sélection")}
              </button>
            </div>
          )}
          {filterDeletable && (
            <div className="muted" style={{ margin: "0 0 10px", fontSize: 13 }}>
              <button type="button" className="btn-ghost" style={{ color: "var(--danger)" }} onClick={() => void handleDeleteByFilter()} disabled={busy}>
                {t("Supprimer toutes les fiches du filtre ({n})", { n: fmtNum(total) })}
              </button>
            </div>
          )}

          <div className="table-scroll" ref={listBox} data-testid="sheet-list">
          <table className="table">
            <thead>
              <tr>
                <th className="check-col">
                  <input
                    type="checkbox"
                    aria-label={t("Sélectionner toutes les fiches chargées")}
                    checked={allOnPageChecked}
                    onChange={toggleAllOnPage}
                    disabled={concepts.length === 0}
                  />
                </th>
                <th>{t("Nom")}</th>
                <th>{t("Domaine")}</th>
                <th>{t("Description")}</th>
                <th>{t("Statut")}</th>
                <th>{t("Liens")}</th>
                <th>{t("Dernière mise à jour")}</th>
                <th className="actions">{t("Actions")}</th>
              </tr>
            </thead>
            <tbody>
              {concepts.length === 0 && (
                <tr>
                  <td colSpan={8} className="empty">
                    {!search && !typeFilter && !statusFilter && Object.keys(types).length > 0 ? (
                      <>
                        {t("Aucune fiche pour l'instant. Le modèle est en place ({n} type(s) de fiche : {list}) ; les fiches viendront de vos fichiers.", {
                          n: Object.keys(types).length,
                          list: Object.keys(types).slice(0, 5).join(", ") + (Object.keys(types).length > 5 ? "…" : ""),
                        })}{" "}
                        <Link to="/files">{t("Déposer des fichiers")}</Link> {t("ou")} <Link to="/">{t("essayer l'exemple finance")}</Link>.
                      </>
                    ) : (
                      t("Aucune fiche ne correspond aux filtres actuels.")
                    )}
                  </td>
                </tr>
              )}
              {concepts.map((c) => {
                const st = conceptStatus(c);
                const dom = conceptDomain(c, types);
                const isSel = selected?.id === c.id;
                return (
                  <tr
                    key={c.id}
                    className={[isSel ? "row-active" : "", checked.has(c.id) ? "row-checked" : ""].filter(Boolean).join(" ") || undefined}
                    onClick={() => setSelected(c)}
                    style={{ cursor: "pointer" }}
                  >
                    <td className="check-col" onClick={(e) => e.stopPropagation()}>
                      <input
                        type="checkbox"
                        aria-label={t("Sélectionner la fiche {name}", { name: c.name })}
                        checked={checked.has(c.id)}
                        onChange={() => toggleChecked(c.id)}
                      />
                    </td>
                    <td>
                      <div className="concept-name-cell">
                        <span
                          className="concept-avatar"
                          style={{ background: conceptIconColor(c.name) }}
                        >
                          {initials(c.name)}
                        </span>
                        <span>{c.name}</span>
                      </div>
                    </td>
                    <td>{dom}</td>
                    <td className="def-cell">
                      <div
                        className="def-cell-text muted"
                        title={c.description ? truncate(c.description, 300) : ""}
                      >
                        {c.description ? truncate(c.description, 160) : "—"}
                      </div>
                    </td>
                    <td><span className={`badge ${st.cls}`}>{st.label}</span></td>
                    <td>{fmtNum(Number(c.properties?.linked ?? 0))}</td>
                    <td>{fmtDate(conceptUpdatedAt(c))}</td>
                    <td className="actions">
                      <button
                        className="icon-btn"
                        title={t("Modifier")}
                        onClick={(e) => { e.stopPropagation(); handleEdit(c); }}
                      >
                        <span style={{ width: 16, height: 16, display: "inline-flex" }}>{Icon.pencil}</span>
                      </button>
                      <button
                        className="icon-btn icon-btn-danger"
                        title={t("Supprimer la fiche")}
                        aria-label={t("Supprimer la fiche {name}", { name: c.name })}
                        onClick={(e) => { e.stopPropagation(); handleDelete(c); }}
                      >
                        <span style={{ width: 16, height: 16, display: "inline-flex" }}>{Icon.trash}</span>
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {nextCursor && (
            <div ref={sentinel} className="empty" style={{ textAlign: "center", padding: 8 }}>
              <button type="button" className="btn-ghost" onClick={() => void loadMore()} disabled={loadingMore}>
                {loadingMore ? t("Chargement…") : t("Charger {n} fiches de plus", { n: PAGE_SIZE })}
              </button>
            </div>
          )}
          </div>

          <div className="pagination">
            <span className="muted">
              {t("{loaded} fiches chargées sur {total}", { loaded: fmtNum(concepts.length), total: fmtNum(total) })}
            </span>
          </div>
        </Card>

        <div className="concepts-side">
          <Card title={t("Détail de la fiche")}>
            {selected ? (
              <>
                <ConceptDetails
                  concept={selected}
                  domain={conceptDomain(selected, types)}
                  onEdit={() => handleEdit(selected)}
                  onDelete={() => handleDelete(selected)}
                />
                <RelationsPanel
                  concept={selected}
                  ontology={ontology}
                  allConcepts={concepts}
                />
              </>
            ) : (
              <div className="empty">{t("Sélectionnez une fiche dans la bibliothèque.")}</div>
            )}
          </Card>

          <Card title={t("Hiérarchie des types")}>
            {hierarchy.length === 0 ? (
              <div className="empty">
                {t("Aucun type de fiche pour l'instant.")} <Link to="/builder">{t("Définir le modèle")}</Link>
              </div>
            ) : (
              <div className="concept-tree">
                {hierarchy.map((n) => (
                  <HierarchyNode key={n.name} node={n} depth={0} />
                ))}
              </div>
            )}
          </Card>
        </div>
      </div>

      {/* Activity + Domains + Quick Actions */}
      <div className="dash-row dash-row-three">
        <Card
          title={t("Activité récente")}
          actions={<Link to="/builder" className="btn-ghost-link">{t("Tout voir")}</Link>}
        >
          {recent.length === 0 ? (
            <div className="empty">{t("Aucune activité récente.")}</div>
          ) : (
            <ul className="activity-list">
              {recent.map((c) => (
                <li key={c.id}>
                  <span className="activity-dot" style={{ background: conceptIconColor(c.name) }} />
                  <span className="activity-text">
                    {t("Fiche")} <strong>« {c.name} »</strong> {t("ajoutée")}
                  </span>
                  <span className="activity-time muted">{fmtDate(conceptUpdatedAt(c))}</span>
                </li>
              ))}
            </ul>
          )}
        </Card>

        <Card
          title={t("Principaux domaines")}
          actions={<Link to="/builder" className="btn-ghost-link">{t("Tout voir")}</Link>}
        >
          {domainList.length === 0 ? (
            <div className="empty">{t("Chargement des domaines…")}</div>
          ) : (
            <ul className="domain-list">
              {domainList.map((d) => (
                <li key={d.name}>
                  <span className="domain-name">{d.name}</span>
                  <span className="domain-bar">
                    <span
                      className="domain-bar-fill"
                      style={{ width: `${Math.min(100, d.pct)}%`, background: conceptIconColor(d.name) }}
                    />
                  </span>
                  <span className="domain-pct muted">
                    {d.count} ({d.pct.toFixed(1)}%)
                  </span>
                </li>
              ))}
            </ul>
          )}
        </Card>

        <Card title={t("Actions rapides")}>
          <div className="quick-actions">
            <Link to="/files" className="quick-action qa-blue">
              <span className="qa-icon">{Icon.upload}</span>
              <div>
                <div className="qa-title">{t("Importer des fiches")}</div>
                <div className="qa-sub muted">{t("Depuis des fichiers ou des sources")}</div>
              </div>
            </Link>
            <Link to="/builder" className="quick-action qa-violet">
              <span className="qa-icon">{Icon.spark}</span>
              <div>
                <div className="qa-title">{t("Générer avec l'IA")}</div>
                <div className="qa-sub muted">{t("Générer des fiches automatiquement")}</div>
              </div>
            </Link>
            <button
              type="button"
              className="quick-action qa-amber"
              onClick={() => {
                if (checked.size > 0) void handleBulkDelete();
                else setInfo(t("Cochez les cases de la bibliothèque pour sélectionner des fiches, puis supprimez-les ensemble."));
              }}
            >
              <span className="qa-icon">{Icon.trash}</span>
              <div style={{ textAlign: "left" }}>
                <div className="qa-title">{t("Suppression groupée")}</div>
                <div className="qa-sub muted">
                  {checked.size > 1 ? t("Supprimer {n} fiches", { n: checked.size }) : checked.size > 0 ? t("Supprimer {n} fiche", { n: checked.size }) : t("Sélectionnez des fiches, puis supprimez-les")}
                </div>
              </div>
            </button>
          </div>
        </Card>
      </div>

      {createOpen && (
        <CreateConceptModal
          typeNames={typeNames}
          busy={busy}
          onClose={() => setCreateOpen(false)}
          onSubmit={handleCreateSubmit}
        />
      )}

      {editingConcept && (
        <EditConceptModal
          concept={editingConcept}
          busy={busy}
          onClose={() => setEditingConcept(null)}
          onSubmit={submitEdit}
        />
      )}
    </>
  );
}

// ---------------------------------------------------------------------------
// Create-concept modal — manual form + optional AI generation from a prompt
// ---------------------------------------------------------------------------

interface CreateConceptModalProps {
  typeNames: string[];
  busy: boolean;
  onClose: () => void;
  onSubmit: (data: { name: string; concept_type: string; description: string }) => void;
}

function CreateConceptModal({ typeNames, busy, onClose, onSubmit }: CreateConceptModalProps) {
  const [name, setName] = useState("");
  const [conceptType, setConceptType] = useState(typeNames[0] ?? "");
  const [description, setDescription] = useState("");
  const [aiPrompt, setAiPrompt] = useState("");
  const [aiBusy, setAiBusy] = useState(false);
  const [aiError, setAiError] = useState<string | null>(null);

  const canSubmit = name.trim() && conceptType.trim() && !busy;

  const handleGenerate = async () => {
    if (!aiPrompt.trim()) return;
    setAiBusy(true);
    setAiError(null);
    try {
      const { ontology } = await generateOntology(aiPrompt.trim());
      const firstType = Object.keys(ontology.concept_types)[0];
      const firstDef = firstType ? ontology.concept_types[firstType] : null;
      if (firstType) {
        if (typeNames.includes(firstType)) setConceptType(firstType);
        if (!name) setName(firstType);
        if (firstDef?.description && !description) setDescription(firstDef.description);
      } else {
        setAiError(t("L'IA n'a renvoyé aucune fiche. Essayez une consigne plus précise."));
      }
    } catch (e) {
      setAiError(e instanceof Error ? e.message : String(e));
    } finally {
      setAiBusy(false);
    }
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;
    onSubmit({
      name: name.trim(),
      concept_type: conceptType.trim(),
      description: description.trim(),
    });
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="create-concept-title"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h3 id="create-concept-title">{t("Créer une fiche")}</h3>
          <button className="modal-close" onClick={onClose} aria-label={t("Fermer")}>×</button>
        </div>

        <div className="modal-section">
          <label className="modal-label">{t("Générer avec l'IA à partir d'une consigne")}</label>
          <textarea
            className="modal-input"
            rows={2}
            placeholder={t("p. ex. « Un éditeur de logiciels suisse spécialisé dans la construction »")}
            value={aiPrompt}
            onChange={(e) => setAiPrompt(e.target.value)}
          />
          <div className="modal-ai-row">
            <button
              type="button"
              className="btn-primary"
              disabled={aiBusy || !aiPrompt.trim()}
              onClick={handleGenerate}
            >
              {aiBusy ? t("Génération…") : t("Générer")}
            </button>
            {aiError && <span className="modal-ai-error">{aiError}</span>}
            {!aiError && (
              <span className="muted" style={{ fontSize: 12 }}>
                {t("Le brouillon remplira les champs ci-dessous — vous pourrez les modifier avant d'enregistrer.")}
              </span>
            )}
          </div>
        </div>

        <div className="modal-divider"><span>{t("ou remplir à la main")}</span></div>

        <form onSubmit={handleSubmit} className="modal-form">
          <label className="modal-label">
            {t("Nom de la fiche")}
            <input
              className="modal-input"
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              required
            />
          </label>
          <label className="modal-label">
            {t("Type de fiche")}
            <select
              className="modal-input"
              value={conceptType}
              onChange={(e) => setConceptType(e.target.value)}
              required
            >
              {typeNames.map((t) => (
                <option key={t} value={t}>{t}</option>
              ))}
            </select>
          </label>
          <label className="modal-label">
            {t("Description (facultative)")}
            <textarea
              className="modal-input"
              rows={3}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </label>
          <div className="modal-actions">
            <button type="button" className="btn-ghost" onClick={onClose} disabled={busy}>
              {t("Annuler")}
            </button>
            <button type="submit" className="btn-primary" disabled={!canSubmit}>
              {busy ? t("Création…") : t("Créer")}
            </button>
          </div>
        </form>

        <style>{`
          .modal-backdrop { position: fixed; inset: 0; background: rgba(15,23,42,0.55);
            display: flex; align-items: center; justify-content: center; z-index: 1000; }
          .modal { background: #fff; border-radius: 12px; width: min(560px, 92vw);
            max-height: 92vh; overflow: auto; padding: 20px 22px;
            box-shadow: 0 24px 48px rgba(15,23,42,0.25); }
          .modal-head { display: flex; align-items: center; justify-content: space-between;
            margin-bottom: 14px; }
          .modal-head h3 { margin: 0; font-size: 18px; }
          .modal-close { background: transparent; border: none; font-size: 22px;
            line-height: 1; cursor: pointer; color: #64748b; padding: 4px 8px; }
          .modal-close:hover { color: #0f172a; }
          .modal-section { background: #f8fafc; border: 1px solid #e2e8f0;
            border-radius: 10px; padding: 12px; display: flex; flex-direction: column; gap: 8px; }
          .modal-ai-row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
          .modal-ai-error { color: #dc2626; font-size: 12px; }
          .modal-divider { display: flex; align-items: center; gap: 8px;
            margin: 14px 0 6px; color: #94a3b8; font-size: 12px; text-transform: uppercase;
            letter-spacing: 0.06em; }
          .modal-divider::before, .modal-divider::after { content: ""; flex: 1;
            border-top: 1px solid #e2e8f0; }
          .modal-form { display: flex; flex-direction: column; gap: 12px; }
          .modal-label { display: flex; flex-direction: column; gap: 4px;
            font-size: 13px; color: #334155; font-weight: 500; }
          .modal-input { padding: 8px 10px; border: 1px solid #cbd5e1;
            border-radius: 8px; font: inherit; background: #fff; }
          .modal-input:focus { outline: 2px solid #2563eb33; border-color: #2563eb; }
          .modal-actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 4px; }
        `}</style>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Edit-concept modal — name + description (replaces window.prompt pair)
// ---------------------------------------------------------------------------

interface EditConceptModalProps {
  concept: Concept;
  busy: boolean;
  onClose: () => void;
  onSubmit: (data: { name: string; description: string }) => void;
}

function EditConceptModal({ concept, busy, onClose, onSubmit }: EditConceptModalProps) {
  const [name, setName] = useState(concept.name);
  const [description, setDescription] = useState(concept.description ?? "");

  const canSubmit = name.trim().length > 0 && !busy;

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;
    onSubmit({ name: name.trim(), description: description.trim() });
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="edit-concept-title"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h3 id="edit-concept-title">{t("Modifier la fiche")}</h3>
          <button className="modal-close" onClick={onClose} aria-label={t("Fermer")}>×</button>
        </div>

        <form className="modal-form" onSubmit={handleSubmit}>
          <label className="modal-label">
            {t("Nom")}
            <input
              className="modal-input"
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoFocus
              required
            />
          </label>
          <label className="modal-label">
            {t("Description")}
            <textarea
              className="modal-input"
              rows={4}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </label>
          <div className="modal-actions">
            <button type="button" className="btn-ghost" onClick={onClose} disabled={busy}>
              {t("Annuler")}
            </button>
            <button type="submit" className="btn-primary" disabled={!canSubmit}>
              {busy ? t("Enregistrement…") : t("Enregistrer")}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Details sub-component
// ---------------------------------------------------------------------------

interface DetailsProps {
  concept: Concept;
  domain: string;
  onEdit: () => void;
  onDelete: () => void;
}

function ConceptDetails({ concept, domain, onEdit, onDelete }: DetailsProps) {
  const synonyms = (() => {
    const v = concept.properties?.synonyms;
    if (Array.isArray(v)) return v.map(String);
    if (typeof v === "string") return v.split(",").map((s) => s.trim()).filter(Boolean);
    return [];
  })();
  const owner = (concept.properties?.owner as string | undefined) ?? "—";
  const updated = conceptUpdatedAt(concept);
  // Every property the record carries (imported columns, LLM extraction),
  // minus the ones already rendered above.
  const shownElsewhere = new Set(["synonyms", "owner"]);
  const propEntries = Object.entries(concept.properties ?? {})
    .filter(([k]) => !shownElsewhere.has(k))
    .sort(([a], [b]) => a.localeCompare(b));
  const fmtProp = (v: unknown): string => {
    if (Array.isArray(v)) return v.map(String).join(", ");
    if (v && typeof v === "object") return JSON.stringify(v);
    if (typeof v === "number") return fmtNum(v);
    return String(v);
  };
  return (
    <div className="concept-details">
      <div className="cd-head">
        <span
          className="cd-avatar"
          style={{ background: conceptIconColor(concept.name) }}
        >
          {initials(concept.name)}
        </span>
        <div className="cd-head-text">
          <div className="cd-name-row">
            <h3 className="cd-name">{concept.name}</h3>
            <span className="badge badge-accent">{concept.concept_type}</span>
          </div>
          <p className="cd-desc muted">
            {concept.description ? truncate(concept.description, 2000) : t("Aucune description.")}
          </p>
        </div>
      </div>

      <dl className="cd-grid">
        <dt>URI</dt>
        <dd className="mono">urn:concept:{concept.concept_type.toLowerCase()}:{concept.id}</dd>

        <dt>{t("Synonymes / mots-clés")}</dt>
        <dd>
          {synonyms.length === 0 ? (
            <span className="muted">—</span>
          ) : (
            <span className="tag-row">
              {synonyms.map((s) => <span key={s} className="tag-chip">{s}</span>)}
            </span>
          )}
        </dd>

        <dt>{t("Domaine")}</dt>
        <dd>{domain}</dd>

        <dt>{t("Responsable")}</dt>
        <dd>{owner}</dd>

        <dt>{t("Dernière mise à jour")}</dt>
        <dd>{fmtDate(updated)}</dd>

        <dt>{t("Propriétés ({n})", { n: propEntries.length })}</dt>
        <dd>
          {propEntries.length === 0 ? (
            <span className="muted">—</span>
          ) : (
            <table className="cd-props">
              <tbody>
                {propEntries.map(([k, v]) => (
                  <tr key={k}>
                    <th>{k}</th>
                    <td title={fmtProp(v)}>{fmtProp(v)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </dd>
      </dl>

      <div className="cd-actions">
        <button onClick={onEdit}>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.pencil}</span>
            {t("Modifier la fiche")}
          </span>
        </button>
        <Link to={`/graph?seed=${concept.id}`} className="btn-link-wrap">
          <button>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.share}</span>
              {t("Voir les liens")}
            </span>
          </button>
        </Link>
        <a className="btn btn-outline" href={exportGraphUrl("jsonl")} download style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.download}</span>
          {t("Exporter")}
        </a>
        <button className="btn-danger" onClick={onDelete}>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <span style={{ width: 14, height: 14, display: "inline-flex" }}>{Icon.trash}</span>
            {t("Supprimer")}
          </span>
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Relations panel — inline create / delete edges incident to a concept
// ---------------------------------------------------------------------------

interface RelationsPanelProps {
  concept: Concept;
  ontology: Ontology | null;
  allConcepts: Concept[];
}

function RelationsPanel({ concept, ontology, allConcepts }: RelationsPanelProps) {
  const toast = useToast();
  const confirm = useConfirm();
  const [outgoing, setOutgoing] = useState<Relation[]>([]);
  const [incoming, setIncoming] = useState<Relation[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [relType, setRelType] = useState("");
  const [targetId, setTargetId] = useState<number | "">("");

  const conceptById = useMemo(() => {
    const m = new Map<number, Concept>();
    for (const c of allConcepts) m.set(c.id, c);
    return m;
  }, [allConcepts]);

  // Relation types whose domain matches this concept's type.
  const relTypeOptions = useMemo(() => {
    const types = Object.values(ontology?.relation_types ?? {});
    return types.filter((rt) => rt.domain === concept.concept_type);
  }, [ontology, concept.concept_type]);

  // Targets restricted to the chosen relation type's range.
  const targetOptions = useMemo(() => {
    const rt = relTypeOptions.find((t) => t.name === relType);
    if (!rt) return allConcepts;
    return allConcepts.filter((c) => c.concept_type === rt.range);
  }, [allConcepts, relTypeOptions, relType]);

  async function refresh() {
    setLoading(true);
    setError(null);
    try {
      const [out, inc] = await Promise.all([
        listRelations({ source: concept.id, limit: 200 }),
        listRelations({ target: concept.id, limit: 200 }),
      ]);
      setOutgoing(out.relations);
      setIncoming(inc.relations);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    refresh();
    setAdding(false);
    setRelType("");
    setTargetId("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [concept.id]);

  async function onAdd(e: React.FormEvent) {
    e.preventDefault();
    if (!relType || targetId === "") return;
    try {
      await createRelation({
        relation_type: relType,
        source: concept.id,
        target: Number(targetId),
        properties: { origin: "person" },
      });
      setAdding(false);
      setRelType("");
      setTargetId("");
      await refresh();
    } catch (err) {
      toast.error(t("Ajout impossible : {msg}", { msg: (err as Error).message }));
    }
  }

  async function onDelete(id: number) {
    if (!(await confirm({ title: t("Supprimer le lien"), message: t("Supprimer ce lien ?"), confirmLabel: t("Supprimer"), cancelLabel: t("Annuler"), danger: true }))) return;
    try {
      await deleteRelation(id);
      await refresh();
    } catch (err) {
      toast.error(t("Suppression impossible : {msg}", { msg: (err as Error).message }));
    }
  }

  const renderRow = (r: Relation, otherId: number, direction: "out" | "in") => {
    const other = conceptById.get(otherId);
    return (
      <li key={r.id} className="rel-row">
        <span className="rel-arrow">{direction === "out" ? "→" : "←"}</span>
        <span className="rel-type">{r.relation_type}</span>
        <span className="rel-other">
          {other
            ? `${other.concept_type}: ${other.name}`
            : t("Fiche #{id}", { id: otherId })}
        </span>
        <button
          type="button"
          className="rel-del"
          aria-label={t("Supprimer le lien")}
          onClick={() => onDelete(r.id)}
        >
          ×
        </button>
      </li>
    );
  };

  return (
    <div className="rel-panel">
      <div className="rel-head">
        <strong>{t("Liens")}</strong>
        <button
          type="button"
          className="btn-ghost"
          onClick={() => setAdding((v) => !v)}
          disabled={relTypeOptions.length === 0}
          title={
            relTypeOptions.length === 0
              ? t("Aucun type de lien n'a le type de cette fiche comme domaine.")
              : ""
          }
        >
          {adding ? t("Annuler") : `+ ${t("Ajouter")}`}
        </button>
      </div>

      {adding && (
        <form className="rel-form" onSubmit={onAdd}>
          <select
            value={relType}
            onChange={(e) => {
              setRelType(e.target.value);
              setTargetId("");
            }}
            required
          >
            <option value="" disabled>{t("Type de lien…")}</option>
            {relTypeOptions.map((rt) => (
              <option key={rt.name} value={rt.name}>
                {rt.name} ({rt.domain} → {rt.range})
              </option>
            ))}
          </select>
          <select
            value={targetId === "" ? "" : String(targetId)}
            onChange={(e) =>
              setTargetId(e.target.value === "" ? "" : Number(e.target.value))
            }
            required
          >
            <option value="" disabled>{t("Fiche cible…")}</option>
            {targetOptions
              .filter((c) => c.id !== concept.id)
              .map((c) => (
                <option key={c.id} value={c.id}>
                  {c.concept_type}: {c.name}
                </option>
              ))}
          </select>
          <button type="submit" className="btn-primary">{t("Ajouter")}</button>
        </form>
      )}

      {error && <div className="banner banner-error">{error}</div>}
      {loading ? (
        <div className="muted">{t("Chargement des liens…")}</div>
      ) : outgoing.length === 0 && incoming.length === 0 ? (
        <div className="muted">{t("Aucun lien.")}</div>
      ) : (
        <>
          {outgoing.length > 0 && (
            <>
              <div className="rel-section-title muted">{t("Sortants")}</div>
              <ul className="rel-list">
                {outgoing.map((r) => renderRow(r, r.target, "out"))}
              </ul>
            </>
          )}
          {incoming.length > 0 && (
            <>
              <div className="rel-section-title muted">{t("Entrants")}</div>
              <ul className="rel-list">
                {incoming.map((r) => renderRow(r, r.source, "in"))}
              </ul>
            </>
          )}
        </>
      )}

      <style>{`
        .rel-panel { margin-top: 16px; padding-top: 12px; border-top: 1px solid #e2e8f0;
          display: flex; flex-direction: column; gap: 8px; }
        .rel-head { display: flex; align-items: center; justify-content: space-between; }
        .rel-form { display: flex; flex-direction: column; gap: 6px; padding: 8px;
          background: #f8fafc; border-radius: 8px; }
        .rel-form select { padding: 6px 8px; border: 1px solid #cbd5e1; border-radius: 6px;
          font: inherit; background: #fff; }
        .rel-section-title { font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em;
          margin-top: 4px; }
        .rel-list { list-style: none; margin: 0; padding: 0; display: flex;
          flex-direction: column; gap: 4px; }
        .rel-row { display: flex; align-items: center; gap: 8px; font-size: 13px;
          padding: 4px 6px; border-radius: 6px; }
        .rel-row:hover { background: #f1f5f9; }
        .rel-arrow { color: #64748b; font-weight: 600; }
        .rel-type { color: #2563eb; font-weight: 500; }
        .rel-other { flex: 1; color: #334155; }
        .rel-del { border: none; background: transparent; color: #94a3b8;
          cursor: pointer; font-size: 18px; line-height: 1; padding: 0 4px; }
        .rel-del:hover { color: #dc2626; }
      `}</style>
    </div>
  );
}
