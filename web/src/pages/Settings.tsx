// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.

import { useEffect, useState } from "react";
import Card from "../components/Card";
import SigninSection from "../components/SigninSection";
import ThinBar from "../components/ThinBar";
// @ts-expect-error JSX module
import { useConfirm } from "../components/ConfirmDialog.jsx";
import {
  apiBase,
  cancelJob,
  deleteFeedback,
  getOcrStatus,
  getSettings,
  getStats,
  getVectors,
  listFeedbacks,
  listInfomaniakProducts,
  listJobs,
  listLlmModels,
  patchSettings,
  startVectors,
  testEmbeddings,
  testLlm,
  type Feedback,
  type InfomaniakProduct,
  type Job,
  type LlmModelInfo,
  type LlmOverrides,
  type LlmSettingsPatch,
  type OcrStatus,
  type Settings as ServerSettings,
  type VectorsStatus,
  resetAll,
} from "../api";
import {
  loadProviderConfig,
  purgeLegacyProviderSecrets,
  readLegacyProviderSecrets,
  saveProviderConfig,
} from "../lib/providerConfig";
import type { LegacyProviderSecrets, ProviderConfig } from "../types/providerConfig";
import { t } from "../lib/i18n";

interface TestResult { ok: boolean; message: string; }

type SettingsTab = "general" | "diagnostics" | "feedback";

/** Embedding models each provider serves, the cheapest first: it is preselected. */
const EMBEDDING_MODELS: Record<string, string[]> = {
  openai: ["text-embedding-3-small", "text-embedding-3-large"],
  infomaniak: ["mini_lm_l12_v2", "bge_multilingual_gemma2"],
};

export default function Settings() {
  const [tab, setTab] = useState<SettingsTab>("general");
  const [s, setS] = useState<ServerSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  // Client-side connection state. Provider credentials are server-side.
  const [cfg, setCfg] = useState<ProviderConfig>(() => loadProviderConfig());
  const [showBearer, setShowBearer] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<TestResult | null>(null);

  useEffect(() => {
    getSettings().then(setS).catch((e) => setError(e instanceof Error ? e.message : String(e)));
  }, []);

  const apply = async (patch: Parameters<typeof patchSettings>[0]) => {
    setError(null);
    setInfo(null);
    try {
      const next = await patchSettings(patch);
      setS(next);
      setInfo(t("Réglages enregistrés."));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const updateCfg = <K extends keyof ProviderConfig>(key: K, value: ProviderConfig[K]) => {
    setCfg((prev) => ({ ...prev, [key]: value }));
  };

  const handleSave = () => {
    saveProviderConfig(cfg);
    setInfo(t("Connexion serveur enregistrée. Rechargez les autres onglets pour la prendre en compte."));
    setError(null);
  };

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const base = cfg.ontologyApiUrl.trim().replace(/\/$/, "");
      if (!base) throw new Error(t("L'URL de base de l'API ontologie est vide"));
      const headers: Record<string, string> = {};
      if (cfg.ontologyBearerToken.trim()) {
        headers["authorization"] = `Bearer ${cfg.ontologyBearerToken.trim()}`;
      }
      const res = await fetch(`${base}/healthz`, { headers });
      if (!res.ok) throw new Error(`HTTP ${res.status} ${res.statusText}`);
      let version = t("inconnue");
      try {
        const data = await res.json();
        if (data && typeof data.version === "string") version = data.version;
      } catch {
        /* /healthz may return text — ignore */
      }
      setTestResult({ ok: true, message: `✅ ${t("Serveur joignable — version {version}", { version })}` });
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      setTestResult({ ok: false, message: `❌ ${msg}` });
    } finally {
      setTesting(false);
    }
  };

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t("Réglages")}</h1>
          <p className="page-subtitle">{t("Recherche, préférences d'affichage, fournisseur d'IA et connexion au serveur.")}</p>
        </div>
      </div>

      <div className="tabs" style={{ display: "flex", gap: 4, borderBottom: "1px solid var(--border)", marginBottom: 16 }}>
        <button
          className={`btn ${tab === "general" ? "btn-primary" : "btn-ghost"}`}
          style={{ borderRadius: "var(--radius-sm) var(--radius-sm) 0 0" }}
          onClick={() => setTab("general")}
        >
          ⚙ {t("Général")}
        </button>
        <button
          className={`btn ${tab === "diagnostics" ? "btn-primary" : "btn-ghost"}`}
          style={{ borderRadius: "var(--radius-sm) var(--radius-sm) 0 0" }}
          onClick={() => setTab("diagnostics")}
        >
          ✦ {t("Diagnostique")}
        </button>
        <button
          className={`btn ${tab === "feedback" ? "btn-primary" : "btn-ghost"}`}
          style={{ borderRadius: "var(--radius-sm) var(--radius-sm) 0 0" }}
          onClick={() => setTab("feedback")}
        >
          💬 {t("Feedback")}
        </button>
      </div>

      {tab === "diagnostics" ? (
        <DiagnosticsPanel />
      ) : tab === "feedback" ? (
        <FeedbackListPanel />
      ) : (
        <GeneralSettings
          s={s}
          error={error}
          info={info}
          cfg={cfg}
          showBearer={showBearer}
          setShowBearer={setShowBearer}
          testing={testing}
          testResult={testResult}
          apply={apply}
          updateCfg={updateCfg}
          handleSave={handleSave}
          handleTest={handleTest}
        />
      )}
    </>
  );
}

interface GeneralSettingsProps {
  s: ServerSettings | null;
  error: string | null;
  info: string | null;
  cfg: ProviderConfig;
  showBearer: boolean;
  setShowBearer: React.Dispatch<React.SetStateAction<boolean>>;
  testing: boolean;
  testResult: TestResult | null;
  apply: (patch: Parameters<typeof patchSettings>[0]) => Promise<void>;
  updateCfg: <K extends keyof ProviderConfig>(key: K, value: ProviderConfig[K]) => void;
  handleSave: () => void;
  handleTest: () => Promise<void>;
}

