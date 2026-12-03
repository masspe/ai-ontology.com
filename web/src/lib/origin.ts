// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// The two layers, as words: a sheet or link carries `origin` (where it
// comes from) and, for a model's guess, `confidence`. The sheet page and
// the answer say which layer they rest on.

import { t } from "./i18n";

const LABEL: Record<string, () => string> = {
  code: () => t("le code"),
  schema: () => t("le schéma des bases"),
  source: () => t("les sources"),
  document: () => t("les documents"),
  sync: () => t("les données synchronisées"),
  person: () => t("une saisie manuelle"),
};

type Props = Record<string, unknown> | undefined;

const confidenceOf = (p: Props): number | null => (typeof p?.confidence === "number" ? Number(p.confidence.toFixed(2)) : null);

const guessLabel = (confidence: number | null) =>
  confidence === null ? t("une déduction de l'IA") : t("une déduction de l'IA (confiance {n})", { n: confidence });

/** « le code », « une déduction de l'IA (confiance 0.6) »; null without an origin. */
export function originLabel(p: Props): string | null {
  const o = p?.origin;
  if (typeof o !== "string") return null;
  if (o === "model") return guessLabel(confidenceOf(p));
  return (LABEL[o] ?? (() => o))();
}

export const isGuess = (p: Props) => p?.origin === "model";

/** What a set of sheets rests on: « D'après : le code, les sources · une
 * déduction de l'IA (confiance 0.4) », the lowest confidence; null when no
 * sheet carries an origin. */
export function basisLine(items: { properties?: Record<string, unknown> }[]): string | null {
  const facts: string[] = [];
  let guesses = 0;
  let lowest: number | null = null;
  for (const { properties: p } of items) {
    if (typeof p?.origin !== "string") continue;
    if (isGuess(p)) {
      guesses += 1;
      const c = confidenceOf(p);
      if (c !== null && (lowest === null || c < lowest)) lowest = c;
      continue;
    }
    const label = originLabel(p)!;
    if (!facts.includes(label)) facts.push(label);
  }
  if (!facts.length && !guesses) return null;
  const parts = [facts.join(", "), guesses ? guessLabel(lowest) : ""].filter(Boolean);
  return t("D'après : {layers}", { layers: parts.join(" · ") });
}
