// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// LLM-assisted ingest wizard.
//
// Flow:
//   1. Upload — pick a document + language hint.
//   2. Analyze — start `/ingest/analyze?job=true`, follow the job (one
//      piece of the document per model call: progress, a stop, a time
//      estimate) and take the proposal from its result.
//   3. Review — walk every item (types → concepts → relations → rules
//      → actions), edit fields inline, pick a per-item decision.
//   4. Apply — POST proposal + decisions to `/ingest/apply`, render the
//      outcome report.
//
// The proposal is held entirely in client state — the server is
// stateless between analyze and apply. To survive a tab reload while
// reviewing, every change is mirrored to `sessionStorage` under
// `ingest.draft`; while reading, the job id is kept under `ingest.job`.

import { t } from "../lib/i18n";
import { useEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import Card from "../components/Card";
import ThinBar from "../components/ThinBar";
// @ts-expect-error JSX module
import { useToast } from "../components/Toast.jsx";
import { cancelJob, getJob, type Job } from "../api";
import { applyIngest, startAnalyze } from "../lib/ingestApi";
import { prepareForIngest, terminateOcrWorker } from "../lib/extractText";import type {
  ApplyDecision,
  ApplyReport,
  DecisionAction,
  OntologyProposal,
} from "../lib/proposalTypes";
import { iterRefs } from "../lib/proposalTypes";
import {
  ApplyReportView,
  ReviewPanel,
  defaultDecisionFor,
} from "../components/IngestReview";

type Step = "upload" | "analyzing" | "review" | "applying" | "done" | "error";

const STORAGE_KEY = "ingest.draft.v1";
const JOB_KEY = "ingest.job.v1";
const POLL_MS = 1000;

function loadJob(): number | null {
  try {
    const raw = window.sessionStorage.getItem(JOB_KEY);
    return raw ? Number(raw) : null;
  } catch {
    return null;
  }
}

function saveJob(id: number | null): void {
  try {
    if (id === null) window.sessionStorage.removeItem(JOB_KEY);
    else window.sessionStorage.setItem(JOB_KEY, String(id));
  } catch {
    /* ignore */
  }
}

/** Seconds left at the pace of the pieces read so far; null before the first. */
export function remainingSeconds(startedAt: number, now: number, done: number, total: number): number | null {
  if (done < 1 || total <= done) return null;
  return Math.round(((now - startedAt) / done) * (total - done) / 1000);
}

/** The server's last log line, in the user's words. */
function foundSoFar(job: Job): string | null {
  const last = job.log[job.log.length - 1];
  if (!last) return null;
  const m = /(\d+) sheets, (\d+) links/.exec(last);
  return m ? t("{n} fiches, {m} liens trouvés jusqu'ici", { n: Number(m[1]), m: Number(m[2]) }) : last;
}

interface DraftState {
  proposal: OntologyProposal;
  decisions: Record<string, DecisionAction>;
}

function loadDraft(): DraftState | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.sessionStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    return JSON.parse(raw) as DraftState;
  } catch {
    return null;
  }
}

function saveDraft(state: DraftState): void {
  try {
    window.sessionStorage.setItem(STORAGE_KEY, JSON.stringify(state));
  } catch {
    /* quota — ignore */
  }
}

function clearDraft(): void {
  try {
    window.sessionStorage.removeItem(STORAGE_KEY);
  } catch {
    /* ignore */
  }
}

// ---------- main page ----------

