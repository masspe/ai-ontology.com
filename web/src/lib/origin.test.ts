// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

import { beforeEach, describe, expect, it } from "vitest";
import { basisLine, isGuess, originLabel } from "./origin";
import { setLang } from "./i18n";

beforeEach(() => setLang("fr", false));

describe("originLabel", () => {
  it("names each layer, the guess with its confidence, nothing without an origin", () => {
    expect(originLabel({ origin: "code" })).toBe("le code");
    expect(originLabel({ origin: "schema" })).toBe("le schéma des bases");
    expect(originLabel({ origin: "source" })).toBe("les sources");
    expect(originLabel({ origin: "document" })).toBe("les documents");
    expect(originLabel({ origin: "sync" })).toBe("les données synchronisées");
    expect(originLabel({ origin: "person" })).toBe("une saisie manuelle");
    expect(originLabel({ origin: "model", confidence: 0.6 })).toBe("une déduction de l'IA (confiance 0.6)");
    expect(originLabel({ origin: "model", confidence: 0.333333 })).toBe("une déduction de l'IA (confiance 0.33)");
    expect(originLabel({ origin: "model" })).toBe("une déduction de l'IA");
    expect(originLabel({ origin: "elsewhere" })).toBe("elsewhere");
    expect(originLabel({})).toBeNull();
    expect(originLabel(undefined)).toBeNull();
    expect(isGuess({ origin: "model" })).toBe(true);
    expect(isGuess({ origin: "code" })).toBe(false);
  });
});

describe("basisLine", () => {
  it("lists the fact layers once each, then the guesses at their lowest confidence", () => {
    expect(
      basisLine([
        { properties: { origin: "code" } },
        { properties: { origin: "schema" } },
        { properties: { origin: "code" } },
        { properties: { origin: "model", confidence: 0.8 } },
        { properties: { origin: "model", confidence: 0.4 } },
      ]),
    ).toBe("D'après : le code, le schéma des bases · une déduction de l'IA (confiance 0.4)");
    expect(basisLine([{ properties: { origin: "source" } }])).toBe("D'après : les sources");
    expect(basisLine([{ properties: { origin: "model" } }])).toBe("D'après : une déduction de l'IA");
  });

  it("says nothing for sheets from before origins", () => {
    expect(basisLine([{ properties: { ville: "Genève" } }, {}])).toBeNull();
    expect(basisLine([])).toBeNull();
  });

  it("speaks English", () => {
    setLang("en", false);
    expect(basisLine([{ properties: { origin: "code" } }, { properties: { origin: "model", confidence: 0.5 } }])).toBe(
      "Based on: the code · an AI deduction (confidence 0.5)",
    );
  });
});
