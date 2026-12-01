// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The top bar's "Jobs" light: the running background jobs (a sync, a
// re-index) with their progress, and the ones that failed recently.
// Polls every ten seconds; shows nothing while nothing runs and nothing
// failed. A job that fails while the page is open is said in a toast;
// « Effacer » forgets the finished ones.
import { useEffect, useRef, useState } from "react";
import { cancelJob, clearJobs, listJobs, type Job } from "../api";
import { t } from "../lib/i18n";
// @ts-expect-error JSX module
import { useOptionalToast } from "./Toast.jsx";

const POLL_MS = 10_000;
const RECENT_MS = 60 * 60 * 1000;

function statusLabel(s: Job["status"]): string {
  switch (s) {
    case "running":
      return t("en cours");
    case "done":
      return t("terminé");
    case "failed":
      return t("en échec");
    case "cancelled":
      return t("annulé");
    default:
      return t("interrompu");
  }
}

function recentFailure(j: Job): boolean {
  if (j.status !== "failed" && j.status !== "interrupted") return false;
  const at = Date.parse(j.finished_at ?? j.created_at);
  return Number.isFinite(at) && Date.now() - at < RECENT_MS;
}

export default function JobsIndicator() {
  const toast = useOptionalToast() as { error: (m: string) => void } | null;
  const [jobs, setJobs] = useState<Job[]>([]);
  const [open, setOpen] = useState(false);
  // The failures already seen: a new one is announced, the ones there at
  // the first poll are not (a reload is not a new failure).
  const seen = useRef<Set<number> | null>(null);
  const [cleared, setCleared] = useState(0);

  useEffect(() => {
    let on = true;
    const tick = () =>
      listJobs()
        .then((r) => {
          if (!on) return;
          const list = r.jobs ?? [];
          setJobs(list);
          const failures = list.filter((j) => j.status === "failed" || j.status === "interrupted");
          if (seen.current === null) {
            seen.current = new Set(failures.map((j) => j.id));
            return;
          }
          for (const j of failures) {
            if (seen.current.has(j.id)) continue;
            seen.current.add(j.id);
            toast?.error(t("Tâche en échec : {label} — {msg}", { label: j.label, msg: j.message || statusLabel(j.status) }));
          }
        })
        .catch(() => {
          /* no server, no jobs route: the light stays off */
        });
    void tick();
    const timer = window.setInterval(() => void tick(), POLL_MS);
    return () => {
      on = false;
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cleared]);

  const running = jobs.filter((j) => j.status === "running");
  const failed = jobs.filter(recentFailure);
  if (running.length === 0 && failed.length === 0) return null;
  const shown = [...running, ...failed].slice(0, 8);
  const label =
    running.length > 0
      ? t("{n} tâche(s) en cours", { n: running.length })
      : t("{n} tâche(s) en échec", { n: failed.length });

  return (
    <div className="jobs-indicator" style={{ position: "relative" }}>
      <button
        type="button"
        className={`btn-ghost jobs-light ${running.length > 0 ? "jobs-running" : "jobs-failed"}`}
        aria-label={label}
        title={label}
        onClick={() => setOpen((o) => !o)}
      >
        <span aria-hidden>{running.length > 0 ? "◌" : "!"}</span> {running.length > 0 ? running.length : failed.length}
      </button>
      {open && (
        <div className="account-menu jobs-menu" role="menu" style={{ right: 0, minWidth: 280 }}>
          {shown.map((j) => (
            <div key={j.id} className="jobs-row" style={{ padding: "6px 8px", borderBottom: "1px solid var(--border)" }}>
              <div style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
                <strong>{j.label}</strong>
                <span className="muted">{statusLabel(j.status)}</span>
              </div>
              <div className="muted" style={{ fontSize: 12 }}>
                {j.total ? `${j.progress} / ${j.total}` : j.progress > 0 ? `${j.progress}` : ""} {j.message}
              </div>
              {j.status === "running" && (
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ fontSize: 12 }}
                  onClick={() => void cancelJob(j.id).catch(() => undefined)}
                >
                  {t("Arrêter")}
                </button>
              )}
            </div>
          ))}
          {failed.length > 0 && (
            <div style={{ padding: "6px 8px", textAlign: "right" }}>
              <button
                type="button"
                className="btn-ghost"
                style={{ fontSize: 12 }}
                onClick={() =>
                  void clearJobs()
                    .then(() => {
                      setOpen(false);
                      setCleared((n) => n + 1);
                    })
                    .catch((e: unknown) => toast?.error(e instanceof Error ? e.message : String(e)))
                }
              >
                {t("Effacer les tâches terminées")}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
