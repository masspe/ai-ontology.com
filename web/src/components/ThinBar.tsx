// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

/** A thin progress bar: the share done, or sliding while the total is
 * unknown (a first sync reads in pages and learns its size at the end). */
export default function ThinBar({ done, total, label }: { done: number; total?: number; label: string }) {
  // Never full before the end: a total that grew would otherwise sit at 100 %.
  const pct = total ? Math.min(99, Math.round((done / total) * 100)) : null;
  return (
    <div className={`sync-bar${pct === null ? " sync-bar-unknown" : ""}`} role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined} aria-label={label}>
      <div className="sync-bar-fill" style={pct === null ? undefined : { width: `${pct}%` }} />
    </div>
  );
}
