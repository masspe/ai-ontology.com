// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Data sources: a database or a file the graph is kept in step with.
// A source (where, how to connect) carries mappings (a table → sheets
// of a type, with links from its foreign keys), previewed before they
// run, run by hand or on a schedule as background jobs, and named
// queries (a trigger and a SELECT with blanks) that answer a question
// live. Administrators. The sources are a rail on the left; the one
// chosen fills the right: its mappings, its queries, its settings.
import { Fragment, useEffect, useRef, useState } from "react";
import Card from "../components/Card";
// @ts-expect-error JSX module
import { useConfirm } from "../components/ConfirmDialog.jsx";
import RowMenu from "../components/RowMenu";
import ThinBar from "../components/ThinBar";
import { NavIcon } from "../layout/nav";
import { useNavigate } from "react-router-dom";
import {
  createMapping,
  createNamedQuery,
  createSource,
  deleteMapping,
  deleteNamedQuery,
  deleteSource,
  listSourceColumns,
  listSourceIndexes,
  listJobs,
  listSources,
  listSourceTables,
  odbcCatalog,
  previewMapping,
  runMapping,
  testSource,
  tryNamedQuery,
  measurePlaces,
  updateMapping,
  updateNamedQuery,
  updateSource,
  uploadSourceFile,
  deleteConceptsBy,
  type DataSource,
  type Job,
  type MappingPatch,
  type MappingSpec,
  type NamedQuery,
  type NamedQueryPatch,
  type SourcePatch,
} from "../api";
import { t } from "../lib/i18n";

const KINDS = ["csv", "sqlserver", "postgres", "mysql", "odbc"] as const;
// The engines reached by host and port, with the port each listens on.
const PORTS: Record<string, number> = { sqlserver: 1433, postgres: 5432, mysql: 3306 };

const list = (s: string) => s.split(",").map((x) => x.trim()).filter(Boolean);

type Catalog = { available: boolean; drivers: string[]; dsns: { name: string; driver: string }[] };

/** Several columns, in order: each one a chip, the next typed with the
 * table's columns suggested; Enter or a comma adds it, Backspace on an
 * empty field takes the last one back. */
function ColumnPicker({ value, onChange, label, required }: { value: string[]; onChange: (v: string[]) => void; label: string; required?: boolean }) {
  const [draft, setDraft] = useState("");
  const add = (raw: string) => {
    const next = raw.split(",").map((x) => x.trim()).filter((x) => x && !value.includes(x));
    if (next.length) onChange([...value, ...next]);
    setDraft("");
  };
  return (
    <div className="column-picker" role="group" aria-label={label}>
      {value.map((c, i) => (
        <span key={c} className="badge">
          {c}
          <button type="button" className="chip-remove" aria-label={t("Retirer {name}", { name: c })} onClick={() => onChange(value.filter((_, j) => j !== i))}>
            ×
          </button>
        </span>
      ))}
      <input
        list="src-columns"
        aria-label={label}
        value={draft}
        required={required && value.length === 0}
        onChange={(e) => (e.target.value.includes(",") ? add(e.target.value) : setDraft(e.target.value))}
        onBlur={() => draft.trim() && add(draft)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && draft.trim()) {
            e.preventDefault();
            add(draft);
          } else if (e.key === "Backspace" && !draft && value.length) {
            onChange(value.slice(0, -1));
          }
        }}
      />
    </div>
  );
}

/** What the last sync of a mapping did, in words: never run, done with
 * its counts, stopped, or failed with the reason and what that leaves. */
const SYNC_POLL_MS = 1_000;

/** The rows a mapping read last time: the scale of its bar until the job knows better. */
function lastRows(m: MappingSpec): number | undefined {
  const r = (m.last_report ?? {}) as { rows?: number };
  return r.rows && r.rows > 0 ? r.rows : undefined;
}

/** A sync in progress: the rows read so far, in the status cell. */
function SyncLive({ job, m }: { job: Job; m: MappingSpec }) {
  const total = job.total ?? lastRows(m);
  return (
    <span>
      <span className="badge badge-accent">{t("En cours")}</span>{" "}
      {total ? t("{n} / {total} lignes lues…", { n: job.progress, total }) : t("{n} lignes lues…", { n: job.progress })}
    </span>
  );
}

/** A thin bar under the row: the share of rows read, or sliding when no
 * total is known (a first sync reads in pages and learns its size at the end). */
function SyncBar({ job, m }: { job: Job; m: MappingSpec }) {
  return (
    <tr className="sync-bar-row">
      <td colSpan={5}>
        <ThinBar done={job.progress} total={job.total ?? lastRows(m)} label={t("Synchronisation en cours")} />
      </td>
    </tr>
  );
}

function SyncStatus({ m }: { m: MappingSpec }) {
  if (!m.last_run_at) return <span className="badge">○ {t("jamais")}</span>;
  const when = m.last_run_at.slice(0, 16).replace("T", " ");
  if (m.last_status === "ok") {
    const r = (m.last_report ?? {}) as { rows?: number; sheets_new?: number; sheets_updated?: number; unchanged?: number; skipped?: number; links?: number; duplicates?: number; mentions?: number };
    return (
      <span>
        <span className="badge badge-success">✓ OK</span> {when}
        <div className="muted">
          {t("{rows} lignes lues : {n} fiches créées, {u} mises à jour, {s} inchangées, {k} liens", {
            rows: r.rows ?? 0,
            n: r.sheets_new ?? 0,
            u: r.sheets_updated ?? 0,
            s: r.unchanged ?? 0,
            k: r.links ?? 0,
          })}
          {r.skipped ? ` · ${t("{n} lignes sans clé ignorées", { n: r.skipped })}` : ""}
          {r.duplicates ? ` · ${t("{n} doublons fusionnés (même clé lue deux fois)", { n: r.duplicates })}` : ""}
          {r.mentions ? ` · ${t("{n} mentions reliées aux fiches nommées dans le texte", { n: r.mentions })}` : ""}
        </div>
      </span>
    );
  }
  if (m.last_status === "cancelled") {
    return (
      <span>
        <span className="badge badge-warn">■ {t("Arrêtée")}</span> {when}
      </span>
    );
  }
  return (
    <span>
      <span className="badge badge-danger">✕ {t("Échec")}</span> {when}
      <div className="error-banner" role="alert" style={{ marginTop: 6 }}>
        {m.last_status.replace(/^failed: /, "")}
      </div>
      <div className="muted">{t("Les lots de 2 000 lignes écrits avant l'échec sont gardés. Corrigez le mapping, puis synchronisez de nouveau : tout est relu.")}</div>
    </span>
  );
}