function GeneralSettings({
  s, error, info, cfg, showBearer, setShowBearer,
  testing, testResult, apply, updateCfg, handleSave, handleTest,
}: GeneralSettingsProps) {
  return (
    <>
      {error && <div className="error-banner">{error}</div>}
      {info && <div className="success-banner">{info}</div>}
      <LegacyKeysBanner apply={apply} />

      <div className="grid grid-2" style={{ alignItems: "start", marginBottom: 16 }}>
        <Card title={t("Réglages de recherche")}>
          {!s ? (
            <div className="empty">{t("Chargement…")}</div>
          ) : (
            <>
              <div className="setting-row">
                <div className="meta">
                  <strong>Top-K</strong>
                  {t("Nombre de fiches de départ récupérés par requête.")}
                </div>
                <input
                  type="number"
                  min={1}
                  max={50}
                  value={s.retrieval.top_k}
                  onChange={(e) => apply({ retrieval: { top_k: Number(e.target.value) } })}
                />
              </div>
              <div className="setting-row">
                <div className="meta">
                  <strong>{t("Poids lexical")}</strong>
                  {t("0 = vectoriel seul, 1 = BM25 seul.")}
                </div>
                <input
                  type="number"
                  step={0.1}
                  min={0}
                  max={1}
                  value={s.retrieval.lexical_weight}
                  onChange={(e) => apply({ retrieval: { lexical_weight: Number(e.target.value) } })}
                />
              </div>
              <div className="setting-row">
                <div className="meta">
                  <strong>{t("Profondeur d'expansion")}</strong>
                  {t("Sauts ajoutés à chaque concept de départ lors du parcours.")}
                </div>
                <input
                  type="number"
                  min={0}
                  max={5}
                  value={s.retrieval.expansion_depth}
                  onChange={(e) => apply({ retrieval: { expansion_depth: Number(e.target.value) } })}
                />
              </div>
              <div className="setting-row">
                <div className="meta">
                  <strong>{t("Utiliser les déductions de l'IA")}</strong>
                  {t("Désactivé : les réponses s'appuient sur les faits importés seulement, jamais sur une déduction du modèle.")}
                </div>
                <input
                  type="checkbox"
                  aria-label={t("Utiliser les déductions de l'IA")}
                  checked={s.ai?.use_inferences ?? true}
                  onChange={(e) => apply({ ai: { use_inferences: e.target.checked } })}
                />
              </div>
            </>
          )}
        </Card>

        <Card title={t("Préférences d'affichage")}>
          {!s ? (
            <div className="empty">{t("Chargement…")}</div>
          ) : (
            <>
              <div className="setting-row">
                <div className="meta">
                  <strong>{t("Thème")}</strong>
                  {t("Jeu de couleurs (clair uniquement pour le moment).")}
                </div>
                <select
                  value={s.ui.theme}
                  onChange={(e) => apply({ ui: { theme: e.target.value } })}
                >
                  <option value="light">{t("Clair")}</option>
                  <option value="dark">{t("Sombre")}</option>
                </select>
              </div>
              <div className="setting-row">
                <div className="meta">
                  <strong>{t("Disposition du graphe")}</strong>
                  {t("Moteur de disposition de la vue graphe.")}
                </div>
                <select
                  value={s.ui.graph_layout}
                  onChange={(e) => apply({ ui: { graph_layout: e.target.value } })}
                >
                  <option value="dagre">{t("Dagre (hiérarchique)")}</option>
                  <option value="force">{t("Dirigé par forces")}</option>
                </select>
              </div>
            </>
          )}
        </Card>
      </div>

      {s && (
        <LlmServerSection
          settings={s}
          onPatch={(patch) => apply({ llm: patch })}
        />
      )}

      {s && (
        <OcrSection
          settings={s}
          onPatch={(patch) => apply({ ocr: patch })}
        />
      )}

      {s && (
        <SigninSection
          signin={s.signin}
          onPatch={(patch) => apply({ signin: patch })}
        />
      )}

      <Card
        title={t("Connexion serveur")}
        subtitle={t("Adresses des backends et jeton d'accès. Stockés dans ce navigateur uniquement — les clés des fournisseurs LLM sont côté serveur.")}
      >
        {/* Server URLs (always visible) */}
        <div style={{ marginTop: 12, display: "flex", flexDirection: "column", gap: 12 }}>
          <label className="field">
            <span>{t("URL de base de l'API ontologie")}</span>
            <input
              type="text"
              value={cfg.ontologyApiUrl}
              onChange={(e) => updateCfg("ontologyApiUrl", e.target.value)}
              placeholder="http://localhost:5000"
            />
          </label>
          <div className="field">
            <label>{t("Jeton Bearer (facultatif)")}</label>
            <KeyField
              label=""
              value={cfg.ontologyBearerToken}
              onChange={(v) => updateCfg("ontologyBearerToken", v)}
              show={showBearer}
              onToggle={() => setShowBearer((v) => !v)}
              placeholder={t("(laisser vide si le serveur est ouvert)")}
            />
          </div>
          <label className="field">
            <span>{t("URL du serveur d'authentification")}</span>
            <input
              type="text"
              value={cfg.authApiUrl}
              onChange={(e) => updateCfg("authApiUrl", e.target.value)}
              placeholder="http://localhost:4000"
            />
          </label>
        </div>

        <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
          <button className="btn btn-primary" onClick={handleSave}>💾 {t("Tout enregistrer")}</button>
          <button className="btn btn-outline" onClick={handleTest} disabled={testing}>
            {testing ? t("Test…") : `🔌 ${t("Tester la connexion")}`}
          </button>
        </div>
        {testResult && (
          <div className={testResult.ok ? "success-banner" : "error-banner"} style={{ marginTop: 12 }}>
            {testResult.message}
          </div>
        )}

        <p className="field-hint" style={{ marginTop: 12 }}>
          {t("Base d'API actuellement résolue :")} <code>{apiBase() || "(same-origin)"}</code>.
        </p>
      </Card>

      <DangerZone />
    </>
  );
}

// -- Danger zone --------------------------------------------------------------

/** Start over: `POST /reset` empties the store, the graph, the schema and the
 *  index. The page reloads afterwards so every cached list is dropped. */