export default function IngestWizard() {
  const toast = useToast();
  const [step, setStep] = useState<Step>("upload");
  const [file, setFile] = useState<File | null>(null);
  const [languageHint, setLanguageHint] = useState("");
  const [proposal, setProposal] = useState<OntologyProposal | null>(null);
  const [decisions, setDecisions] = useState<Record<string, DecisionAction>>({});
  const [error, setError] = useState<string | null>(null);
  const [report, setReport] = useState<ApplyReport | null>(null);
  const [job, setJob] = useState<Job | null>(null);
  const startedAt = useRef(0);
  const fileInput = useRef<HTMLInputElement | null>(null);

  // Restore an in-flight review, or a reading still running, on tab reload.
  useEffect(() => {
    const draft = loadDraft();
    if (draft && draft.proposal) {
      setProposal(draft.proposal);
      setDecisions(draft.decisions);
      setStep("review");
      return;
    }
    const pending = loadJob();
    if (pending !== null) {
      setStep("analyzing");
      startedAt.current = Date.now();
      void readJob(pending);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A document dropped on the Files page arrives here and is analysed at
  // once: the review is proposed, not requested.
  const nav = useNavigate();
  const handed = (useLocation().state as { file?: File } | null)?.file;
  const consumed = useRef(false);
  useEffect(() => {
    if (!handed || consumed.current) return;
    consumed.current = true;
    // Consumed: Back or a reload must not analyse it a second time.
    nav(".", { replace: true, state: null });
    if (loadDraft()) {
      toast.info(t("Relecture en cours : terminez-la ou annulez-la avant d'importer {name}", { name: handed.name }));
      return;
    }
    setFile(handed);
    void onAnalyze(handed);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [handed]);

  // Release tesseract.js worker on unmount.
  useEffect(() => () => void terminateOcrWorker(), []);

  // Persist edits while reviewing.
  useEffect(() => {
    if (step === "review" && proposal) {
      saveDraft({ proposal, decisions });
    }
  }, [proposal, decisions, step]);

  /** Follow the reading job to its end, then open the review on its result. */
  async function readJob(id: number) {
    try {
      let j: Job;
      for (;;) {
        j = await getJob(id);
        setJob(j);
        if (j.status !== "running") break;
        await new Promise((r) => setTimeout(r, POLL_MS));
      }
      saveJob(null);
      if (j.status === "cancelled") {
        reset();
        return;
      }
      if (j.status !== "done") throw new Error(j.message || t("Lecture interrompue"));
      const p = j.result as OntologyProposal;
      // Seed per-item decisions from conflict heuristics.
      const seed: Record<string, DecisionAction> = {};
      for (const c of p.concept_types) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      for (const c of p.relation_types) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      for (const c of p.concepts) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      for (const c of p.relations) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      for (const c of p.rules) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      for (const c of p.actions) seed[c.client_ref] = defaultDecisionFor(c.conflict);
      setProposal(p);
      setDecisions(seed);
      setStep("review");
    } catch (e: unknown) {
      saveJob(null);
      setError(e instanceof Error ? e.message : String(e));
      setStep("error");
    }
  }

  async function onAnalyze(picked: File | null = file) {
    if (!picked) {
      toast.info(t("Choisissez d'abord un document"));
      return;
    }
    setStep("analyzing");
    setError(null);
    setJob(null);
    let id: number;
    try {
      const prepared = await prepareForIngest(picked, {
        onProgress: (p) => {
          setError(null);
          toast.info(p.status);
        },
      });
      // The provider and model are the ones of Réglages: one place to set them.
      id = (await startAnalyze({ file: prepared, languageHint: languageHint.trim() || undefined })).job;
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
      setStep("error");
      return;
    }
    saveJob(id);
    startedAt.current = Date.now();
    await readJob(id);
  }

  async function onApply() {
    if (!proposal) return;
    setStep("applying");
    try {
      const list: ApplyDecision[] = iterRefs(proposal).map((ref) => ({
        client_ref: ref,
        action: decisions[ref] ?? "skip",
      }));
      const rep = await applyIngest({ proposal, decisions: list, defaultAction: "skip" });
      setReport(rep);
      clearDraft();
      setStep("done");
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
      setStep("error");
    }
  }

  function reset() {
    clearDraft();
    saveJob(null);
    setJob(null);
    setFile(null);
    setProposal(null);
    setDecisions({});
    setReport(null);
    setError(null);
    setStep("upload");
    if (fileInput.current) fileInput.current.value = "";
  }

  return (
    <div style={{ display: "grid", gap: 16, maxWidth: 1100 }}>
      <h1 style={{ margin: 0 }}>{t("Importer un document")}</h1>
      <p style={{ color: "#475569", margin: 0 }}>
        {t("Un document en texte libre (PDF, Word, texte) n'a pas de colonnes : le modèle de langage configuré le lit et propose des fiches, des liens et des règles, que vous vérifiez avant qu'ils n'entrent dans vos données. Vous n'avez pas à choisir ce chemin : un document déposé dans Fichiers arrive ici de lui-même ; un fichier structuré (Excel, CSV, JSONL) se charge directement, chaque ligne devenant une fiche.")}
      </p>

      {step === "upload" && (
        <UploadStep
          file={file}
          onFile={setFile}
          fileInput={fileInput}
          languageHint={languageHint}
          onLanguageHint={setLanguageHint}
          onAnalyze={() => void onAnalyze()}
        />
      )}

      {step === "analyzing" && (
        <Card>
          <p>{file ? t("Lecture du document {name}…", { name: file.name }) : t("Lecture du document…")}</p>
          {job && job.total ? (
            <>
              <ThinBar done={job.progress} total={job.total} label={t("Lecture : pièce {done} / {total}", { done: job.progress, total: job.total })} />
              <p className="muted" data-testid="ingest-progress">
                {t("Lecture : pièce {done} / {total}", { done: job.progress, total: job.total })}
                {(() => {
                  const s = remainingSeconds(startedAt.current, Date.now(), job.progress, job.total);
                  if (s === null || s < 1) return null;
                  return ` · ${s >= 90 ? t("environ {n} min restantes", { n: Math.round(s / 60) }) : t("environ {n} s restantes", { n: s })}`;
                })()}
                {foundSoFar(job) ? ` · ${foundSoFar(job)}` : ""}
              </p>
            </>
          ) : (
            <p className="muted">{t("Première pièce du document en lecture…")}</p>
          )}
          {job && (
            <button onClick={() => void cancelJob(job.id)} style={{ marginTop: 8 }}>
              {t("Arrêter")}
            </button>
          )}
        </Card>
      )}

      {step === "review" && proposal && (
        <p className="ingest-summary" data-testid="ingest-summary">
          {summary(proposal)} {t("Vérifiez, corrigez si besoin, puis ajoutez.")}
        </p>
      )}
      {step === "review" && proposal && (
        <ReviewPanel
          proposal={proposal}
          decisions={decisions}
          onDecision={(ref, action) =>
            setDecisions((d) => ({ ...d, [ref]: action }))
          }
          onEditConcept={(ref, patch) =>
            setProposal((p) =>
              p
                ? {
                    ...p,
                    concepts: p.concepts.map((c) =>
                      c.client_ref === ref ? { ...c, ...patch } : c,
                    ),
                  }
                : p,
            )
          }
          onEditRelation={(ref, patch) =>
            setProposal((p) =>
              p
                ? {
                    ...p,
                    relations: p.relations.map((r) =>
                      r.client_ref === ref ? { ...r, ...patch } : r,
                    ),
                  }
                : p,
            )
          }
          onBulkDecision={(action) => {
            const next: Record<string, DecisionAction> = {};
            for (const ref of iterRefs(proposal)) next[ref] = action;
            setDecisions(next);
          }}
          onApply={onApply}
          onCancel={reset}
        />
      )}

      {step === "applying" && (
        <Card>
          <p>{t("Ajout des éléments acceptés à vos données…")}</p>
        </Card>
      )}

      {step === "done" && report && (
        <ApplyReportView report={report} onReset={reset} />
      )}

      {step === "error" && (
        <Card>
          <h2 style={{ marginTop: 0, color: "#b91c1c" }}>{t("Un problème est survenu")}</h2>
          <pre style={{ whiteSpace: "pre-wrap", color: "#475569" }}>{error}</pre>
          <button onClick={reset} style={{ marginTop: 8 }}>
            {t("Recommencer")}
          </button>
        </Card>
      )}
    </div>
  );
}

/** « 12 personnes, 4 organisations et 9 liens trouvés dans contrat.pdf. » */
export function summary(p: OntologyProposal): string {
  const byType = new Map<string, number>();
  for (const c of p.concepts) byType.set(c.concept_type, (byType.get(c.concept_type) ?? 0) + 1);
  const parts = [...byType.entries()].sort((a, b) => b[1] - a[1]).map(([type, n]) => `${n} ${type}`);
  const found = parts.length === 0 ? t("aucune fiche") : parts.join(", ");
  const n = p.relations.length;
  return p.source?.name
    ? t("{found} et {n} lien(s) trouvés dans {name}.", { found, n, name: p.source.name })
    : t("{found} et {n} lien(s) trouvés.", { found, n });
}

// ---------- Upload step ----------

function UploadStep(props: {
  file: File | null;
  onFile: (f: File | null) => void;
  fileInput: React.RefObject<HTMLInputElement>;
  languageHint: string;
  onLanguageHint: (v: string) => void;
  onAnalyze: () => void;
}) {
  return (
    <Card>
      <div style={{ display: "grid", gap: 12 }}>
        <label style={{ display: "grid", gap: 4 }}>
          <span style={{ fontSize: 12, color: "#475569" }}>{t("Document")}</span>
          <input
            ref={props.fileInput}
            type="file"
            accept=".txt,.md,.csv,.json,.jsonl,.ndjson,.xlsx,.docx,.pdf"
            onChange={(e) => props.onFile(e.target.files?.[0] ?? null)}
          />
        </label>

        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 12 }}>
          <label style={{ display: "grid", gap: 4 }}>
            <span style={{ fontSize: 12, color: "#475569" }}>{t("Langue du document (ISO-639-1)")}</span>
            <input
              type="text"
              placeholder={t("fr, de, it, … (détection automatique si vide)")}
              value={props.languageHint}
              onChange={(e) => props.onLanguageHint(e.target.value)}
              maxLength={5}
            />
          </label>
        </div>

        <div style={{ display: "flex", justifyContent: "flex-end" }}>
          <button
            onClick={props.onAnalyze}
            disabled={!props.file}
            style={{
              padding: "8px 16px",
              background: props.file ? "#2563eb" : "#94a3b8",
              color: "white",
              border: 0,
              borderRadius: 4,
              cursor: props.file ? "pointer" : "not-allowed",
            }}
          >
            {t("Analyser le document")}
          </button>
        </div>
      </div>
    </Card>
  );
}

