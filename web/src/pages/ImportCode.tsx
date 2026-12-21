// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Importer › Code d'un logiciel: the compiler's cross-references, the
// schema dumps, the sources and the help read from the server's disk as
// one job, followed with a thin bar; the report by step at the end.
// Nothing is uploaded — the corpus can be gigabytes — so the paths are
// the server's, under the roots it was started with.

import { useEffect, useState } from "react";
import Card from "../components/Card";
import PathField from "../components/PathField";
import ThinBar from "../components/ThinBar";
import { t } from "../lib/i18n";
import { codeImportInfo, listJobs, scanCodeImport, startCodeImport, type CodeImportScan, type CodeImportSpec, type Job } from "../api";

const POLL_MS = 1_000;

/** One step's numbers as the job reports them; the extra keys vary by step. */
type StepReport = { step: string } & Record<string, number | string>;

const EXTRA: Record<string, string[]> = { xref: ["bytes", "refused"], df: ["tables"], abl: ["files", "unreadable"], docs: ["files", "attached", "unmatched"] };
const stepLabel = (s: StepReport) =>
  ({ xref: t("Références croisées"), df: `${t("Schéma")} ${s.db ?? ""}`.trim(), abl: t("Sources"), docs: t("Aide") })[s.step] ?? s.step;