function DangerZone() {
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const onReset = async () => {
    const ok = await confirm({
      title: t("Réinitialiser toutes les données"),
      message:
        t("Tous les concepts, relations, règles, actions et le schéma seront supprimés définitivement du store.") + " " +
        t("Les réglages (fournisseur LLM, préférences) sont conservés. Continuer ?"),
      confirmLabel: t("Tout supprimer"),
      cancelLabel: t("Annuler"),
      danger: true,
    });
    if (!ok) return;
    setBusy(true);
    setErr(null);
    try {
      await resetAll();
      window.location.assign("/");
    } catch (e: unknown) {
      setErr(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };

  return (
    <Card
      title={t("Zone de danger")}
      subtitle={t("Repartir de zéro. Irréversible : le store est vidé, le graphe, le schéma et l'index avec.")}
    >
      {err && <div className="error-banner">{err}</div>}
      <div style={{ display: "flex", alignItems: "center", gap: 12, marginTop: 12, flexWrap: "wrap" }}>
        <button className="btn btn-danger" onClick={onReset} disabled={busy}>
          {busy ? t("Réinitialisation…") : `🗑 ${t("Réinitialiser toutes les données")}`}
        </button>
        <span className="muted" style={{ fontSize: 12 }}>
          {t("Équivalent CLI :")} <code>ontology --data ./data reset</code> {t("(serveur arrêté).")}
        </span>
      </div>
    </Card>
  );
}

// -- Migration of browser-stored keys ---------------------------------------

/**
 * Provider keys a previous version left in this browser.
 *
 * Nothing reads them any more, so the only useful actions are to move them to
 * the server once, or delete them. The banner stays until one of the two
 * happens: silently discarding a key the user may not have written down
 * anywhere else is worse than asking.
 */
function LegacyKeysBanner({
  apply,
}: {
  apply: (patch: Parameters<typeof patchSettings>[0]) => Promise<void>;
}) {
  const [legacy, setLegacy] = useState<LegacyProviderSecrets | null>(() =>
    readLegacyProviderSecrets(),
  );
  const [busy, setBusy] = useState(false);

  if (!legacy) return null;

  const importToServer = async () => {
    setBusy(true);
    try {
      const patch: LlmSettingsPatch = {};
      if (legacy.openaiKey) patch.openai_api_key = legacy.openaiKey;
      if (legacy.anthropicKey) patch.anthropic_api_key = legacy.anthropicKey;
      if (legacy.infomaniakKey) patch.infomaniak_api_key = legacy.infomaniakKey;
      if (legacy.infomaniakModel) patch.infomaniak_model = legacy.infomaniakModel;
      if (legacy.activeLLMProvider && legacy.activeLLMProvider !== "default") {
        patch.active_provider = legacy.activeLLMProvider;
      }
      // `infomaniakBaseUrl` is deliberately not carried over: the value that
      // build wrote (`/1/ai`) never served chat completions. The product id
      // replaces it.
      if (Object.keys(patch).length > 0) await apply({ llm: patch });
      purgeLegacyProviderSecrets();
      setLegacy(null);
    } finally {
      setBusy(false);
    }
  };

  const discard = () => {
    purgeLegacyProviderSecrets();
    setLegacy(null);
  };

  const names = Object.keys(legacy).join(", ");

  return (
    <div className="warn-banner" style={{ marginBottom: 16 }}>
      <p style={{ margin: 0 }}>
        <strong>{t("Clés stockées dans ce navigateur.")}</strong>{" "}
        {t("Une version précédente conservait la configuration des fournisseurs en localStorage ({names}). Elle n'est plus utilisée : la configuration vit désormais côté serveur.", { names })}
      </p>
      <div style={{ display: "flex", gap: 8, marginTop: 10 }}>
        <button className="btn btn-primary" onClick={importToServer} disabled={busy}>
          {busy ? t("Import…") : `↑ ${t("Importer vers le serveur")}`}
        </button>
        <button className="btn btn-outline" onClick={discard} disabled={busy}>
          🗑 {t("Supprimer du navigateur")}
        </button>
      </div>
    </div>
  );
}

// -- Diagnostics tab --------------------------------------------------------

type CheckStatus = "ok" | "warn" | "error";

interface CheckResult {
  name: string;
  status: CheckStatus;
  summary: string;
  latencyMs: number;
  details?: string;
}

function DiagnosticsPanel() {
  const [running, setRunning] = useState(false);
  const [checks, setChecks] = useState<CheckResult[]>([]);
  const [totalMs, setTotalMs] = useState(0);
  const [lastRun, setLastRun] = useState<Date | null>(null);
  const [expanded, setExpanded] = useState<Record<number, boolean>>({});

  const run = async () => {
    setRunning(true);
    setChecks([]);
    const results: CheckResult[] = [];
    const overallStart = performance.now();

    const time = async <T,>(fn: () => Promise<T>): Promise<{ value: T | null; err: unknown; ms: number }> => {
      const start = performance.now();
      try {
        const value = await fn();
        return { value, err: null, ms: performance.now() - start };
      } catch (err) {
        return { value: null, err, ms: performance.now() - start };
      }
    };

    // 1. Server reachability
    {
      const base = apiBase() || window.location.origin;
      const r = await time(async () => {
        const res = await fetch(`${base}/healthz`);
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return await res.text();
      });
      results.push({
        name: t("Serveur ontologie"),
        status: r.err ? "error" : "ok",
        summary: r.err ? t("Injoignable") : t("Connexion active ({value})", { value: (r.value ?? "").toString().trim() }),
        latencyMs: r.ms,
        details: r.err ? errMsg(r.err) : `GET ${base}/healthz → 200`,
      });
    }

    // 2. Settings load
    const settingsRes = await time(() => getSettings());
    results.push({
      name: t("Paramètres serveur"),
      status: settingsRes.err ? "error" : "ok",
      summary: settingsRes.err ? t("Échec du chargement") : t("Réglages chargés"),
      latencyMs: settingsRes.ms,
      details: settingsRes.err ? errMsg(settingsRes.err) : t("provider actif: {name}", { name: settingsRes.value?.llm.active_provider ?? "—" }),
    });

    // 3. Stats / Données
    const statsRes = await time(() => getStats());
    if (statsRes.err) {
      results.push({
        name: t("Données"),
        status: "error",
        summary: t("Impossible de charger les statistiques"),
        latencyMs: statsRes.ms,
        details: errMsg(statsRes.err),
      });
    } else {
      const s = statsRes.value!;
      const empty = s.concepts === 0 && s.relations === 0;
      results.push({
        name: t("Données"),
        status: empty ? "warn" : "ok",
        summary: t("{concepts} concepts, {relations} relations, {rules} règles, {actions} actions", { concepts: s.concepts, relations: s.relations, rules: s.rules, actions: s.actions }),
        latencyMs: statsRes.ms,
        details: t("Types — concepts:{concepts}, relations:{relations}, règles:{rules}, actions:{actions}", { concepts: s.concept_types, relations: s.relation_types, rules: s.rule_types, actions: s.action_types }),
      });
    }

    // 4. LLM connection
    {
      const llm = settingsRes.value?.llm;
      const provider = llm?.active_provider && llm.active_provider !== "default" ? llm.active_provider : "openai";
      const r = await time(async () => {
        const res = await fetch(`${apiBase()}/settings/llm/test`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            ...(localStorage.getItem("msBE.token")
              ? { authorization: `Bearer ${localStorage.getItem("msBE.token")}` }
              : {}),
          },
          body: JSON.stringify({ provider }),
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok || !data.ok) throw new Error(data.error || `HTTP ${res.status}`);
        return data;
      });
      results.push({
        name: `LLM (${provider})`,
        status: r.err ? "warn" : "ok",
        summary: r.err ? t("Non configuré ou injoignable") : `${t("Connexion OK")}${r.value?.model ? ` (${r.value.model})` : ""}`,
        latencyMs: r.ms,
        details: r.err ? errMsg(r.err) : JSON.stringify(r.value),
      });
    }

    // 5. Auth / JWT
    {
      const start = performance.now();
      const jwt = typeof window !== "undefined" ? window.localStorage.getItem("msBE.token") : null;
      results.push({
        name: t("Authentification"),
        status: jwt ? "ok" : "warn",
        summary: jwt ? t("JWT présent dans le navigateur") : t("Aucun JWT — accès anonyme"),
        latencyMs: performance.now() - start,
        details: jwt ? t("Longueur du token: {n} caractères", { n: jwt.length }) : t("Connectez-vous pour activer les routes protégées."),
      });
    }

    // 6. Provider config (localStorage)
    {
      const start = performance.now();
      const hasUrl = cfgHas("ontologyApiUrl");
      results.push({
        name: t("Configuration locale"),
        status: hasUrl ? "ok" : "warn",
        summary: hasUrl ? t("providerConfig chargé") : t("providerConfig vide"),
        latencyMs: performance.now() - start,
        details: `apiBase = ${apiBase() || "(same-origin)"}`,
      });
    }

    // 7. Système de fichiers (cookies / localStorage availability)
    {
      const start = performance.now();
      let ok = true;
      try {
        const k = "__diag_probe__";
        window.localStorage.setItem(k, "1");
        window.localStorage.removeItem(k);
      } catch {
        ok = false;
      }
      results.push({
        name: t("Stockage navigateur"),
        status: ok ? "ok" : "error",
        summary: ok ? t("localStorage accessible") : t("localStorage indisponible"),
        latencyMs: performance.now() - start,
      });
    }

    setChecks(results);
    setTotalMs(performance.now() - overallStart);
    setLastRun(new Date());
    setRunning(false);
  };

  useEffect(() => { void run(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, []);

  const okCount = checks.filter((c) => c.status === "ok").length;
  const warnCount = checks.filter((c) => c.status === "warn").length;
  const errCount = checks.filter((c) => c.status === "error").length;
  const overallStatus: CheckStatus = errCount > 0 ? "error" : warnCount > 0 ? "warn" : "ok";

  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "—";
  const platform = typeof navigator !== "undefined" ? (navigator.platform || "—") : "—";
  const env = (import.meta.env.MODE as string) || "development";

  return (
    <Card
      title={
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
          <span style={{ color: "var(--accent)" }}>✦</span>
          {t("Auto-diagnostic de l'application")}
        </span>
      }
      actions={
        <button className="btn btn-primary" onClick={run} disabled={running}>
          {running ? t("Analyse…") : `↻ ${t("Relancer")}`}
        </button>
      }
    >
      {checks.length > 0 && (
        <div
          className={
            overallStatus === "error" ? "error-banner"
            : overallStatus === "warn" ? "warn-banner"
            : "success-banner"
          }
          style={{ marginBottom: 16 }}
        >
          <strong style={{ display: "block", marginBottom: 4 }}>
            {overallStatus === "error" ? t("Erreurs détectées")
              : overallStatus === "warn" ? t("Avertissements détectés")
              : t("Tous les contrôles sont passés")}
          </strong>
          {okCount} OK · {warnCount > 1 ? t("{n} avertissements", { n: warnCount }) : t("{n} avertissement", { n: warnCount })} · {errCount > 1 ? t("{n} erreurs", { n: errCount }) : t("{n} erreur", { n: errCount })} · {Math.round(totalMs)} ms
        </div>
      )}

      <div className="grid grid-4" style={{ gap: 12, marginBottom: 16 }}>
        <InfoTile label={t("Environnement")} value={env} />
        <InfoTile label={t("Plateforme")} value={platform} />
        <InfoTile label="API base" value={apiBase() || "(same-origin)"} />
        <InfoTile label={t("Dernière vérification")} value={lastRun ? lastRun.toLocaleTimeString() : "—"} />
      </div>

      {checks.length === 0 && running && <div className="empty">{t("Analyse en cours…")}</div>}

      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        {checks.map((c, i) => (
          <DiagRow
            key={i}
            check={c}
            open={!!expanded[i]}
            onToggle={() => setExpanded((e) => ({ ...e, [i]: !e[i] }))}
          />
        ))}
      </div>

      <p className="field-hint" style={{ marginTop: 16 }}>
        User-Agent: <code style={{ wordBreak: "break-all" }}>{ua}</code>
      </p>
    </Card>
  );
}

function InfoTile({ label, value }: { label: string; value: string }) {
  return (
    <div
      style={{
        padding: "10px 12px",
        background: "var(--panel-2)",
        border: "1px solid var(--border)",
        borderRadius: "var(--radius-sm)",
      }}
    >
      <div style={{ fontSize: 12, color: "var(--muted)" }}>{label}</div>
      <div style={{ fontWeight: 600, marginTop: 2, wordBreak: "break-all" }}>{value}</div>
    </div>
  );
}

function DiagRow({ check, open, onToggle }: { check: CheckResult; open: boolean; onToggle: () => void }) {
  const palette = check.status === "ok"
    ? { bg: "#ecfdf5", border: "#a7f3d0", icon: "✓", color: "#047857" }
    : check.status === "warn"
    ? { bg: "#fefce8", border: "#fde68a", icon: "⚠", color: "#b45309" }
    : { bg: "#fef2f2", border: "#fecaca", icon: "✕", color: "#b91c1c" };
  return (
    <div
      style={{
        background: palette.bg,
        border: `1px solid ${palette.border}`,
        borderRadius: "var(--radius-sm)",
        padding: "10px 14px",
      }}
    >
      <div
        style={{ display: "flex", alignItems: "center", gap: 12, cursor: "pointer" }}
        onClick={onToggle}
      >
        <span style={{ color: palette.color, fontWeight: 700, fontSize: 16 }}>{palette.icon}</span>
        <div style={{ flex: 1 }}>
          <div style={{ fontWeight: 600 }}>{check.name}</div>
          <div style={{ fontSize: 13, color: "var(--muted)" }}>{check.summary}</div>
        </div>
        <span style={{ fontSize: 12, color: "var(--muted)" }}>{Math.round(check.latencyMs)} ms</span>
        <span style={{ color: "var(--muted)" }}>{open ? "▾" : "▸"}</span>
      </div>
      {open && check.details && (
        <pre
          style={{
            marginTop: 8,
            background: "var(--panel)",
            border: "1px solid var(--border)",
            borderRadius: "var(--radius-sm)",
            padding: 10,
            fontSize: 12,
            whiteSpace: "pre-wrap",
            wordBreak: "break-all",
          }}
        >
          {check.details}
        </pre>
      )}
    </div>
  );
}

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function cfgHas(key: keyof ProviderConfig): boolean {
  try {
    const raw = window.localStorage.getItem("ontology.providerConfig");
    if (!raw) return false;
    const obj = JSON.parse(raw);
    return Boolean(obj && obj[key]);
  } catch {
    return false;
  }
}

// -- Server-stored LLM section ----------------------------------------------
//
// Single source of truth for provider credentials: everything here is read
// from and written to the server's settings store. The browser holds no key.
//
// Two rules shape this form:
//
//   * probing never saves. "Détecter", "Charger les modèles" and "Tester"
//     send the typed-but-unsaved values as request overrides, so an unvalidated
//     key is never made live. Only "Appliquer" writes.
//   * the model list comes from the provider, not from a hard-coded table.
//     Infomaniak's catalogue changes over time and a stale name is an opaque
//     400 at generation time.

interface LlmServerSectionProps {
  settings: ServerSettings;
  onPatch: (patch: LlmSettingsPatch) => Promise<void> | void;
}

const PROVIDER_LABELS: Record<string, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
  infomaniak: "Infomaniak AI (Suisse)",
};

/**
 * Offline fallback for the model picker. Deliberately empty for Infomaniak:
 * its catalogue is account-dependent and versioned, so guessing a name here
 * would only produce a plausible-looking selection that fails on first use.
 */
const MODEL_FALLBACKS: Record<string, LlmModelInfo[]> = {
  openai: [
    { id: "gpt-4o", label: "gpt-4o" },
    { id: "gpt-4o-mini", label: "gpt-4o-mini" },
    { id: "gpt-4.1", label: "gpt-4.1" },
  ],
  anthropic: [
    { id: "claude-opus-4-7", label: "claude-opus-4-7" },
    { id: "claude-sonnet-4-6", label: "claude-sonnet-4-6" },
    { id: "claude-haiku-4-5", label: "claude-haiku-4-5" },
  ],
  infomaniak: [],
};

type LlmFeedback = { kind: "ok" | "warn" | "err"; text: string };

function LlmServerSection({ settings, onPatch }: LlmServerSectionProps) {
  const llm = settings.llm;
  const initialProvider =
    llm.active_provider && llm.active_provider !== "default" ? llm.active_provider : "openai";

  // The saved form of one provider. Used for the initial state *and* in the
  // re-sync effect: initialising empty and letting the effect fill the form
  // rendered one frame with the wrong model, catalogue and URL.
  const formFor = (p: string) => ({
    baseUrl:
      p === "openai"
        ? llm.openai_base_url
        : p === "anthropic"
          ? llm.anthropic_base_url
          : llm.infomaniak_base_url,
    model:
      p === "openai" ? llm.openai_model : p === "anthropic" ? llm.anthropic_model : llm.infomaniak_model,
    productId: p === "infomaniak" ? llm.infomaniak_product_id : "",
    models: MODEL_FALLBACKS[p] ?? [],
  });
  const initial = formFor(initialProvider);
  const [provider, setProvider] = useState<string>(initialProvider);
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [productId, setProductId] = useState(initial.productId);
  const [baseUrl, setBaseUrl] = useState(initial.baseUrl);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [model, setModel] = useState(initial.model);
  const [models, setModels] = useState<LlmModelInfo[]>(initial.models);
  const [products, setProducts] = useState<InfomaniakProduct[]>([]);
  const [temperature, setTemperature] = useState<number>(llm.temperature);
  const [maxTokens, setMaxTokens] = useState<number>(llm.max_tokens);
  const [embeddingProvider, setEmbeddingProvider] = useState<string>(llm.embedding_provider ?? "none");
  // A model the provider serves on its embeddings endpoint; a value set by hand
  // (the API, an older version) stays selectable.
  const embeddingChoices = (p: string, current: string) => {
    const known = EMBEDDING_MODELS[p] ?? [];
    return current && !known.includes(current) ? [current, ...known] : known;
  };
  const [embeddingModel, setEmbeddingModel] = useState<string>(llm.embedding_model ?? "");
  const [busy, setBusy] = useState<null | "save" | "test" | "models" | "detect">(null);
  const [msg, setMsg] = useState<LlmFeedback | null>(null);

  // The vectors: which embedder the index runs on, how many sheets have
  // one, the rebuild running. Nothing goes to the provider before the
  // button; the saved provider and model are what the job uses.
  const [vectors, setVectors] = useState<VectorsStatus | null>(null);
  const [vjob, setVjob] = useState<Job | null>(null);
  const [vnote, setVnote] = useState<{ ok: boolean; text: string } | null>(null);
  const [vbusy, setVbusy] = useState(false);
  const loadVectors = () =>
    getVectors()
      .then((v) => setVectors(typeof v?.embedder === "string" ? v : null))
      .catch(() => setVectors(null));
  useEffect(() => {
    void loadVectors();
  }, []);
  // A rebuild running when the page opens, or started here, is followed
  // every second until it ends; the status is read again then.
  const vjobId = vjob?.status === "running" ? vjob.id : (vectors?.job ?? undefined);
  useEffect(() => {
    if (vjobId === undefined) return;
    const tick = async () => {
      const jobs = await listJobs().then((r) => r.jobs).catch(() => null);
      const now = jobs?.find((j) => j.id === vjobId);
      if (!now) return;
      setVjob(now);
      if (now.status !== "running") void loadVectors();
    };
    const timer = window.setInterval(() => void tick(), 1000);
    return () => window.clearInterval(timer);
  }, [vjobId]);
  const vrunning = vjob?.status === "running";
  // The job reads the saved settings: a changed form must be applied first.
  const vectorsDirty =
    embeddingProvider !== (llm.embedding_provider ?? "none") ||
    (embeddingProvider !== "none" && embeddingModel !== (llm.embedding_model ?? ""));
  const probeEmbeddings = async () => {
    setVbusy(true);
    setVnote(null);
    try {
      const r = await testEmbeddings({ provider: embeddingProvider, model: embeddingModel });
      setVnote(
        r.ok
          ? { ok: true, text: t("Connexion réussie : {model} répond des vecteurs de {dim} dimensions.", { model: r.model ?? embeddingModel, dim: r.dim ?? 0 }) }
          : { ok: false, text: r.error ?? t("Échec") },
      );
    } catch (e) {
      setVnote({ ok: false, text: errMsg(e) });
    } finally {
      setVbusy(false);
    }
  };
  const computeVectors = async () => {
    setVbusy(true);
    setVnote(null);
    try {
      const { job } = await startVectors();
      setVjob({ id: job, status: "running", progress: 0, log: [], message: "" } as unknown as Job);
    } catch (e) {
      setVnote({ ok: false, text: errMsg(e) });
    } finally {
      setVbusy(false);
    }
  };

  // Re-sync the form whenever the server state or the selected provider
  // changes. Models reset to the offline fallback: a catalogue fetched for one
  // provider must not linger in another's picker.
  useEffect(() => {
    const f = formFor(provider);
    setBaseUrl(f.baseUrl);
    setModel(f.model);
    if (provider === "infomaniak") {
      setProductId(f.productId);
    }
    setModels(f.models);
    setProducts([]);
    setTemperature(llm.temperature);
    setMaxTokens(llm.max_tokens);
    setEmbeddingProvider(llm.embedding_provider ?? "none");
    setEmbeddingModel(llm.embedding_model ?? "");
  }, [provider, llm]);

  const hint =
    provider === "openai"
      ? llm.openai_api_key_hint
      : provider === "anthropic"
        ? llm.anthropic_api_key_hint
        : provider === "infomaniak"
          ? llm.infomaniak_api_key_hint
          : "";
  const configured = Boolean(hint);
  const providerLabel = PROVIDER_LABELS[provider] ?? provider;
  const isInfomaniak = provider === "infomaniak";

  /** Applied right now, as the server sees it. */
  const applied = (() => {
    if (!llm.active_provider || llm.active_provider === "default") return null;
    const name = PROVIDER_LABELS[llm.active_provider] ?? llm.active_provider;
    const activeModel =
      llm.active_provider === "openai"
        ? llm.openai_model
        : llm.active_provider === "anthropic"
          ? llm.anthropic_model
          : llm.active_provider === "infomaniak"
            ? llm.infomaniak_model
            : "";
    return { name, model: activeModel };
  })();

  /**
   * The form as request overrides. Sent with a probe so the typed values are
   * used without being stored; an empty field means "fall back to what is
   * saved" (the server treats blank as unset).
   */
  const overrides = (): LlmOverrides => {
    const ov: LlmOverrides = { provider };
    if (apiKey.trim()) ov.api_key = apiKey.trim();
    if (baseUrl.trim()) ov.base_url = baseUrl.trim();
    if (isInfomaniak && productId.trim()) ov.product_id = productId.trim();
    if (model.trim()) ov.model = model.trim();
    return ov;
  };

  const run = async (kind: NonNullable<typeof busy>, fn: () => Promise<void>) => {
    setBusy(kind);
    setMsg(null);
    try {
      await fn();
    } catch (e) {
      setMsg({ kind: "err", text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(null);
    }
  };

  /** Persist and activate. The only write in this component. */
  const applyConfig = () =>
    run("save", async () => {
      const patch: LlmSettingsPatch = {
        active_provider: provider,
        temperature,
        max_tokens: maxTokens,
        embedding_provider: embeddingProvider,
        embedding_model: embeddingProvider === "none" ? "" : embeddingModel,
      };
      const key = apiKey.trim() || undefined;
      if (provider === "openai") {
        if (key) patch.openai_api_key = key;
        patch.openai_base_url = baseUrl;
        patch.openai_model = model;
      } else if (provider === "anthropic") {
        if (key) patch.anthropic_api_key = key;
        patch.anthropic_base_url = baseUrl;
        patch.anthropic_model = model;
      } else if (provider === "infomaniak") {
        if (key) patch.infomaniak_api_key = key;
        patch.infomaniak_product_id = productId;
        patch.infomaniak_base_url = baseUrl;
        patch.infomaniak_model = model;
      }
      await onPatch(patch);
      setApiKey("");
      setMsg({
        kind: "ok",
        text: model
          ? t("{provider} appliqué avec le modèle {model}. Effectif immédiatement.", { provider: providerLabel, model })
          : t("{provider} enregistré. Choisissez un modèle pour pouvoir générer.", { provider: providerLabel }),
      });
    });

  const testConnection = () =>
    run("test", async () => {
      const res = await testLlm(overrides());
      if (res.ok) {
        const where = res.endpoint ? ` — ${res.endpoint}` : "";
        setMsg({
          kind: "ok",
          text: `${t("Connexion {provider} OK", { provider: providerLabel })}${res.model ? ` (${t("modèle {model}", { model: res.model })})` : ""}${where}`,
        });
      } else {
        setMsg({
          kind: "err",
          text: `${res.error ?? t("échec")}${res.endpoint ? ` — ${t("appel :")} ${res.endpoint}` : ""}`,
        });
      }
    });

  const loadModels = () =>
    run("models", async () => {
      const res = await listLlmModels(overrides());
      if (res.error && res.models.length === 0) {
        setMsg({
          kind: "err",
          text: `${res.error}${res.endpoint ? ` — ${t("appel :")} ${res.endpoint}` : ""}`,
        });
        return;
      }
      setModels(res.models);
      // Keep a model the provider no longer lists rather than silently
      // switching the selection under the user.
      const stillThere = res.models.some((m) => m.id === model);
      setMsg({
        kind: stillThere || !model ? "ok" : "warn",
        text: stillThere || !model
          ? t("{n} modèle(s) chargé(s) depuis {provider}.", { n: res.models.length, provider: providerLabel })
          : t("{n} modèle(s) chargé(s), mais « {model} » n'y figure pas.", { n: res.models.length, model }),
      });
    });

  const detectProduct = () =>
    run("detect", async () => {
      const res = await listInfomaniakProducts(apiKey.trim() || undefined);
      if (res.products.length === 0) {
        setMsg({ kind: "err", text: res.error ?? t("Aucun produit AI Tools trouvé.") });
        return;
      }
      setProducts(res.products);
      if (res.products.length === 1) {
        setProductId(res.products[0].product_id);
        setMsg({
          kind: "ok",
          text: `${t("Product ID détecté :")} ${res.products[0].product_id}${
            res.products[0].name ? ` (${res.products[0].name})` : ""
          }`,
        });
      } else {
        setMsg({
          kind: "warn",
          text: t("{n} produits AI Tools — choisissez-en un.", { n: res.products.length }),
        });
      }
    });

  const modelIsCustom = model !== "" && !models.some((m) => m.id === model);

  return (
    <Card
      title={
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
          <span style={{ color: "var(--accent)" }}>✦</span>
          {t("Configuration {provider}", { provider: providerLabel })}
        </span>
      }
      subtitle={t("Fournisseur, clé et modèle. Enregistrés côté serveur, appliqués sans redémarrage.")}
      actions={
        configured ? (
          <span className="badge badge-success">⊘ {t("Configuré")}</span>
        ) : (
          <span className="badge badge-warn">{t("Non configuré")}</span>
        )
      }
    >
      {applied ? (
        <p className="field-hint" style={{ marginTop: 0, marginBottom: 12 }}>
          {t("Actif :")} <strong>{applied.name}</strong>
          {applied.model ? (
            <>
              {" · "}
              <code>{applied.model}</code>
            </>
          ) : (
            ` — ${t("aucun modèle sélectionné")}`
          )}
        </p>
      ) : (
        <p className="field-hint" style={{ marginTop: 0, marginBottom: 12 }}>
          {t("Aucun fournisseur actif : les réponses utilisent le modèle « echo » hors-ligne.")}
        </p>
      )}

      <label className="field">
        <span>{t("Fournisseur")}</span>
        <select value={provider} onChange={(e) => setProvider(e.target.value)}>
          {Object.entries(PROVIDER_LABELS).map(([k, v]) => (
            <option key={k} value={k}>
              {v}
            </option>
          ))}
        </select>
      </label>

      <label className="field" style={{ marginTop: 16 }}>
        <span>{t("Clé API {provider}", { provider: providerLabel })}</span>
        <div className="key-field-wrapper">
          <input
            type={showKey ? "text" : "password"}
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder={configured ? t("•••••••••• (laisser vide pour conserver)") : "sk-…"}
            autoComplete="off"
            spellCheck={false}
          />
          <button
            type="button"
            className="key-toggle-btn"
            onClick={() => setShowKey((v) => !v)}
            title={showKey ? t("Masquer") : t("Afficher")}
          >
            👁
          </button>
        </div>
        {configured && (
          <p className="field-hint">
            {t("Clé enregistrée :")} <code>{hint}</code>. {t("Le serveur ne la renvoie jamais ; laissez le champ vide pour la conserver.")}
          </p>
        )}
        {provider === "openai" && (
          <p className="field-hint">
            {t("Format")} sk-proj-… —{" "}
            <a
              href="https://platform.openai.com/api-keys"
              target="_blank"
              rel="noopener noreferrer"
            >
              platform.openai.com
            </a>
          </p>
        )}
        {provider === "anthropic" && (
          <p className="field-hint">
            {t("Format")} sk-ant-… —{" "}
            <a
              href="https://console.anthropic.com/settings/keys"
              target="_blank"
              rel="noopener noreferrer"
            >
              console.anthropic.com
            </a>
          </p>
        )}
        {isInfomaniak && (
          <p className="field-hint">
            {t("Jeton créé dans le Manager Infomaniak avec le scope")}{" "}
            <code>ai-tools</code>.
          </p>
        )}
      </label>

      {isInfomaniak && (
        <label className="field" style={{ marginTop: 16 }}>
          <span>Product ID AI Tools</span>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              type="text"
              value={productId}
              onChange={(e) => setProductId(e.target.value)}
              placeholder="101112"
              inputMode="numeric"
              style={{ flex: 1 }}
            />
            <button
              className="btn btn-outline"
              onClick={detectProduct}
              disabled={busy !== null || (!apiKey.trim() && !configured)}
              title={
                apiKey.trim() || configured
                  ? t("Lire le product ID depuis /1/ai")
                  : t("Saisissez d'abord la clé API")
              }
              style={{ whiteSpace: "nowrap" }}
            >
              {busy === "detect" ? "…" : `🔍 ${t("Détecter")}`}
            </button>
          </div>
          {products.length > 1 && (
            <select
              value={productId}
              onChange={(e) => setProductId(e.target.value)}
              style={{ marginTop: 8 }}
            >
              <option value="">{t("— choisir un produit —")}</option>
              {products.map((p) => (
                <option key={p.product_id} value={p.product_id}>
                  {p.name ? `${p.name} (${p.product_id})` : p.product_id}
                </option>
              ))}
            </select>
          )}
          <p className="field-hint">
            {t("L'URL appelée en découle :")}{" "}
            <code>
              api.infomaniak.com/2/ai/{productId || "{product_id}"}/openai/v1
            </code>
          </p>
        </label>
      )}

      <label className="field" style={{ marginTop: 16 }}>
        <span style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <span>{t("Modèle")}</span>
          <button
            type="button"
            onClick={loadModels}
            disabled={busy !== null || (!configured && !apiKey.trim())}
            style={{
              background: "none",
              border: "none",
              color: "var(--accent)",
              cursor: busy === null ? "pointer" : "not-allowed",
              fontSize: 12,
              padding: 0,
            }}
            title={t("Interroger le catalogue du fournisseur")}
          >
            {busy === "models" ? "…" : `↻ ${t("Charger les modèles")}`}
          </button>
        </span>
        <select
          value={modelIsCustom ? "__custom__" : model}
          onChange={(e) => setModel(e.target.value === "__custom__" ? "" : e.target.value)}
        >
          <option value="">{t("— aucun —")}</option>
          {models.map((m) => (
            <option key={m.id} value={m.id}>
              {m.label}
              {m.max_input_tokens ? ` · ${Math.round(m.max_input_tokens / 1000)}k ctx` : ""}
              {m.beta ? " · beta" : ""}
              {m.kind && m.kind !== "llm" ? ` · ${m.kind}` : ""}
            </option>
          ))}
          <option value="__custom__">{t("Saisir manuellement…")}</option>
        </select>
        {modelIsCustom && (
          <input
            type="text"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            placeholder={t("nom-du-modèle")}
            style={{ marginTop: 8 }}
          />
        )}
        {models.length === 0 && (
          <p className="field-hint">
            {isInfomaniak
              ? t("Le catalogue Infomaniak dépend de votre compte : cliquez sur « Charger les modèles ».")
              : t("Aucun modèle chargé — cliquez sur « Charger les modèles ».")}
          </p>
        )}
        {models.some((m) => m.kind && m.kind !== "llm") && (
          <p className="field-hint">
            {t("Le catalogue contient aussi des modèles non conversationnels (image, audio…), signalés par leur type.")}
          </p>
        )}
      </label>

      <div className="grid grid-2" style={{ gap: 16, marginTop: 16 }}>
        <label className="field">
          <span>{t("Température ({value})", { value: temperature.toFixed(2) })}</span>
          <input
            type="range"
            min={0}
            max={1}
            step={0.05}
            value={temperature}
            onChange={(e) => setTemperature(Number(e.target.value))}
          />
        </label>
        <label className="field">
          <span>{t("Tokens max")}</span>
          <input
            type="number"
            min={1}
            max={32000}
            value={maxTokens}
            onChange={(e) => setMaxTokens(Number(e.target.value))}
          />
        </label>
      </div>

      <div className="grid grid-2" style={{ gap: 16, marginTop: 16 }}>
        <label className="field">
          <span>{t("Vecteurs de recherche")}</span>
          <select
            value={embeddingProvider}
            onChange={(e) => {
              setEmbeddingProvider(e.target.value);
              setEmbeddingModel(EMBEDDING_MODELS[e.target.value]?.[0] ?? "");
            }}
          >
            <option value="none">{t("Intégrés (sans réseau, pas de sens)")}</option>
            <option value="openai">OpenAI</option>
            <option value="infomaniak">Infomaniak</option>
          </select>
          <span className="field-hint">
            {t("Un modèle d'embeddings rapproche « salaire » et « paie » ; la clé du fournisseur ci-dessus est réutilisée. Rien n'est envoyé au fournisseur avant « Calculer les vecteurs ».")}
          </span>
        </label>
        {embeddingProvider !== "none" && (
          <label className="field">
            <span>{t("Modèle d'embeddings")}</span>
            <select value={embeddingModel} onChange={(e) => setEmbeddingModel(e.target.value)}>
              {embeddingChoices(embeddingProvider, embeddingModel).map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
            {/mini_?lm/i.test(embeddingModel) && (
              <span className="field-hint">
                {t("Gratuit, 128 tokens par texte : le nom et la description de chaque fiche, pas ses propriétés.")}
              </span>
            )}
          </label>
        )}
      </div>

      <div data-testid="vectors" style={{ marginTop: 12 }}>
        <p className="muted" style={{ margin: 0 }}>
          {vectors === null
            ? t("État des vecteurs inconnu.")
            : vectors.embedder.startsWith("hash-")
              ? t("Vecteurs intégrés : la recherche s'appuie sur les mots. Choisissez un fournisseur, appliquez, puis calculez.")
              : t("{n} fiches sur {total} ont un vecteur de {model}.", { n: vectors.embedded, total: vectors.sheets, model: vectors.embedder.split("@")[0] ?? vectors.embedder })}
        </p>
        {vrunning && vjob && (
          <>
            <ThinBar done={vjob.progress} total={vjob.total} label={t("Calcul des vecteurs")} />
            <p className="muted" style={{ marginTop: 4 }}>
              {t("{n} / {total} fiches", { n: vjob.progress, total: vjob.total ?? "?" })}{" "}
              <button type="button" className="btn-ghost" onClick={() => void cancelJob(vjob.id)}>
                {t("Arrêter")}
              </button>
            </p>
          </>
        )}
        {vjob?.status === "failed" && <div className="error-banner">{vjob.message}</div>}
        {vjob?.status === "cancelled" && (
          <p className="muted">{t("Calcul arrêté : les fiches déjà traitées gardent leur vecteur.")}</p>
        )}
        <div style={{ display: "flex", gap: 8, marginTop: 8, alignItems: "center" }}>
          <button
            type="button"
            className="btn"
            disabled={embeddingProvider === "none" || vbusy}
            onClick={() => void probeEmbeddings()}
          >
            {t("Tester les embeddings")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={embeddingProvider === "none" || vbusy || vrunning || vectorsDirty}
            onClick={() => void computeVectors()}
          >
            {vrunning ? t("Calcul en cours…") : t("Calculer les vecteurs")}
          </button>
        </div>
        {vectorsDirty && embeddingProvider !== "none" && (
          <p className="field-hint">{t("Appliquez d'abord la configuration : le calcul utilise le fournisseur et le modèle enregistrés.")}</p>
        )}
        {vnote && (
          <div className={vnote.ok ? "success-banner" : "error-banner"} style={{ marginTop: 8 }}>
            {vnote.text}
          </div>
        )}
      </div>

      <div style={{ marginTop: 16 }}>
        <button
          type="button"
          onClick={() => setShowAdvanced((v) => !v)}
          style={{
            background: "none",
            border: "none",
            color: "var(--muted)",
            cursor: "pointer",
            fontSize: 13,
            padding: 0,
          }}
        >
          {showAdvanced ? "▾" : "▸"} {t("Avancé — URL de base")}
        </button>
        {showAdvanced && (
          <label className="field" style={{ marginTop: 8 }}>
            <span>{t("URL de base (laisser vide sauf proxy / préproduction)")}</span>
            <input
              type="text"
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder={
                isInfomaniak ? t("(déduite du product ID)") : t("(URL par défaut du fournisseur)")
              }
            />
            <p className="field-hint">
              {t("Le segment")} <code>/v1</code> {t("est ajouté seulement s'il manque : les deux écritures d'une URL fonctionnent.")}
            </p>
          </label>
        )}
      </div>

      <div style={{ display: "flex", gap: 8, marginTop: 20 }}>
        <button
          className="btn btn-primary"
          onClick={applyConfig}
          disabled={busy !== null}
          style={{ flex: 1, padding: 12 }}
        >
          {busy === "save" ? t("Application…") : `✓ ${t("Appliquer")}`}
        </button>
        <button
          className="btn btn-outline"
          onClick={testConnection}
          disabled={busy !== null}
          style={{ flex: 1, padding: 12 }}
        >
          {busy === "test" ? t("Test…") : `✦ ${t("Tester {provider}", { provider: providerLabel })}`}
        </button>
      </div>
      <p className="field-hint" style={{ marginTop: 8 }}>
        {t("« Détecter », « Charger les modèles » et « Tester » utilisent les valeurs saisies sans les enregistrer. Seul « Appliquer » écrit la configuration.")}
      </p>
      {msg && (
        <div
          className={
            msg.kind === "ok" ? "success-banner" : msg.kind === "warn" ? "warn-banner" : "error-banner"
          }
          style={{ marginTop: 12 }}
        >
          {msg.text}
        </div>
      )}
    </Card>
  );
}

// -- OCR section ------------------------------------------------------------

interface OcrSectionProps {
  settings: ServerSettings;
  onPatch: (patch: NonNullable<Parameters<typeof patchSettings>[0]["ocr"]>) => Promise<void> | void;
}

function OcrSection({ settings, onPatch }: OcrSectionProps) {
  const ocr = settings.ocr;
  const [status, setStatus] = useState<OcrStatus | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    getOcrStatus().then(setStatus).catch(() => setStatus(null));
  }, [ocr.google_api_key_hint]);

  const saveKey = async () => {
    if (!apiKey.trim()) return;
    setSaving(true);
    try {
      await onPatch({ google_api_key: apiKey.trim() });
      setApiKey("");
    } finally {
      setSaving(false);
    }
  };

  const tessAvail = status?.tesseract.available ?? false;
  const gsAvail = status?.tesseract.ghostscript_available ?? false;
  const googleConfigured = status?.google_vision.configured ?? Boolean(ocr.google_api_key_hint);

  return (
    <Card
      title={
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
          <span style={{ color: "var(--accent)" }}>👁</span>
          {t("Moteur OCR")}
        </span>
      }
      subtitle={t("Sélectionnez le moteur de reconnaissance optique de caractères")}
    >
      <label className="field">
        <span>{t("Fournisseur OCR principal")}</span>
        <select
          value={ocr.provider}
          onChange={(e) => onPatch({ provider: e.target.value })}
        >
          <option value="tesseract">{t("Tesseract (local — gratuit)")}</option>
          <option value="google_vision">Google Cloud Vision</option>
        </select>
      </label>

      <div className="grid grid-2" style={{ gap: 16, marginTop: 16 }}>
        <div
          style={{
            border: "1px solid var(--border)",
            borderRadius: "var(--radius-sm)",
            padding: 14,
            background: "var(--panel-2)",
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <strong>{t("Tesseract (local)")}</strong>
            <span className={tessAvail ? "badge badge-success" : "badge badge-warn"}>
              {tessAvail ? `⊘ ${t("Disponible")}` : `⚠ ${t("Indisponible")}`}
            </span>
          </div>
          <div style={{ marginTop: 8, fontSize: 13, color: "var(--muted)", display: "flex", flexDirection: "column", gap: 2 }}>
            <span>ocrmypdf: {status?.tesseract.ocrmypdf_version ?? "—"}</span>
            <span>Tesseract: {tessAvail ? "✓" : "✕"}</span>
            <span>Ghostscript: {gsAvail ? "✓" : "✕"}</span>
          </div>
        </div>

        <div
          style={{
            border: "1px solid var(--border)",
            borderRadius: "var(--radius-sm)",
            padding: 14,
            background: "var(--panel-2)",
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <strong>Google Cloud Vision</strong>
            <span className={googleConfigured ? "badge badge-success" : "badge badge-warn"}>
              {googleConfigured ? `⊘ ${t("Configuré")}` : t("Non configuré")}
            </span>
          </div>
          <div style={{ marginTop: 8, fontSize: 13, color: "var(--muted)" }}>
            {t("Auth : clé d'API")} {ocr.google_api_key_hint && (<code style={{ marginLeft: 6 }}>{ocr.google_api_key_hint}</code>)}
          </div>
        </div>
      </div>

      <div
        style={{
          marginTop: 16,
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 16,
          padding: "12px 14px",
          background: "var(--panel-2)",
          border: "1px solid var(--border)",
          borderRadius: "var(--radius-sm)",
        }}
      >
        <div>
          <div style={{ fontWeight: 600 }}>{t("Bascule automatique")}</div>
          <div style={{ fontSize: 13, color: "var(--muted)" }}>
            {t("Si le moteur principal échoue ou produit un résultat insuffisant, basculer automatiquement sur l'autre moteur.")}
          </div>
        </div>
        <label style={{ position: "relative", display: "inline-block", width: 44, height: 24 }}>
          <input
            type="checkbox"
            checked={ocr.auto_fallback}
            onChange={(e) => onPatch({ auto_fallback: e.target.checked })}
            style={{ opacity: 0, width: 0, height: 0 }}
          />
          <span
            style={{
              position: "absolute",
              inset: 0,
              background: ocr.auto_fallback ? "var(--success, #10b981)" : "#cbd5e1",
              borderRadius: 999,
              transition: "background .15s",
              cursor: "pointer",
            }}
          />
          <span
            style={{
              position: "absolute",
              top: 2,
              left: ocr.auto_fallback ? 22 : 2,
              width: 20,
              height: 20,
              background: "#fff",
              borderRadius: "50%",
              transition: "left .15s",
              boxShadow: "0 1px 2px rgba(0,0,0,.2)",
              pointerEvents: "none",
            }}
          />
        </label>
      </div>

      <label className="field" style={{ marginTop: 16 }}>
        <span>{t("Seuil minimum de texte (caractères)")}</span>
        <input
          type="number"
          min={0}
          max={10000}
          value={ocr.min_text_threshold}
          onChange={(e) => onPatch({ min_text_threshold: Number(e.target.value) })}
        />
        <p className="field-hint">
          {t("Si l'OCR retourne moins de {n} caractères, la bascule est déclenchée.", { n: ocr.min_text_threshold })}
        </p>
      </label>

      <label className="field" style={{ marginTop: 16 }}>
        <span>{t("Langues OCR (Tesseract)")}</span>
        <input
          type="text"
          value={ocr.tesseract_languages}
          onChange={(e) => onPatch({ tesseract_languages: e.target.value })}
          placeholder="fra+deu+eng"
        />
        <p className="field-hint">
          {t("Codes ISO 639-2 séparés par")} <code>+</code> ({t("ex.")} <code>fra+deu+eng</code>). {t("Les packs correspondants doivent être installés.")}
        </p>
      </label>

      <label className="field" style={{ marginTop: 16 }}>
        <span>{t("Clé API Google Cloud Vision")}</span>
        <div style={{ display: "flex", gap: 8 }}>
          <div className="key-field-wrapper" style={{ flex: 1 }}>
            <input
              type={showKey ? "text" : "password"}
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              placeholder={googleConfigured ? "••••••••••" : "AIza…"}
              autoComplete="off"
              spellCheck={false}
            />
            <button
              type="button"
              className="key-toggle-btn"
              onClick={() => setShowKey((v) => !v)}
              title={showKey ? t("Masquer") : t("Afficher")}
            >👁</button>
          </div>
          <button
            className="btn btn-primary"
            onClick={saveKey}
            disabled={saving || !apiKey.trim()}
            style={{ whiteSpace: "nowrap" }}
          >
            {saving ? t("Sauvegarde…") : `💾 ${t("Sauvegarder")}`}
          </button>
        </div>
      </label>
    </Card>
  );
}

interface KeyFieldProps {
  label: string;
  value: string;
  onChange: (v: string) => void;
  show: boolean;
  onToggle: () => void;
  placeholder?: string;
}

function KeyField({ label, value, onChange, show, onToggle, placeholder }: KeyFieldProps) {
  return (
    <label className="field">
      {label && <span>{label}</span>}
      <div className="key-field-wrapper">
        <input
          type={show ? "text" : "password"}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={placeholder}
          autoComplete="off"
          spellCheck={false}
        />
        <button
          type="button"
          className="key-toggle-btn"
          onClick={onToggle}
          aria-label={show ? t("Masquer la clé") : t("Afficher la clé")}
          title={show ? t("Masquer") : t("Afficher")}
        >
          👁
        </button>
      </div>
    </label>
  );
}

function FeedbackListPanel() {
  const [items, setItems] = useState<Feedback[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Feedback | null>(null);

  const reload = () => {
    listFeedbacks()
      .then((v) => setItems(v))
      .catch((e) => setError(e instanceof Error ? e.message : String(e)));
  };

  useEffect(() => { reload(); }, []);

  const remove = async (id: number) => {
    try {
      await deleteFeedback(id);
      if (selected?.id === id) setSelected(null);
      reload();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const kindBadge = (k: string) => {
    const map: Record<string, { bg: string; fg: string; label: string }> = {
      bug:         { bg: "#fde7e9", fg: "#b3261e", label: "🐞 Bug" },
      error:       { bg: "#fff4e0", fg: "#8a5a00", label: `⚠ ${t("Erreur")}` },
      evolution:   { bg: "#e1ecff", fg: "#1f4ba8", label: `✦ ${t("Évolution")}` },
      improvement: { bg: "#e3f6e8", fg: "#1f7a3a", label: `💡 ${t("Amélioration")}` },
    };
    const m = map[k] ?? { bg: "#eee", fg: "#444", label: k };
    return (
      <span style={{
        background: m.bg, color: m.fg, padding: "2px 8px",
        borderRadius: 999, fontSize: 12, whiteSpace: "nowrap",
      }}>{m.label}</span>
    );
  };

  return (
    <Card title={t("Feedback reçus")} subtitle={t("Bugs, suggestions et améliorations envoyés depuis l'application.")}>
      {error && <div className="error-banner">{error}</div>}
      {!items ? (
        <div className="empty">{t("Chargement…")}</div>
      ) : items.length === 0 ? (
        <div className="empty">{t("Aucun feedback pour l'instant.")}</div>
      ) : (
        <div style={{ display: "grid", gridTemplateColumns: selected ? "1fr 1fr" : "1fr", gap: 16 }}>
          <div>
            <table style={{ width: "100%", borderCollapse: "collapse" }}>
              <thead>
                <tr style={{ textAlign: "left", borderBottom: "1px solid var(--border)" }}>
                  <th style={{ padding: 8 }}>{t("Type")}</th>
                  <th style={{ padding: 8 }}>{t("Titre")}</th>
                  <th style={{ padding: 8 }}>{t("Date")}</th>
                  <th style={{ padding: 8 }} />
                </tr>
              </thead>
              <tbody>
                {items.map((f) => (
                  <tr
                    key={f.id}
                    style={{
                      borderBottom: "1px solid var(--border)",
                      cursor: "pointer",
                      background: selected?.id === f.id ? "var(--panel-2)" : "transparent",
                    }}
                    onClick={() => setSelected(f)}
                  >
                    <td style={{ padding: 8 }}>{kindBadge(f.kind)}</td>
                    <td style={{ padding: 8 }}>{f.title}</td>
                    <td style={{ padding: 8, color: "var(--muted)", fontSize: 12 }}>
                      {new Date(f.created_at * 1000).toLocaleString()}
                    </td>
                    <td style={{ padding: 8 }}>
                      <button
                        className="btn btn-ghost"
                        onClick={(e) => { e.stopPropagation(); remove(f.id); }}
                        title={t("Supprimer")}
                      >🗑</button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {selected && (
            <div style={{ borderLeft: "1px solid var(--border)", paddingLeft: 16 }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <h3 style={{ margin: 0 }}>{selected.title}</h3>
                <button className="icon-btn" onClick={() => setSelected(null)}>×</button>
              </div>
              <div style={{ marginTop: 8, display: "flex", gap: 8, alignItems: "center" }}>
                {kindBadge(selected.kind)}
                <span style={{ color: "var(--muted)", fontSize: 12 }}>
                  {new Date(selected.created_at * 1000).toLocaleString()}
                </span>
              </div>
              {selected.description && (
                <p style={{ whiteSpace: "pre-wrap", marginTop: 12 }}>{selected.description}</p>
              )}
              {selected.url && (
                <p style={{ fontSize: 12, color: "var(--muted)" }}>
                  {t("URL :")} <code>{selected.url}</code>
                </p>
              )}
              {selected.user_agent && (
                <p style={{ fontSize: 12, color: "var(--muted)" }}>
                  User-Agent : <code>{selected.user_agent}</code>
                </p>
              )}
              {selected.screenshot && (
                <div style={{ marginTop: 12 }}>
                  <div style={{ fontWeight: 600, marginBottom: 4 }}>{t("Capture d'écran")}</div>
                  <img
                    src={selected.screenshot}
                    alt={t("capture d'écran")}
                    style={{ maxWidth: "100%", border: "1px solid var(--border)", borderRadius: 6 }}
                  />
                </div>
              )}
              {selected.frontend_logs && (
                <details style={{ marginTop: 12 }}>
                  <summary>{t("Logs frontend ({n} lignes)", { n: selected.frontend_logs.split("\n").length })}</summary>
                  <pre style={{ maxHeight: 240, overflow: "auto", background: "var(--panel-2)", padding: 8, fontSize: 11 }}>
                    {selected.frontend_logs}
                  </pre>
                </details>
              )}
              {selected.backend_logs && (
                <details style={{ marginTop: 8 }}>
                  <summary>{t("Logs backend ({n} lignes)", { n: selected.backend_logs.split("\n").length })}</summary>
                  <pre style={{ maxHeight: 240, overflow: "auto", background: "var(--panel-2)", padding: 8, fontSize: 11 }}>
                    {selected.backend_logs}
                  </pre>
                </details>
              )}
            </div>
          )}
        </div>
      )}
    </Card>
  );
}
