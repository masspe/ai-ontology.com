// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// Explorer › Types du modèle: the one place to see, edit, add and delete
// the sheet, link, rule and action types. Generating a whole model stays
// on Importer › Modèle de données.

import { useEffect, useState } from "react";
import ModelTypes from "../components/ModelTypes";
import { getOntology, type Ontology } from "../api";
import { t } from "../lib/i18n";

export default function Types() {
  const [ontology, setOntology] = useState<Ontology | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = async () => {
    try {
      setOntology(await getOntology());
      setError(null);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  useEffect(() => {
    void refresh();
  }, []);

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t("Types du modèle")}</h1>
          <p className="page-subtitle">
            {t("Les types de fiche, de lien, de règle et d'action : à voir, modifier, ajouter ou supprimer ici. Pour générer un modèle entier, passez par Importer › Modèle de données.")}
          </p>
        </div>
      </div>
      {error && <div className="error-banner">{error}</div>}
      <ModelTypes ontology={ontology} onChanged={refresh} />
    </>
  );
}