/** A secret being typed: hidden, shown on the eye. The stored one is never
 * served, so only what is typed can be seen. */
function Secret({ value, onChange, placeholder, label, autoComplete }: { value: string; onChange: (v: string) => void; placeholder?: string; label?: string; autoComplete: string }) {
  const [shown, setShown] = useState(false);
  return (
    <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
      <input type={shown ? "text" : "password"} autoComplete={autoComplete} aria-label={label} value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} />
      <button type="button" className="btn-ghost" aria-label={shown ? t("Masquer") : t("Afficher")} aria-pressed={shown} onClick={() => setShown((s) => !s)} style={{ padding: "6px 8px", flexShrink: 0 }}>
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7S1 12 1 12z" />
          <circle cx="12" cy="12" r="3" />
          {shown && <line x1="3" y1="3" x2="21" y2="21" />}
        </svg>
      </button>
    </div>
  );
}

/** CSV: a path on the server, or a file of this computer sent there. */
function CsvLocation({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pick = (file: File | undefined) => {
    if (!file) return;
    setBusy(true);
    setError(null);
    uploadSourceFile(file)
      .then((r) => onChange(r.path))
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="field" style={{ gridColumn: "1 / -1" }}>
      <label htmlFor="csv-location">{"File path or HTTPS URL"}</label>
      <div style={{ display: "flex", gap: 8 }}>
        <input id="csv-location" value={value} onChange={(e) => onChange(e.target.value)} placeholder="/data/exports/clients.csv" />
        <button type="button" className="btn-outline" disabled={busy} onClick={() => input.current?.click()}>
          {busy ? t("Envoi…") : t("Parcourir…")}
        </button>
        <input
          ref={input}
          type="file"
          accept=".csv,.tsv,.txt,text/csv"
          hidden
          data-testid="csv-file"
          onChange={(e) => pick(e.target.files?.[0])}
        />
      </div>
      {error && <p className="field-error">{error}</p>}
    </div>
  );
}

function SourceForm({ initial, onSave, onCancel }: { initial?: DataSource; onSave: (p: SourcePatch) => Promise<void>; onCancel: () => void }) {
  const [p, setP] = useState<SourcePatch>({
    name: initial?.name ?? "",
    kind: initial?.kind ?? "csv",
    location: initial?.kind === "odbc" ? "" : initial?.location ?? "",
    dsn: initial?.dsn ?? "",
    driver: initial?.driver ?? "",
    host: initial?.host ?? "",
    port: initial?.port ?? 1433,
    database: initial?.database ?? "",
    user: initial?.user ?? "",
    password: "",
    encrypt: initial?.encrypt ?? true,
    trust_cert: initial?.trust_cert ?? false,
    allow_private_hosts: initial?.allow_private_hosts ?? false,
    timeout_secs: initial?.timeout_secs ?? 60,
  });
  const set = <K extends keyof SourcePatch>(k: K, v: SourcePatch[K]) => setP((x) => ({ ...x, [k]: v }));
  const [busy, setBusy] = useState(false);
  const [catalog, setCatalog] = useState<Catalog | null>(null);
  useEffect(() => {
    if (p.kind !== "odbc" || catalog) return;
    odbcCatalog().then(setCatalog, () => setCatalog({ available: false, drivers: [], dsns: [] }));
  }, [p.kind, catalog]);
  const engine = (p.kind ?? "") in PORTS;
  const odbc = p.kind === "odbc";
  return (
    <form
      className="source-form"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        // ODBC: the stored connection string is never served, so a blank
        // field keeps it rather than wiping it.
        void onSave(odbc && !p.location ? { ...p, location: undefined } : p).finally(() => setBusy(false));
      }}
    >
      <div className="grid grid-2" style={{ gap: 12 }}>
        <label className="field">
          <span>{"Source name"}</span>
          <input required value={p.name} onChange={(e) => set("name", e.target.value)} />
        </label>
        <label className="field">
          <span>{t("Type")}</span>
          <select value={p.kind} onChange={(e) => setP((x) => ({ ...x, kind: e.target.value, port: PORTS[e.target.value] ?? 0 }))}>
            {KINDS.map((k) => (
              <option key={k} value={k}>
                {k === "csv" ? t("Fichier CSV (chemin ou URL)") : k === "sqlserver" ? "SQL Server" : k === "postgres" ? "PostgreSQL" : k === "mysql" ? "MySQL / MariaDB" : "ODBC (OpenEdge, …)"}
              </option>
            ))}
          </select>
        </label>
        {p.kind === "csv" && <CsvLocation value={p.location ?? ""} onChange={(v) => set("location", v)} />}
        {/* ODBC: the names and the order of the Windows ODBC administrator's
            driver setup, untranslated, so each field is found at a glance. */}
        {odbc && (
          <>
            <p className="field-hint" style={{ gridColumn: "1 / -1" }}>
              {t("Soit un Data Source Name déjà défini dans l'administrateur ODBC de Windows (sur la machine du serveur), soit un pilote avec l'hôte, le port et la base — comme dans la fenêtre du pilote.")}
            </p>
            <label className="field">
              <span>Data Source Name</span>
              <input list="odbc-dsns" value={p.dsn ?? ""} onChange={(e) => set("dsn", e.target.value)} placeholder={catalog?.dsns[0]?.name ?? ""} />
            </label>
            {!p.dsn && (
              <label className="field">
                <span>Driver</span>
                <input list="odbc-drivers" value={p.driver ?? ""} onChange={(e) => set("driver", e.target.value)} placeholder={catalog?.drivers[0] ?? ""} />
              </label>
            )}
            <datalist id="odbc-dsns">
              {catalog?.dsns.map((d) => (
                <option key={d.name} value={d.name}>
                  {d.driver}
                </option>
              ))}
            </datalist>
            <datalist id="odbc-drivers">
              {catalog?.drivers.map((d) => <option key={d} value={d} />)}
            </datalist>
            {catalog && !catalog.available && (
              <p className="field-hint" style={{ gridColumn: "1 / -1" }}>
                {t("Le serveur ne liste aucun pilote ODBC (version sans ODBC, ou pas de gestionnaire de pilotes) : saisissez le nom.")}
              </p>
            )}
          </>
        )}
        {(engine || (odbc && !p.dsn)) && (
          <>
            <label className="field">
              <span>{odbc ? "Host Name" : "Host"}</span>
              <input value={p.host ?? ""} onChange={(e) => set("host", e.target.value)} />
            </label>
            <label className="field">
              <span>{odbc ? "Port Number" : "Port"}</span>
              <input type="number" value={p.port || ""} onChange={(e) => set("port", Number(e.target.value))} />
            </label>
            <label className="field">
              <span>{odbc ? "Database Name" : "Database"}</span>
              <input value={p.database ?? ""} onChange={(e) => set("database", e.target.value)} />
            </label>
          </>
        )}
        {(engine || odbc) && (
          <>
            <label className="field">
              <span>{odbc ? "User ID" : "User (read-only)"}</span>
              <input value={p.user ?? ""} onChange={(e) => set("user", e.target.value)} />
            </label>
            <div className="field">
              <label htmlFor="src-password">Password</label>
              <Secret autoComplete="new-password" value={p.password ?? ""} onChange={(v) => set("password", v)} placeholder={initial?.password_hint || ""} label="Password" />
            </div>
          </>
        )}
        {odbc && (
          <details className="field" style={{ gridColumn: "1 / -1" }}>
            <summary>Connection string (advanced: replaces the fields above)</summary>
            <Secret autoComplete="off" label="Connection string" value={p.location ?? ""} onChange={(v) => set("location", v)} placeholder={initial?.location || "Driver={…};HOST=…;PORT=…;DB=…;UID=…;PWD=…"} />
          </details>
        )}
        {engine && (
          <>
            <label className="checkbox-row">
              <input type="checkbox" checked={p.encrypt ?? true} onChange={(e) => set("encrypt", e.target.checked)} />
              <span>{"Encrypt (TLS)"}</span>
            </label>
            <label className="checkbox-row">
              <input type="checkbox" checked={p.trust_cert ?? false} onChange={(e) => set("trust_cert", e.target.checked)} />
              <span>{"Trust server certificate"}</span>
            </label>
          </>
        )}
        <label className="checkbox-row">
          <input type="checkbox" checked={p.allow_private_hosts ?? false} onChange={(e) => set("allow_private_hosts", e.target.checked)} />
          <span>Allow private hosts (the server is on the local network)</span>
        </label>
        <label className="field">
          <span>{"Timeout (seconds)"}</span>
          <input type="number" value={p.timeout_secs ?? 60} onChange={(e) => set("timeout_secs", Number(e.target.value))} />
        </label>
      </div>
      <div className="onboarding-actions" style={{ marginTop: 12 }}>
        <button className="btn-primary" type="submit" disabled={busy}>
          {t("Enregistrer")}
        </button>
        <button className="btn-outline" type="button" onClick={onCancel}>
          {t("Annuler")}
        </button>
      </div>
    </form>
  );
}

