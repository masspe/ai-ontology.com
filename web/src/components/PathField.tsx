// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// A path on the server's disk: the input, and a « … » that opens a picker
// walking the import roots (`GET /imports/browse`) like any desktop app —
// the browser cannot hand over a server path itself. Folders navigate; a
// file is picked on click when the field takes one.

import { useEffect, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { browseImport, type Browse } from "../api";
import { t } from "../lib/i18n";

interface Props {
  value: string;
  onChange: (path: string) => void;
  /** The field takes a file, not a folder. */
  files?: boolean;
  placeholder?: string;
  "aria-label"?: string;
  style?: CSSProperties;
}

const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function PathField({ value, onChange, files = false, style, ...input }: Props) {
  const [open, setOpen] = useState(false);
  return (
    <span style={{ display: "flex", gap: 6, ...style }}>
      <input style={{ flex: 1, minWidth: 0 }} value={value} onChange={(e) => onChange(e.target.value)} {...input} />
      <button type="button" className="btn-ghost-outline" aria-label={t("Parcourir")} title={t("Parcourir le serveur")} onClick={() => setOpen(true)}>
        …
      </button>
      {open && (
        <PathPicker
          start={files ? value.replace(/[\\/][^\\/]*$/, "") : value}
          files={files}
          onPick={(p) => {
            onChange(p);
            setOpen(false);
          }}
          onClose={() => setOpen(false)}
        />
      )}
    </span>
  );
}

interface PickerProps {
  start: string;
  files: boolean;
  onPick: (path: string) => void;
  onClose: () => void;
}

export function PathPicker({ start, files, onPick, onClose }: PickerProps) {
  const [dir, setDir] = useState<Browse | null>(null);
  const [error, setError] = useState<string | null>(null);

  const go = async (path: string) => {
    try {
      setDir(await browseImport(path));
      setError(null);
      return true;
    } catch (e: unknown) {
      setError(msg(e));
      return false;
    }
  };
  useEffect(() => {
    // The field's current folder when it exists, else the roots.
    void (async () => {
      if (!start || !(await go(start))) await go("");
    })();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return createPortal(
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={files ? t("Choisir un fichier") : t("Choisir un dossier")}
      onClick={onClose}
      style={{ position: "fixed", inset: 0, background: "rgba(15,23,42,.45)", display: "flex", alignItems: "center", justifyContent: "center", zIndex: 10000 }}
    >
      <div
        className="modal-card"
        onClick={(e) => e.stopPropagation()}
        style={{ background: "var(--panel, #fff)", borderRadius: 12, padding: 16, width: "min(560px, 92vw)", maxHeight: "80vh", display: "flex", flexDirection: "column", gap: 8, boxShadow: "0 20px 50px rgba(0,0,0,.25)" }}
      >
        <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
          <button type="button" className="btn-ghost" aria-label={t("Dossier parent")} disabled={dir?.parent == null} onClick={() => dir?.parent != null && void go(dir.parent)}>
            ↑
          </button>
          <code style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={dir?.path}>
            {dir?.path || t("Dossiers d'import")}
          </code>
        </div>
        {error && <div className="error-banner">{error}</div>}
        <ul className="path-list">
          {dir?.entries.map((e) => (
            <li key={e.path}>
              <button type="button" className="path-entry" disabled={!e.dir && !files} onClick={() => (e.dir ? void go(e.path) : onPick(e.path))}>
                <span aria-hidden>{e.dir ? "📁" : "📄"}</span> {e.name}
              </button>
            </li>
          ))}
          {dir && dir.entries.length === 0 && <li className="muted">{t("Dossier vide")}</li>}
        </ul>
        {dir?.truncated && <p className="muted" style={{ margin: 0 }}>{t("Liste tronquée : seuls les premiers éléments sont affichés.")}</p>}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button type="button" className="btn-ghost" onClick={onClose}>{t("Annuler")}</button>
          {!files && (
            <button type="button" className="btn-primary" disabled={!dir?.path} onClick={() => dir && onPick(dir.path)}>
              {t("Choisir ce dossier")}
            </button>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