const sum = (steps: StepReport[], k: string) => steps.reduce((n, s) => n + (Number(s[k]) || 0), 0);
/** Codes like « ab123 » between parentheses in a page's title; a page without one is keyed by its file name. */
const DEFAULT_KEY = "\\(([a-z]{2}\\d{3}[a-z0-9]*)\\)";
const extraLabel = (k: string) =>
  ({ bytes: t("octets"), refused: t("fichiers refusés"), tables: t("tables"), files: t("fichiers"), unreadable: t("illisibles"), attached: t("rattachés"), unmatched: t("sans fiche") })[k] ?? k;

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function ImportCode() {
  const [roots, setRoots] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [xref, setXref] = useState("");
  const [propath, setPropath] = useState("");
  const [df, setDf] = useState([{ path: "", db: "" }]);
  const [abl, setAbl] = useState("");
  const [docsDir, setDocsDir] = useState("");
  const [docsType, setDocsType] = useState("Screen");
  const [docsKey, setDocsKey] = useState(DEFAULT_KEY);
  const [job, setJob] = useState<Job | null>(null);
  // One folder: the scan fills the four paths; they stay editable under Avancé.
  const [folder, setFolder] = useState("");
  const [scan, setScan] = useState<CodeImportScan | null>(null);
  const [scanning, setScanning] = useState(false);
  const analyse = async () => {
    setError(null);
    setScanning(true);
    try {
      const s = await scanCodeImport(folder.trim());
      setScan(s);
      setXref(s.xref_dir ?? "");
      setPropath(s.xref_roots.join(", "));
      setDf(s.df.length ? s.df.map((d) => ({ ...d })) : [{ path: "", db: "" }]);
      setAbl(s.abl_dir ?? "");
      setDocsDir(s.docs_dir ?? "");
    } catch (e: unknown) {
      setError(msg(e));
    } finally {
      setScanning(false);
    }
  };

  const follow = (id: number) => setJob({ id, status: "running", progress: 0, log: [], message: "" } as unknown as Job);
  useEffect(() => {
    codeImportInfo()
      .then((i) => {
        setRoots(i.roots);
        if (i.running != null) follow(i.running);
      })
      .catch((e: unknown) => setError(msg(e)));
  }, []);
  // The running job is followed every second until it ends.
  const jobId = job?.status === "running" ? job.id : undefined;
  useEffect(() => {
    if (jobId === undefined) return;
    const tick = async () => {
      const jobs = await listJobs().then((r) => r.jobs).catch(() => null);
      const now = jobs?.find((j) => j.id === jobId);
      if (now) setJob(now);
    };
    const timer = window.setInterval(() => void tick(), POLL_MS);
    return () => window.clearInterval(timer);
  }, [jobId]);

  const spec = (): CodeImportSpec => {
    const s: CodeImportSpec = {};
    if (xref.trim()) {
      s.xref_dir = xref.trim();
      s.xref_roots = propath.split(/[,;\n]/).map((r) => r.trim()).filter(Boolean);
    }
    const dumps = df.filter((d) => d.path.trim()).map((d) => ({ path: d.path.trim(), db: d.db.trim() }));
    if (dumps.length) s.df = dumps;
    if (abl.trim()) s.abl_dir = abl.trim();
    if (docsDir.trim()) s.docs = { dir: docsDir.trim(), concept_type: docsType.trim(), key: docsKey.trim() || undefined };
    return s;
  };
  const empty = Object.keys(spec()).length === 0;
  const running = jobId !== undefined;
  const start = async () => {
    setError(null);
    try {
      follow((await startCodeImport(spec())).job);
    } catch (e: unknown) {
      setError(msg(e));
    }
  };
  const setDump = (i: number, patch: Partial<{ path: string; db: string }>) => setDf((x) => x.map((d, j) => (j === i ? { ...d, ...patch } : d)));
  const steps = (job?.result as { steps?: StepReport[] } | undefined)?.steps;
  const docsStep = steps?.find((s) => s.step === "docs");
  const noPageFoundItsSheet = docsStep !== undefined && Number(docsStep.attached) === 0 && Number(docsStep.unmatched) > 0;

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t("Code d'un logiciel")}</h1>
          <p className="page-subtitle">
            {t("Le code lu depuis le disque du serveur, dans l'ordre : références croisées du compilateur, schémas des bases, sources, aide. Le même résultat à chaque import ; rien n'est téléversé.")}
          </p>
        </div>
      </div>

      {error && <div className="error-banner">{error}</div>}
      {roots?.length === 0 && <div className="error-banner">{t("Aucun dossier d'import : démarrez le serveur avec --import-root <dossier>.")}</div>}

      <Card title={t("Quoi importer")} subtitle={roots?.length ? t("Chemins sur le serveur, sous : {roots}", { roots: roots.join(", ") }) : undefined} style={{ marginBottom: 16 }}>
        <div className="field">
          <span>{t("Dossier du logiciel")}</span>
          <div style={{ display: "flex", gap: 8 }}>
            <PathField style={{ flex: 1 }} aria-label={t("Dossier du logiciel")} value={folder} onChange={setFolder} placeholder="/corpus" />
            <button type="button" className="btn-outline" disabled={!folder.trim() || scanning || !roots?.length} onClick={() => void analyse()}>
              {scanning ? t("Analyse…") : t("Analyser")}
            </button>
          </div>
          <p className="field-hint">{t("Collez le chemin du dossier qui contient le code (références croisées, dictionnaires .df, sources, aide) : l'analyse trouve chaque partie et remplit les chemins ci-dessous.")}</p>
        </div>
        {scan && (
          <div className="info-banner" role="status" style={{ marginBottom: 12 }}>
            <div>{t("{x} fichiers de références croisées · {d} dictionnaires (.df) · {a} fichiers source · {h} pages d'aide", { x: scan.xref_files, d: scan.df.length, a: scan.abl_files, h: scan.docs_files })}</div>
            {scan.xref_files > 0 && scan.xref_roots.length === 0 && <div className="muted">{t("Aucune racine de compilation reconnue : les chemins des références croisées ne correspondent à aucun fichier source trouvé.")}</div>}
            {scan.truncated && <div className="muted">{t("Dossier très grand : l'analyse s'est arrêtée avant la fin ; vérifiez les chemins sous Avancé.")}</div>}
            {df.some((d) => d.path) && (
              <div style={{ marginTop: 6 }}>
                {t("Nom de la base pour chaque dictionnaire :")}
                {df.map((d, i) => d.path && (
                  <label key={d.path} style={{ display: "inline-flex", gap: 6, alignItems: "center", marginLeft: 10 }}>
                    <code>{d.path.split(/[\\/]/).pop()}</code>
                    <input style={{ width: "10ch" }} aria-label={t("Base de {file}", { file: d.path.split(/[\\/]/).pop() ?? "" })} value={d.db} onChange={(e) => setDump(i, { db: e.target.value })} />
                  </label>
                ))}
              </div>
            )}
          </div>
        )}
        <details open={!scan}>
          <summary className="muted" style={{ cursor: "pointer", marginBottom: 8 }}>{t("Avancé : les chemins un par un")}</summary>
        <div className="grid grid-2" style={{ gap: 12 }}>
          <label className="field">
            <span>{t("Dossier des références croisées (XREF)")}</span>
            <PathField value={xref} onChange={setXref} placeholder="/corpus/xref" />
          </label>
          <label className="field">
            <span>{t("Racines des sources (PROPATH), séparées par des virgules")}</span>
            <input value={propath} onChange={(e) => setPropath(e.target.value)} placeholder="src, src/lib" />
          </label>
          <div className="field" style={{ gridColumn: "1 / -1" }}>
            <span>{t("Schémas des bases (.df), un par base")}</span>
            {df.map((d, i) => (
              <div key={i} style={{ display: "flex", gap: 8, marginTop: 6 }}>
                <PathField style={{ flex: 2 }} files aria-label={t("Fichier .df")} value={d.path} onChange={(path) => setDump(i, { path })} placeholder="/corpus/appdb.df" />
                <input style={{ flex: 1 }} aria-label={t("Base")} value={d.db} onChange={(e) => setDump(i, { db: e.target.value })} placeholder="appdb" />
                {df.length > 1 && (
                  <button type="button" className="icon-btn icon-btn-danger" aria-label={t("Retirer")} onClick={() => setDf((x) => x.filter((_, j) => j !== i))}>✕</button>
                )}
              </div>
            ))}
            <button type="button" className="btn-ghost-outline" style={{ marginTop: 8 }} onClick={() => setDf((x) => [...x, { path: "", db: "" }])}>
              + {t("Ajouter une base")}
            </button>
          </div>
          <label className="field">
            <span>{t("Dossier des sources (ABL)")}</span>
            <PathField value={abl} onChange={setAbl} placeholder="/corpus/src" />
          </label>
          <label className="field">
            <span>{t("Dossier de l'aide")}</span>
            <PathField value={docsDir} onChange={setDocsDir} placeholder="/corpus/help" />
          </label>
          <label className="field">
            <span>{t("Type de fiche des documents")}</span>
            <input value={docsType} onChange={(e) => setDocsType(e.target.value)} placeholder="Screen" />
          </label>
          <label className="field">
            <span>{t("Clé des documents (regex, premier groupe = nom de la fiche)")}</span>
            <input value={docsKey} onChange={(e) => setDocsKey(e.target.value)} placeholder={DEFAULT_KEY} />
          </label>
        </div>
        </details>
        <button className="btn-primary" disabled={empty || running || !roots?.length} onClick={() => void start()}>
          {running ? t("En cours…") : t("Lancer l'import")}
        </button>
      </Card>

      {job && (
        <Card title={t("Déroulement")}>
          {running && <ThinBar done={job.progress} total={job.total} label={t("Import en cours")} />}
          <p className="muted" style={{ marginTop: 8 }}>
            {job.status === "done" && <span className="badge badge-success">✓ {t("Terminé")}</span>}
            {job.status === "failed" && <span className="badge badge-danger">✕ {t("Échec")}</span>}
            {(job.status === "cancelled" || job.status === "interrupted") && <span className="badge badge-warn">■ {t("Arrêtée")}</span>}
            {running && job.total ? <span className="badge badge-accent">{t("étape {n} / {total}", { n: Math.min(job.progress + 1, job.total), total: job.total })}</span> : null}{" "}
            {job.status === "done" && steps
              ? t("{c} fiches créées, {r} liens, {u} mises à jour, {n} inchangées.", { c: sum(steps, "concepts"), r: sum(steps, "relations"), u: sum(steps, "updated"), n: sum(steps, "unchanged") })
              : job.message}
          </p>
          {noPageFoundItsSheet && (
            <p className="muted">
              ⚠ {t("Aucune page d'aide n'a trouvé sa fiche : la clé n'extrait pas le nom de la fiche du titre ni du nom de fichier, ou les fiches de ce type ne sont pas encore importées.")}
            </p>
          )}
          {job.status !== "done" && job.log?.length > 0 && <pre className="log-tail">{job.log.slice(-6).join("\n")}</pre>}
          {steps && (
            <div className="table-scroll">
              <table className="table">
                <thead>
                  <tr>
                    <th>{t("Étape")}</th><th>{t("Fiches créées")}</th><th>{t("Liens")}</th><th>{t("Mises à jour")}</th><th>{t("Inchangées")}</th><th>{t("Détail")}</th>
                  </tr>
                </thead>
                <tbody>
                  {steps.map((s) => (
                    <tr key={s.step}>
                      <td>{stepLabel(s)}</td><td>{s.concepts}</td><td>{s.relations}</td><td>{s.updated}</td><td>{s.unchanged}</td>
                      <td className="muted">{(EXTRA[s.step] ?? []).map((k) => `${s[k]} ${extraLabel(k)}`).join(" · ")}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
      )}
    </>
  );
}