function MappingForm({ source, initial, onSave, onCancel }: { source: DataSource; initial?: MappingSpec; onSave: (p: MappingPatch) => Promise<void>; onCancel: () => void }) {
  const [p, setP] = useState<MappingPatch>({
    name: initial?.name ?? "",
    from: initial?.from ?? "",
    concept_type: initial?.concept_type ?? "",
    key_column: initial?.key_column ?? "",
    name_column: initial?.name_column ?? "",
    description_column: initial?.description_column ?? "",
    date_column: initial?.date_column ?? "",
    scan_columns: initial?.scan_columns ?? [],
    detail_sql: initial?.detail_sql ?? "",
    property_columns: initial?.property_columns ?? [],
    relations: initial?.relations ?? [],
    watermark_column: initial?.watermark_column ?? "",
    schedule_minutes: initial?.schedule_minutes ?? 0,
  });
  const [tables, setTables] = useState<string[]>([]);
  const [columns, setColumns] = useState<string[]>([]);
  const [indexes, setIndexes] = useState<{ name: string; columns: string[]; unique: boolean }[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    listSourceTables(source.id)
      .then((r) => setTables(r.tables.map((x) => (x.schema ? `${x.schema}.${x.name}` : x.name))))
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }, [source.id]);
  useEffect(() => {
    const from = (p.from ?? "").trim();
    if (!from || from.toLowerCase().startsWith("select")) return;
    listSourceColumns(source.id, from)
      .then((r) => setColumns(r.columns.map((c) => c.name)))
      .catch(() => setColumns([]));
    listSourceIndexes(source.id, from)
      .then((r) => setIndexes(r.indexes))
      .catch(() => setIndexes([]));
  }, [source.id, p.from]);
  const set = <K extends keyof MappingPatch>(k: K, v: MappingPatch[K]) => setP((x) => ({ ...x, [k]: v }));
  const colList = columns.length ? <datalist id="src-columns">{columns.map((c) => <option key={c} value={c} />)}</datalist> : null;
  return (
    <form
      className="mapping-form"
      onSubmit={(e) => {
        e.preventDefault();
        void onSave({ ...p, name_column: p.name_column || null, description_column: p.description_column || null, date_column: p.date_column || null, detail_sql: p.detail_sql || null, watermark_column: p.watermark_column || null });
      }}
    >
      {error && <div className="error-banner">{error}</div>}
      {colList}
      <div className="grid grid-2" style={{ gap: 12 }}>
        <label className="field">
          <span>{"Mapping name"}</span>
          <input required value={p.name ?? ""} onChange={(e) => set("name", e.target.value)} />
        </label>
        <label className="field">
          <span>{"Table or SELECT"}</span>
          <input required list="src-tables" value={p.from ?? ""} onChange={(e) => set("from", e.target.value)} />
          <datalist id="src-tables">{tables.map((x) => <option key={x} value={x} />)}</datalist>
        </label>
        <label className="field">
          <span>{"Sheet type"}</span>
          <input required value={p.concept_type ?? ""} onChange={(e) => set("concept_type", e.target.value)} placeholder="Client" />
        </label>
        <div className="field">
          <span>Key column(s)</span>
          <ColumnPicker label="Key column(s)" required value={list(p.key_column ?? "")} onChange={(v) => set("key_column", v.join(", "))} />
          {indexes.length > 0 && (
            <div className="muted" style={{ marginTop: 6, display: "flex", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
              {t("Index de la table :")}
              {indexes.map((ix) => (
                <button key={ix.name} type="button" className="btn-ghost" style={{ padding: "2px 8px" }} onClick={() => set("key_column", ix.columns.join(", "))} title={ix.unique ? t("Index unique") : t("Index non unique")}>
                  {ix.unique ? "🔑 " : ""}
                  {ix.name}: {ix.columns.join(", ")}
                </button>
              ))}
            </div>
          )}
        </div>
        <label className="field">
          <span>{"Name column (default: the key)"}</span>
          <input list="src-columns" value={p.name_column ?? ""} onChange={(e) => set("name_column", e.target.value)} />
        </label>
        <label className="field">
          <span>{"Description column"}</span>
          <input list="src-columns" value={p.description_column ?? ""} onChange={(e) => set("description_column", e.target.value)} />
        </label>
        <label className="field">
          <span>{"Date column (the most recent first among equal answers)"}</span>
          <input list="src-columns" value={p.date_column ?? ""} onChange={(e) => set("date_column", e.target.value)} />
        </label>
        <div className="field">
          <span>Property columns (empty: all)</span>
          <ColumnPicker label="Property columns (empty: all)" value={p.property_columns ?? []} onChange={(v) => set("property_columns", v)} />
        </div>
        <div className="field">
          <span>Columns read for the links only (a ticket's content, its solution: scanned, never kept)</span>
          <ColumnPicker label="Columns read for the links only" value={p.scan_columns ?? []} onChange={(v) => set("scan_columns", v)} />
        </div>
        <label className="field">
          <span>{"Detail query (a SELECT run live for a cited sheet; {name} and {column} come from the sheet)"}</span>
          <textarea rows={2} value={p.detail_sql ?? ""} onChange={(e) => set("detail_sql", e.target.value)} placeholder="SELECT content, solution FROM tickets WHERE id = {id}" />
        </label>
        <div className="field">
          <label htmlFor="src-watermark">{"Watermark column (incremental sync)"}</label>
          <input id="src-watermark" list="src-columns" value={p.watermark_column ?? ""} onChange={(e) => set("watermark_column", e.target.value)} />
          {p.watermark_column && indexes.length > 0 && !indexes.some((ix) => ix.columns[0]?.toLowerCase() === p.watermark_column!.trim().toLowerCase()) && (
            <p className="field-hint" role="status">{t("Aucun index ne commence par cette colonne : chaque synchronisation parcourra toute la table.")}</p>
          )}
        </div>
        <label className="field">
          <span>{"Schedule (minutes, 0: manual)"}</span>
          <input type="number" min={0} value={p.schedule_minutes ?? 0} onChange={(e) => set("schedule_minutes", Number(e.target.value))} />
        </label>
      </div>
      <p className="field-hint">
        {t("Une ligne par année ou par société ? Faites une fiche par entité (Table or SELECT : « SELECT DISTINCT … ») et une requête nommée pour les valeurs de l'année : le graphe garde ce qui se cherche, la base répond pour le reste.")}
      </p>
      <fieldset style={{ marginTop: 12, border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", padding: 12 }}>
        <legend>{"Links from foreign keys"}</legend>
        {(p.relations ?? []).map((r, i) => (
          <div key={i} className="grid grid-3" style={{ gap: 8, marginBottom: 6 }}>
            <input aria-label={"Column"} list="src-columns" placeholder={"Column"} value={r.column} onChange={(e) => set("relations", (p.relations ?? []).map((x, j) => (j === i ? { ...x, column: e.target.value } : x)))} />
            <input aria-label={"Link type"} placeholder={"Link type"} value={r.relation_type} onChange={(e) => set("relations", (p.relations ?? []).map((x, j) => (j === i ? { ...x, relation_type: e.target.value } : x)))} />
            <span style={{ display: "flex", gap: 6 }}>
              <input aria-label={"Target type"} placeholder={"Target type"} value={r.target_type} onChange={(e) => set("relations", (p.relations ?? []).map((x, j) => (j === i ? { ...x, target_type: e.target.value } : x)))} />
              <button type="button" className="btn-ghost" onClick={() => set("relations", (p.relations ?? []).filter((_, j) => j !== i))}>
                ×
              </button>
            </span>
          </div>
        ))}
        <button type="button" className="btn-ghost" onClick={() => set("relations", [...(p.relations ?? []), { column: "", relation_type: "", target_type: "", create_target: true }])}>
          {"Add link"}
        </button>
      </fieldset>
      <div className="onboarding-actions" style={{ marginTop: 12 }}>
        <button className="btn-primary" type="submit">
          {t("Enregistrer")}
        </button>
        <button className="btn-outline" type="button" onClick={onCancel}>
          {t("Annuler")}
        </button>
      </div>
    </form>
  );
}

function QueryForm({ initial, onSave, onCancel }: { initial?: NamedQuery; onSave: (p: NamedQueryPatch) => Promise<void>; onCancel: () => void }) {
  const [p, setP] = useState<NamedQueryPatch>({
    name: initial?.name ?? "",
    description: initial?.description ?? "",
    trigger: initial?.trigger ?? "",
    sql: initial?.sql ?? "",
    max_rows: initial?.max_rows ?? 20,
    admin_only: initial?.admin_only ?? false,
    enabled: initial?.enabled ?? true,
  });
  const set = <K extends keyof NamedQueryPatch>(k: K, v: NamedQueryPatch[K]) => setP((x) => ({ ...x, [k]: v }));
  return (
    <form
      className="mapping-form"
      onSubmit={(e) => {
        e.preventDefault();
        void onSave(p);
      }}
    >
      <div className="grid grid-2" style={{ gap: 12 }}>
        <label className="field">
          <span>{"Query name"}</span>
          <input required value={p.name ?? ""} onChange={(e) => set("name", e.target.value)} />
        </label>
        <label className="field">
          <span>{"Trigger (regex with named groups)"}</span>
          <input required value={p.trigger ?? ""} onChange={(e) => set("trigger", e.target.value)} placeholder="(?i)ticket\\s*(?:n°|#)?\\s*(?P<id>\\d{1,9})" />
        </label>
        <label className="field" style={{ gridColumn: "1 / -1" }}>
          <span>{"SELECT with {group} blanks"}</span>
          <textarea required rows={3} value={p.sql ?? ""} onChange={(e) => set("sql", e.target.value)} placeholder="SELECT id, title, status FROM tickets WHERE id = {id}" />
        </label>
        <label className="field">
          <span>{t("Description")}</span>
          <input value={p.description ?? ""} onChange={(e) => set("description", e.target.value)} />
        </label>
        <label className="field">
          <span>{"Max rows (200 max)"}</span>
          <input type="number" min={1} max={200} value={p.max_rows ?? 20} onChange={(e) => set("max_rows", Number(e.target.value))} />
        </label>
        <label className="checkbox-row">
          <input type="checkbox" checked={!!p.admin_only} onChange={(e) => set("admin_only", e.target.checked)} />
          <span>{t("Administrateurs seulement")}</span>
        </label>
        <label className="checkbox-row">
          <input type="checkbox" checked={p.enabled !== false} onChange={(e) => set("enabled", e.target.checked)} />
          <span>{t("Activée")}</span>
        </label>
      </div>
      <div className="onboarding-actions" style={{ marginTop: 12 }}>
        <button className="btn-primary" type="submit">
          {t("Enregistrer")}
        </button>
        <button className="btn-outline" type="button" onClick={onCancel}>
          {t("Annuler")}
        </button>
      </div>
    </form>
  );
}

/** Where a source points, in one line. */
function target(s: DataSource): string {
  if (s.kind in PORTS) return `${s.host}:${s.port}/${s.database}`;
  if (s.kind === "odbc" && s.dsn) return `DSN ${s.dsn}`;
  if (s.kind === "odbc" && s.driver) return `${s.driver} · ${s.host}:${s.port}/${s.database}`;
  return s.location;
}

/** The state of a source's syncs: the worst of its mappings' last runs. */
function health(s: DataSource): { tone: "danger" | "success" | "warn" | "none"; last: string | null } {
  let last: string | null = null;
  let tone: "danger" | "success" | "warn" | "none" = "none";
  for (const m of s.mappings) {
    if (m.last_run_at && (!last || m.last_run_at > last)) last = m.last_run_at;
    if (m.last_status.startsWith("failed")) tone = "danger";
    else if (m.last_status === "cancelled" && tone !== "danger") tone = "warn";
    else if (m.last_status === "ok" && tone === "none") tone = "success";
  }
  return { tone, last };
}

type Tab = "mappings" | "queries" | "settings";

export default function Sources() {
  const confirm = useConfirm();
  const navigate = useNavigate();
  const [sources, setSources] = useState<DataSource[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  // What the right pane shows: a source (by id), or the form of a new one
  // (with a kind chosen on the empty state).
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [adding, setAdding] = useState<null | { kind?: string }>(null);
  const [tab, setTab] = useState<Tab>("mappings");
  // The connection test of a source, shown beside its button: running,
  // or the last result.
  const [tests, setTests] = useState<Record<number, "busy" | { ok: true; ms: number } | { ok: false; error: string }>>({});
  // The syncs running, by mapping id: followed every second until the job
  // ends, then the source is reloaded for its last sync.
  const [syncs, setSyncs] = useState<Record<number, Job>>({});
  const syncsRef = useRef(syncs);
  syncsRef.current = syncs;
  const syncing = Object.keys(syncs).length > 0;
  useEffect(() => {
    if (!syncing) return;
    const tick = async () => {
      const jobs = await listJobs().then((r) => r.jobs).catch(() => null);
      if (!jobs) return;
      const next: Record<number, Job> = {};
      let ended = false;
      for (const [mid, j] of Object.entries(syncsRef.current)) {
        const now = jobs.find((x) => x.id === j.id);
        if (now && now.status === "running") next[Number(mid)] = now;
        else ended = true;
      }
      setSyncs(next);
      if (ended) await load();
    };
    const timer = window.setInterval(() => void tick(), SYNC_POLL_MS);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [syncing]);
  const startSync = async (m: MappingSpec) => {
    if (!selected) return;
    try {
      const { job } = await runMapping(selected.id, m.id);
      setError(null);
      setSyncs((x) => ({ ...x, [m.id]: { id: job, status: "running", progress: 0 } as Job }));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  const test = async (s: DataSource) => {
    setTests((x) => ({ ...x, [s.id]: "busy" }));
    try {
      const r = await testSource(s.id);
      setTests((x) => ({ ...x, [s.id]: r.ok ? { ok: true, ms: r.ms ?? 0 } : { ok: false, error: r.error ?? "?" } }));
    } catch (e: unknown) {
      setTests((x) => ({ ...x, [s.id]: { ok: false, error: e instanceof Error ? e.message : String(e) } }));
    }
  };
  const [mappingFor, setMappingFor] = useState<{ source: DataSource; mapping?: MappingSpec } | null>(null);
  const [preview, setPreview] = useState<{ mapping: string; data: Awaited<ReturnType<typeof previewMapping>> } | null>(null);
  const [queryFor, setQueryFor] = useState<{ source: DataSource; query?: NamedQuery } | null>(null);
  const [trying, setTrying] = useState<{ source: number; query: NamedQuery; question: string; result?: Awaited<ReturnType<typeof tryNamedQuery>> } | null>(null);

  const load = async () => {
    try {
      const list = (await listSources()).sources;
      setSources(list);
      setError(null);
      // Keep the selection; the first source when there is none yet.
      setSelectedId((id) => (id !== null && list.some((s) => s.id === id) ? id : (list[0]?.id ?? null)));
    } catch (e: unknown) {
      setSources([]);
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  useEffect(() => {
    void load();
  }, []);

  const run = async (f: () => Promise<unknown>, done?: string): Promise<boolean> => {
    try {
      await f();
      setError(null);
      if (done) setInfo(done);
      await load();
      return true;
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    }
  };

  const select = (id: number) => {
    setSelectedId(id);
    setAdding(null);
  };
  // Whatever was open belongs to the source that was shown: a change of
  // source (chosen, created, or the next one after a deletion) starts clean.
  useEffect(() => {
    setTab("mappings");
    setMappingFor(null);
    setQueryFor(null);
    setPreview(null);
    setTrying(null);
  }, [selectedId]);

  const selected = sources?.find((s) => s.id === selectedId) ?? null;
  const tested = selected ? tests[selected.id] : undefined;

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t("Sources de données")}</h1>
          <p className="page-subtitle">
            {t("Une base ou un fichier dont le graphe est tenu à jour : chaque mapping transforme une table en fiches d'un type, avec des liens depuis ses clés étrangères. Lecture seule.")}
          </p>
        </div>
        {!adding && (
          <button className="btn-primary" onClick={() => setAdding({})}>
            {t("Ajouter une source")}
          </button>
        )}
      </div>
      {error && <div className="error-banner">{error}</div>}
      {info && <div className="success-banner" role="status">{info}</div>}

      <div className="sources-layout">
        <nav className="sources-rail" aria-label={t("Sources")}>
          {sources === null ? (
            <p className="muted">{t("Chargement…")}</p>
          ) : sources.length === 0 ? (
            <p className="muted" style={{ padding: 12 }}>{t("Aucune source pour l'instant.")}</p>
          ) : (
            sources.map((s) => {
              const h = health(s);
              return (
                <button
                  key={s.id}
                  type="button"
                  className={`source-row${s.id === selectedId && !adding ? " source-row-active" : ""}`}
                  aria-current={s.id === selectedId && !adding ? "true" : undefined}
                  onClick={() => select(s.id)}
                >
                  <span className="source-row-head">
                    <strong>{s.name}</strong>
                    <span className="badge">{s.kind}</span>
                  </span>
                  <span className="source-row-target">{target(s)}</span>
                  <span className="source-row-sync muted">
                    <span className={`health-dot health-${h.tone}`} aria-hidden="true" />
                    {h.last ? t("Synchronisée le {when}", { when: h.last.slice(0, 16).replace("T", " ") }) : s.mappings.length > 0 ? t("Jamais synchronisée") : t("Aucun mapping")}
                    {h.tone === "danger" ? ` · ${t("Échec")}` : h.tone === "warn" ? ` · ${t("Arrêtée")}` : ""}
                  </span>
                </button>
              );
            })
          )}
        </nav>

        <section className="sources-detail">
          {adding ? (
            <Card title={t("Nouvelle source")}>
              <SourceForm
                initial={adding.kind ? ({ kind: adding.kind } as DataSource) : undefined}
                onSave={(p) =>
                  run(async () => {
                    const created = await createSource(p);
                    setSelectedId(created.id);
                  }, t("Source enregistrée.")).then((ok) => { if (ok) setAdding(null); })
                }
                onCancel={() => setAdding(null)}
              />
            </Card>
          ) : sources !== null && sources.length === 0 ? (
            <Card title={t("Connectez votre première source")}>
              <p className="muted">{t("Une source se connecte une fois ; ses mappings transforment ensuite ses tables en fiches, et ses requêtes nommées répondent en direct aux questions.")}</p>
              <div className="source-starters">
                <button type="button" className="btn-outline" onClick={() => setAdding({ kind: "csv" })}>
                  {t("Un fichier CSV")}
                </button>
                <button type="button" className="btn-outline" onClick={() => setAdding({ kind: "sqlserver" })}>
                  {t("Une base SQL Server, PostgreSQL ou MySQL")}
                </button>
                <button type="button" className="btn-outline" onClick={() => setAdding({ kind: "odbc" })}>
                  {t("Une base par ODBC (OpenEdge, …)")}
                </button>
              </div>
            </Card>
          ) : selected ? (
            <>
              <header className="source-head">
                <div>
                  <h2 className="source-title">
                    {selected.name} <span className="badge">{selected.kind}</span>
                  </h2>
                  <p className="muted source-target">{target(selected)}</p>
                </div>
                <div className="source-actions">
                  {tested === "busy" ? (
                    <span className="badge" role="status">{t("Test en cours… (jusqu'à {n} s)", { n: selected.timeout_secs })}</span>
                  ) : tested?.ok ? (
                    <span className="badge badge-success" role="status">{t("Connexion réussie ({ms} ms)", { ms: tested.ms })}</span>
                  ) : tested ? (
                    <span className="badge badge-danger" role="status">{t("Échec : {error}", { error: tested.error })}</span>
                  ) : null}
                  <button className="btn-ghost" disabled={tests[selected.id] === "busy"} onClick={() => void test(selected)}>
                    {t("Tester")}
                  </button>
                  <button className="btn-ghost" onClick={() => setTab("settings")}>
                    {t("Modifier")}
                  </button>
                  <button
                    className="btn-danger"
                    onClick={async () => {
                      if (await confirm({ title: t("Supprimer la source ?"), message: selected.name, danger: true })) void run(() => deleteSource(selected.id));
                    }}
                  >
                    {t("Supprimer")}
                  </button>
                </div>
              </header>

              <div className="source-tabs" role="tablist">
                {(
                  [
                    ["mappings", t("Mappings ({n})", { n: selected.mappings.length })],
                    ["queries", t("Requêtes nommées ({n})", { n: (selected.queries ?? []).length })],
                    ["settings", t("Réglages")],
                  ] as [Tab, string][]
                ).map(([k, label]) => (
                  <button key={k} type="button" role="tab" aria-selected={tab === k} className={`source-tab${tab === k ? " source-tab-active" : ""}`} onClick={() => setTab(k)}>
                    {label}
                  </button>
                ))}
              </div>

              {tab === "mappings" && (
                <Card
                  title={t("Mappings")}
                  subtitle={t("Une table (ou un SELECT) devient des fiches d'un type ; une synchronisation les tient à jour.")}
                  actions={
                    <button className="btn-ghost" onClick={() => setMappingFor({ source: selected })}>
                      {t("Ajouter un mapping")}
                    </button>
                  }
                >
                  {mappingFor?.source.id === selected.id && (
                    <MappingForm
                      key={mappingFor.mapping?.id ?? "new"}
                      source={selected}
                      initial={mappingFor.mapping}
                      onSave={(p) =>
                        run(() => (mappingFor.mapping ? updateMapping(selected.id, mappingFor.mapping.id, p) : createMapping(selected.id, p)), t("Mapping enregistré.")).then((ok) => { if (ok) setMappingFor(null); })
                      }
                      onCancel={() => setMappingFor(null)}
                    />
                  )}
                  {selected.mappings.length === 0 ? (
                    <p className="muted">{t("Aucun mapping : ajoutez-en un pour transformer une table en fiches.")}</p>
                  ) : (
                    <table className="table">
                      <thead>
                        <tr>
                          <th>Mapping</th>
                          <th>Table</th>
                          <th>Sheet type</th>
                          <th>{t("Dernière synchronisation")}</th>
                          <th />
                        </tr>
                      </thead>
                      <tbody>
                        {selected.mappings.map((m) => (
                          <Fragment key={m.id}>
                          <tr>
                            <td>
                              <strong>{m.name}</strong>
                              {m.schedule_minutes > 0 && <span className="muted"> · {t("toutes les {n} min", { n: m.schedule_minutes })}</span>}
                            </td>
                            <td>
                              <code>{m.from}</code>
                            </td>
                            <td>{m.concept_type}</td>
                            <td>
                              {syncs[m.id] ? <SyncLive job={syncs[m.id]} m={m} /> : <SyncStatus m={m} />}
                            </td>
                            <td className="actions">
                              <button className="btn-ghost-outline" onClick={() => run(async () => setPreview({ mapping: m.name, data: await previewMapping(selected.id, m.id) }))}>
                                {NavIcon.eye} {t("Aperçu")}
                              </button>
                              <button className="btn-ghost-outline btn-accent" disabled={Boolean(syncs[m.id])} onClick={() => void startSync(m)}>
                                {NavIcon.refresh} {syncs[m.id] ? t("En cours…") : t("Synchroniser")}
                              </button>
                              <RowMenu
                                items={[
                                  { label: t("Voir les fiches"), onClick: () => navigate(`/concepts?type=${encodeURIComponent(m.concept_type)}`) },
                                  { label: t("Modifier"), onClick: () => setMappingFor({ source: selected, mapping: m }) },
                                  // The gauge of this type: a job; the result on the home page.
                                  { label: t("Mesurer le bon endroit"), onClick: () => void run(() => measurePlaces(m.concept_type), t("Mesure lancée : le résultat s'affiche sur l'accueil.")) },
                                  // A schedule set to manual without the form: for a mapping failing while its SELECT is fixed.
                                  ...(m.schedule_minutes > 0
                                    ? [{ label: t("Mettre en pause"), onClick: () => void run(() => updateMapping(selected.id, m.id, { schedule_minutes: 0 }), t("Mapping en pause : synchronisation manuelle.")) }]
                                    : []),
                                  {
                                    label: t("Supprimer les fiches"),
                                    danger: true,
                                    onClick: async () => {
                                      const filter = { concept_type: m.concept_type, source: `${selected.name}/${m.name}` };
                                      const count = (await deleteConceptsBy(filter, true).catch(() => ({ matched: 0 }))).matched;
                                      if (
                                        await confirm({
                                          title: t("Supprimer les fiches de ce mapping ?"),
                                          message: t("{n} fiches de type {type} venues de ce mapping seront supprimées avec leurs liens. Le mapping reste ; une synchronisation les recrée.", { n: count, type: m.concept_type }),
                                          danger: true,
                                        })
                                      )
                                        void run(() => deleteConceptsBy(filter), t("Fiches supprimées."));
                                    },
                                  },
                                  {
                                    label: t("Supprimer"),
                                    danger: true,
                                    onClick: async () => {
                                      if (await confirm({ title: t("Supprimer le mapping ?"), message: m.name, danger: true })) void run(() => deleteMapping(selected.id, m.id));
                                    },
                                  },
                                ]}
                              />
                            </td>
                          </tr>
                          {syncs[m.id] && <SyncBar job={syncs[m.id]} m={m} />}
                          </Fragment>
                        ))}
                      </tbody>
                    </table>
                  )}
                </Card>
              )}

              {tab === "queries" && (
                <Card
                  title={t("Requêtes nommées")}
                  subtitle={t("Une question qui correspond au déclencheur lance le SELECT en direct ; ses lignes rejoignent la réponse.")}
                  actions={
                    <button className="btn-ghost" onClick={() => setQueryFor({ source: selected })}>
                      {t("Ajouter une requête")}
                    </button>
                  }
                >
                  {queryFor?.source.id === selected.id && (
                    <QueryForm
                      key={queryFor.query?.id ?? "new"}
                      initial={queryFor.query}
                      onSave={(p) =>
                        run(() => (queryFor.query ? updateNamedQuery(selected.id, queryFor.query.id, p) : createNamedQuery(selected.id, p)), t("Requête enregistrée.")).then((ok) => { if (ok) setQueryFor(null); })
                      }
                      onCancel={() => setQueryFor(null)}
                    />
                  )}
                  {(selected.queries ?? []).length === 0 ? (
                    <p className="muted">{t("Aucune requête nommée : ajoutez-en une pour répondre en direct depuis cette source.")}</p>
                  ) : (
                    <table className="table">
                      <thead>
                        <tr>
                          <th>{t("Requête nommée")}</th>
                          <th>{t("Déclencheur")}</th>
                          <th>SQL</th>
                          <th />
                        </tr>
                      </thead>
                      <tbody>
                        {selected.queries.map((q) => (
                          <tr key={q.id} className={q.enabled ? "" : "muted"}>
                            <td>
                              <strong>{q.name}</strong>
                              {q.admin_only && <span className="badge"> {t("admin")}</span>}
                              {!q.enabled && <span className="muted"> · {t("désactivée")}</span>}
                            </td>
                            <td>
                              <code>{q.trigger}</code>
                            </td>
                            <td>
                              <code>{q.sql}</code>
                            </td>
                            <td className="actions">
                              <button className="btn-ghost-outline" onClick={() => setTrying({ source: selected.id, query: q, question: "" })}>
                                {t("Essayer")}
                              </button>
                              <button className="btn-ghost-outline" onClick={() => setQueryFor({ source: selected, query: q })}>
                                {t("Modifier")}
                              </button>
                              <RowMenu
                                items={[
                                  {
                                    label: t("Supprimer"),
                                    danger: true,
                                    onClick: async () => {
                                      if (await confirm({ title: t("Supprimer la requête ?"), message: q.name, danger: true })) void run(() => deleteNamedQuery(selected.id, q.id));
                                    },
                                  },
                                ]}
                              />
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </Card>
              )}

              {tab === "settings" && (
                <Card title={t("Réglages")}>
                  <SourceForm
                    key={selected.id}
                    initial={selected}
                    onSave={(p) =>
                      run(() => updateSource(selected.id, p), t("Source enregistrée.")).then((ok) => {
                        if (!ok) return;
                        // The last test spoke of the settings before this save.
                        setTests((x) => ({ ...x, [selected.id]: undefined as unknown as "busy" }));
                        setTab("mappings");
                      })
                    }
                    onCancel={() => setTab("mappings")}
                  />
                </Card>
              )}
            </>
          ) : null}

          {trying && (
            <Card title={t("Essayer : {name}", { name: trying.query.name })} actions={<button className="icon-btn icon-btn-danger" onClick={() => setTrying(null)} aria-label={t("Fermer")} title={t("Fermer")}>✕</button>}>
              <form
                style={{ display: "flex", gap: 8 }}
                onSubmit={(e) => {
                  e.preventDefault();
                  void run(async () => {
                    const result = await tryNamedQuery(trying.source, trying.query.id, trying.question);
                    setTrying((x) => (x ? { ...x, result } : x));
                  });
                }}
              >
                <input aria-label={t("Question")} style={{ flex: 1 }} value={trying.question} onChange={(e) => setTrying({ ...trying, question: e.target.value, result: undefined })} placeholder={t("Une question comme un utilisateur la poserait")} />
                <button className="btn-primary" type="submit">
                  {t("Essayer")}
                </button>
              </form>
              {trying.result && !trying.result.matched && <p className="muted">{t("Le déclencheur ne correspond pas à cette question.")}</p>}
              {trying.result?.matched && (
                <>
                  <p>
                    <code>{trying.result.sql}</code>
                  </p>
                  <pre className="code-block">{trying.result.context}</pre>
                </>
              )}
            </Card>
          )}

          {preview && (
            <Card title={t("Aperçu : {name}", { name: preview.mapping })} actions={<button className="icon-btn icon-btn-danger" onClick={() => setPreview(null)} aria-label={t("Fermer")} title={t("Fermer")}>✕</button>}>
              <p className="muted">
                {t("{sheets} fiche(s), {links} lien(s), {skipped} ligne(s) sans clé, sur les 50 premières lignes.", {
                  sheets: preview.data.sheets.length,
                  links: preview.data.links,
                  skipped: preview.data.skipped,
                })}
              </p>
              {/* A wide table scrolls inside its box, not the page. */}
              <div className="table-scroll preview-table">
                <table className="table">
                  <thead>
                    <tr>
                      {preview.data.columns.map((c) => (
                        <th key={c.name}>{c.name}</th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {preview.data.rows.map((r, i) => (
                      <tr key={i}>
                        {r.map((v, j) => (
                          <td key={j}>{v === null ? "" : String(v)}</td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </Card>
          )}
        </section>
      </div>
    </>
  );
}
