// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// A row's secondary actions behind one "⋯" button: a menu that closes on a
// choice, on a click elsewhere, or on Escape. The two or three actions a
// row uses most stay as buttons next to it.
import { useEffect, useRef, useState } from "react";
import { t } from "../lib/i18n";

export interface RowMenuItem {
  label: string;
  onClick: () => void;
  danger?: boolean;
}

export default function RowMenu({ items, label }: { items: RowMenuItem[]; label?: string }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", away);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("mousedown", away);
      document.removeEventListener("keydown", esc);
    };
  }, [open]);
  const name = label ?? t("Plus d'actions");
  return (
    <span className="row-menu" ref={ref}>
      <button type="button" className="btn-ghost-outline" aria-label={name} title={name} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <span aria-hidden="true">⋯</span>
      </button>
      {open && (
        <div className="account-menu" role="menu">
          {items.map((it) => (
            <button
              key={it.label}
              type="button"
              role="menuitem"
              className={`btn-ghost${it.danger ? " row-menu-danger" : ""}`}
              onClick={() => {
                setOpen(false);
                it.onClick();
              }}
            >
              {it.label}
            </button>
          ))}
        </div>
      )}
    </span>
  );
}
