// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// "Types du modèle": the concept, relation, rule and action types of the
// data model, listed one by one so the owner can view, edit, add and delete
// them — the reason a deletion is impossible shows on hover. Every
// change rebuilds the whole ontology (immutable copy) and saves it with
// `replaceOntology`; the server stays the final judge and its refusal is shown.

import { useEffect, useState } from "react";
import Card from "./Card";
// @ts-expect-error JSX module
import { useConfirm } from "./ConfirmDialog.jsx";
import { listActions, listConcepts, listRules, replaceOntology, type ActionTypeDef, type ConceptTypeDef, type Ontology, type RelationTypeDef, type RuleTypeDef } from "../api";
import { t } from "../lib/i18n";

interface Props {
  ontology: Ontology | null;
  onChanged: () => unknown;
}

/** The server's `Cardinality` enum, spelled as in the ready-made models. */
const CARDINALITIES = ["ManyToMany", "ManyToOne", "OneToMany", "OneToOne"];
// ponytail: sheet counts are fetched for the first 100 types only; page them if models grow past that.
const COUNT_CAP = 100;

type Kind = "concept" | "relation" | "rule" | "action";
interface Form {
  kind: Kind;
  /** `null` while adding a new type. */
  editing: string | null;
  name: string;
  description: string;
  parent: string;
  properties: string;
  domain: string;
  range: string;
  cardinality: string;
  when: string;
  then: string;
  appliesTo: string;
  strict: boolean;
  subject: string;
  object: string;
  parameters: string;
  effect: string;
}

const list = (s: string): string[] => s.split(",").map((x) => x.trim()).filter(Boolean);

const propList = (p: ConceptTypeDef["properties"]): string[] =>
  Array.isArray(p) ? p : p ? Object.keys(p) : [];

const matches = (q: string, name: string, description?: string | null) =>
  !q || `${name} ${description ?? ""}`.toLowerCase().includes(q.toLowerCase());

export default function ModelTypes({ ontology, onChanged }: Props) {
  const confirm = useConfirm();
  const [tab, setTab] = useState<Kind>("concept");
  const [query, setQuery] = useState("");
  const [counts, setCounts] = useState<Record<string, number | null>>({});
  /** Rules and actions by type (`rule:x`, `action:y`); null while unknown. */
  const [uses, setUses] = useState<Record<string, number | null>>({});
  const [form, setForm] = useState<Form | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const ct = ontology?.concept_types ?? {};
  const rt = ontology?.relation_types ?? {};
  const typeNames = Object.keys(ct).sort((a, b) => a.localeCompare(b));
  const relNames = Object.keys(rt).sort((a, b) => a.localeCompare(b));
  const rtypes = ontology?.rule_types ?? {};
  const atypes = ontology?.action_types ?? {};
  const ruleNames = Object.keys(rtypes).sort((a, b) => a.localeCompare(b));
  const actNames = Object.keys(atypes).sort((a, b) => a.localeCompare(b));
  const countKey = typeNames.join("\n");
  const useKey = [...ruleNames, ...actNames].join("\n");

  useEffect(() => {
    let live = true;
    const names = countKey ? countKey.split("\n") : [];
    // Beyond the cap the count is unknown (`null`), not loading.
    setCounts(Object.fromEntries(names.slice(COUNT_CAP).map((ty) => [ty, null])));
    names.slice(0, COUNT_CAP).forEach((type) =>
      listConcepts({ type, limit: 1, include_subtypes: false })
        .then((r) => r.total, () => null)
        .then((n) => live && setCounts((c) => ({ ...c, [type]: n }))),
    );
    return () => {
      live = false;
    };
  }, [countKey]);

  useEffect(() => {
    if (!useKey) return;
    let live = true;
    // shortcut: every rule and action is listed to count them by type, as the Rules page does; page it when they grow past a few thousand.
    void Promise.all([listRules().catch(() => null), listActions().catch(() => null)]).then(([rules, acts]) => {
      if (!live) return;
      const n: Record<string, number | null> = {};
      for (const r of useKey.split("\n")) {
        if (r in rtypes) n[`rule:${r}`] = rules ? rules.filter((x) => x.rule_type === r).length : null;
        else n[`action:${r}`] = acts ? acts.filter((x) => x.action_type === r).length : null;
      }
      setUses(n);
    });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [useKey]);

  if (!ontology) return null;

  const save = async (next: Ontology) => {
    setError(null);
    setBusy(true);
    try {
      await replaceOntology(next);
      setForm(null);
      await onChanged();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  /** True when `ty` is `anc` or one of its descendants (a parent there would make a cycle). */
  const isUnder = (ty: string, anc: string) => {
    for (let p: string | null | undefined = ty, i = 0; p && i < 64; p = ct[p]?.parent, i++) if (p === anc) return true;
    return false;
  };

  const blockers = (ty: string): string[] => {
    const out: string[] = [];
    const n = counts[ty];
    if (n) out.push(t("{n} fiche(s) de ce type : supprimez-les ou changez leur type d'abord", { n }));
    const rels = relNames.filter((r) => rt[r].domain === ty || rt[r].range === ty);
    if (rels.length) out.push(t("utilisé par le(s) type(s) de lien : {list}", { list: rels.join(", ") }));
    const kids = typeNames.filter((c) => ct[c].parent === ty);
    if (kids.length) out.push(t("parent de : {list}", { list: kids.join(", ") }));
    const rules = Object.values(ontology?.rule_types ?? {}).filter((r) => r.applies_to?.includes(ty)).map((r) => r.name);
    if (rules.length) out.push(t("visé par le(s) type(s) de règle : {list}", { list: rules.join(", ") }));
    const acts = Object.values(ontology?.action_types ?? {}).filter((a) => a.subject === ty || a.object === ty).map((a) => a.name);
    if (acts.length) out.push(t("visé par le(s) type(s) d'action : {list}", { list: acts.join(", ") }));
    return out;
  };

  /** Rules or actions still of this type: the one reason their type stays. */
  const useBlockers = (kind: "rule" | "action", name: string): string[] => {
    const n = uses[`${kind}:${name}`];
    if (!n) return [];
    return [kind === "rule" ? t("{n} règle(s) de ce type : supprimez-les d'abord", { n }) : t("{n} action(s) de ce type : supprimez-les d'abord", { n })];
  };

  const openForm = (kind: Kind, name: string | null) => {
    setError(null);
    const c = name && kind === "concept" ? ct[name] : null;
    const r = name && kind === "relation" ? rt[name] : null;
    const ru = name && kind === "rule" ? rtypes[name] : null;
    const ac = name && kind === "action" ? atypes[name] : null;
    setForm({
      kind,
      editing: name,
      name: name ?? "",
      description: (c?.description ?? r?.description ?? ru?.description ?? ac?.description) || "",
      when: ru?.when ?? "",
      then: ru?.then ?? "",
      appliesTo: (ru?.applies_to ?? []).join(", "),
      strict: ru?.strict ?? false,
      subject: ac?.subject ?? typeNames[0] ?? "",
      object: ac?.object ?? "",
      parameters: (ac?.parameters ?? []).join(", "),
      effect: ac?.effect ?? "",
      parent: c?.parent ?? "",
      properties: propList(c?.properties).join(", "),
      domain: r?.domain ?? typeNames[0] ?? "",
      range: r?.range ?? typeNames[0] ?? "",
      cardinality: r?.cardinality ?? "ManyToMany",
    });
  };

  const submit = () => {
    if (!form) return;
    const name = form.editing ?? form.name.trim();
    const pool = { concept: ct, relation: rt, rule: rtypes, action: atypes }[form.kind];
    if (!name) return setError(t("Le nom est obligatoire."));
    if (!form.editing && name in pool) return setError(t("Le nom « {name} » est déjà pris.", { name }));
    const description = form.description.trim();
    if (form.kind === "concept") {
      const properties = list(form.properties);
      const def: ConceptTypeDef = {
        ...(ct[name] ?? {}),
        name,
        description,
        parent: form.parent || null,
        // An emptied list keeps a closed type closed ([]); only a type that
        // was open (null) stays open.
        properties: properties.length ? properties : ct[name]?.properties === null || ct[name]?.properties === undefined ? null : [],
      };
      save({ ...ontology, concept_types: { ...ct, [name]: def } });
    } else if (form.kind === "rule") {
      const def: RuleTypeDef = { ...(rtypes[name] ?? {}), name, description, when: form.when.trim(), then: form.then.trim(), applies_to: list(form.appliesTo), strict: form.strict };
      save({ ...ontology, rule_types: { ...rtypes, [name]: def } });
    } else if (form.kind === "action") {
      const def: ActionTypeDef = { ...(atypes[name] ?? {}), name, description, subject: form.subject, object: form.object || null, parameters: list(form.parameters), effect: form.effect.trim() };
      save({ ...ontology, action_types: { ...atypes, [name]: def } });
    } else {
      const def: RelationTypeDef = {
        ...(rt[name] ?? {}),
        symmetric: rt[name]?.symmetric ?? false,
        name,
        domain: form.domain,
        range: form.range,
        cardinality: form.cardinality,
        description,
      };
      save({ ...ontology, relation_types: { ...rt, [name]: def } });
    }
  };

  const remove = async (kind: Kind, name: string) => {
    const ok = await confirm({
      title: { concept: t("Supprimer ce type de fiche ?"), relation: t("Supprimer ce type de lien ?"), rule: t("Supprimer ce type de règle ?"), action: t("Supprimer ce type d'action ?") }[kind],
      message: t("« {name} » sera retiré du modèle de données.", { name }),
      confirmLabel: t("Supprimer"),
      danger: true,
    });
    if (!ok) return;
    if (kind === "relation") {
      const { [name]: _gone, ...rest } = rt;
      return save({ ...ontology, relation_types: rest });
    }
    if (kind === "rule") {
      const { [name]: _gone, ...rest } = rtypes;
      return save({ ...ontology, rule_types: rest });
    }
    if (kind === "action") {
      const { [name]: _gone, ...rest } = atypes;
      return save({ ...ontology, action_types: rest });
    }
    const rest: Record<string, ConceptTypeDef> = {};
    for (const [k, v] of Object.entries(ct)) {
      if (k === name) continue;
      // A dropped type cannot stay listed as disjoint from another.
      rest[k] = v.disjoint_with?.includes(name) ? { ...v, disjoint_with: v.disjoint_with.filter((d) => d !== name) } : v;
    }
    save({ ...ontology, concept_types: rest });
  };

  const set = (patch: Partial<Form>) => setForm((f) => f && { ...f, ...patch });
  const typeOptions = (exclude?: (ty: string) => boolean) =>
    typeNames.filter((ty) => !exclude?.(ty)).map((ty) => <option key={ty} value={ty}>{ty}</option>);
  const field = { display: "flex", flexDirection: "column", gap: 4, fontSize: 12 } as const;

  const formView = form && (
    <div style={{ border: "1px solid var(--border, #e2e8f0)", borderRadius: 8, padding: 12, margin: "8px 0", display: "grid", gap: 8 }}>
      <strong style={{ fontSize: 13 }}>
        {form.editing
          ? {
              concept: t("Modifier le type de fiche « {name} »", { name: form.editing }),
              relation: t("Modifier le type de lien « {name} »", { name: form.editing }),
              rule: t("Modifier le type de règle « {name} »", { name: form.editing }),
              action: t("Modifier le type d'action « {name} »", { name: form.editing }),
            }[form.kind]
          : { concept: t("Nouveau type de fiche"), relation: t("Nouveau type de lien"), rule: t("Nouveau type de règle"), action: t("Nouveau type d'action") }[form.kind]}
      </strong>
      <label style={field}>
        {t("Nom")}
        <input value={form.name} readOnly={!!form.editing} onChange={(e) => set({ name: e.target.value })} />
        {form.editing && (
          <span className="muted">{t("Le nom ne peut pas être changé : les fiches et les liens existants y sont rattachés.")}</span>
        )}
      </label>
      <label style={field}>
        {t("Description")}
        <input value={form.description} onChange={(e) => set({ description: e.target.value })} />
      </label>
      {form.kind === "concept" ? (
        <>
          <label style={field}>
            {t("Parent")}
            <select value={form.parent} onChange={(e) => set({ parent: e.target.value })}>
              <option value="">{t("(aucun)")}</option>
              {typeOptions((ty) => !!form.editing && isUnder(ty, form.editing))}
            </select>
          </label>
          <label style={field}>
            {t("Propriétés (séparées par des virgules)")}
            <input value={form.properties} onChange={(e) => set({ properties: e.target.value })} />
          </label>
        </>
      ) : form.kind === "rule" ? (
        <>
          <label style={field}>
            {t("Quand")}
            <input value={form.when} onChange={(e) => set({ when: e.target.value })} />
          </label>
          <label style={field}>
            {t("Alors")}
            <input value={form.then} onChange={(e) => set({ then: e.target.value })} />
          </label>
          <label style={field}>
            {t("S'applique aux types de fiche (séparés par des virgules)")}
            <input value={form.appliesTo} onChange={(e) => set({ appliesTo: e.target.value })} />
          </label>
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 12 }}>
            <input type="checkbox" checked={form.strict} onChange={(e) => set({ strict: e.target.checked })} />
            {t("Stricte")}
          </label>
        </>
      ) : form.kind === "action" ? (
        <>
          <label style={field}>
            {t("Sujet (type de fiche)")}
            <select value={form.subject} onChange={(e) => set({ subject: e.target.value })}>{typeOptions()}</select>
          </label>
          <label style={field}>
            {t("Objet (type de fiche)")}
            <select value={form.object} onChange={(e) => set({ object: e.target.value })}>
              <option value="">{t("(aucun)")}</option>
              {typeOptions()}
            </select>
          </label>
          <label style={field}>
            {t("Paramètres (séparés par des virgules)")}
            <input value={form.parameters} onChange={(e) => set({ parameters: e.target.value })} />
          </label>
          <label style={field}>
            {t("Effet")}
            <input value={form.effect} onChange={(e) => set({ effect: e.target.value })} />
          </label>
        </>
      ) : (
        <>
          <label style={field}>
            {t("De (type de fiche)")}
            <select value={form.domain} onChange={(e) => set({ domain: e.target.value })}>{typeOptions()}</select>
          </label>
          <label style={field}>
            {t("Vers (type de fiche)")}
            <select value={form.range} onChange={(e) => set({ range: e.target.value })}>{typeOptions()}</select>
          </label>
          <label style={field}>
            {t("Cardinalité")}
            <select value={form.cardinality} onChange={(e) => set({ cardinality: e.target.value })}>
              {CARDINALITIES.map((c) => <option key={c} value={c}>{c}</option>)}
            </select>
          </label>
        </>
      )}
      <div style={{ display: "flex", gap: 8 }}>
        <button className="btn-primary" onClick={submit} disabled={busy}>{t("Enregistrer")}</button>
        <button className="btn-ghost" onClick={() => setForm(null)} disabled={busy}>{t("Annuler")}</button>
      </div>
    </div>
  );

  const actions = (kind: Kind, name: string, blocked: string[] = []) => (
    <td style={{ whiteSpace: "nowrap" }}>
      <button className="btn-ghost" onClick={() => openForm(kind, name)} disabled={busy}>{t("Modifier")}</button>{" "}
      {/* The title sits on a span: a disabled button gets no hover in Firefox. */}
      <span title={blocked.length ? t("Suppression impossible : {list}", { list: blocked.join(" · ") }) : undefined}>
        <button className="btn-ghost" onClick={() => remove(kind, name)} disabled={busy || blocked.length > 0}>
          {t("Supprimer")}
        </button>
      </span>
    </td>
  );

  const shownTypes = typeNames.filter((ty) => matches(query, ty, ct[ty].description));
  const shownRels = relNames.filter((r) => matches(query, r, rt[r].description));
  const shownRules = ruleNames.filter((r) => matches(query, r, rtypes[r].description));
  const shownActs = actNames.filter((a) => matches(query, a, atypes[a].description));
  const shown = { concept: shownTypes, relation: shownRels, rule: shownRules, action: shownActs }[tab];

  return (
    <Card title={t("Types du modèle")} style={{ marginBottom: 16 }}>
      {error && <div className="error-banner" role="alert">{error}</div>}
      {typeNames.length + relNames.length === 0 && (
        <p className="muted">
          {t("Aucun type pour l'instant : installez un modèle prêt à l'emploi depuis l'accueil, ou générez-en un depuis Importer › Modèle de données.")}
        </p>
      )}
      <div role="tablist" style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap", marginBottom: 8 }}>
        {(["concept", "relation", "rule", "action"] as const).map((k) => (
          <button
            key={k}
            role="tab"
            aria-selected={tab === k}
            className={tab === k ? "btn-primary" : "btn-outline"}
            onClick={() => { setTab(k); setForm(null); }}
          >
            {{
              concept: t("Types de fiche ({n})", { n: typeNames.length }),
              relation: t("Types de lien ({n})", { n: relNames.length }),
              rule: t("Types de règle ({n})", { n: ruleNames.length }),
              action: t("Types d'action ({n})", { n: actNames.length }),
            }[k]}
          </button>
        ))}
        <input
          type="search"
          placeholder={t("Rechercher par nom ou description")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          style={{ flex: 1, minWidth: 160 }}
        />
        <button
          className="btn-outline"
          onClick={() => openForm(tab, null)}
          disabled={busy || ((tab === "relation" || tab === "action") && typeNames.length === 0)}
        >
          {{ concept: t("Ajouter un type de fiche"), relation: t("Ajouter un type de lien"), rule: t("Ajouter un type de règle"), action: t("Ajouter un type d'action") }[tab]}
        </button>
      </div>
      {formView}
      {shown.length === 0 ? (
        query && <p className="muted">{t("Aucun type ne correspond à « {query} ».", { query })}</p>
      ) : tab === "concept" ? (
        <table className="compact-table" style={{ width: "100%" }}>
          <thead>
            <tr><th>{t("Nom")}</th><th>{t("Description")}</th><th>{t("Parent")}</th><th>{t("Propriétés")}</th><th>{t("Fiches")}</th><th>{t("Actions")}</th></tr>
          </thead>
          <tbody>
            {shownTypes.map((ty) => {
              const props = propList(ct[ty].properties);
              const n = counts[ty];
              return (
                <tr key={ty}>
                  <td><strong>{ty}</strong></td>
                  <td className="muted">{ct[ty].description}</td>
                  <td>{ct[ty].parent ?? ""}</td>
                  <td title={props.join(", ")}>{props.length || ""}</td>
                  <td>{n === undefined ? "…" : n === null ? "?" : n}</td>
                  {actions("concept", ty, blockers(ty))}
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : tab === "rule" ? (
        <table className="compact-table" style={{ width: "100%" }}>
          <thead>
            <tr><th>{t("Nom")}</th><th>{t("S'applique à")}</th><th>{t("Quand → Alors")}</th><th>{t("Stricte")}</th><th>{t("Description")}</th><th>{t("Règles")}</th><th>{t("Actions")}</th></tr>
          </thead>
          <tbody>
            {shownRules.map((r) => {
              const n = uses[`rule:${r}`];
              return (
                <tr key={r}>
                  <td><strong>{r}</strong></td>
                  <td>{(rtypes[r].applies_to ?? []).join(", ")}</td>
                  <td className="muted">{[rtypes[r].when, rtypes[r].then].filter(Boolean).join(" → ")}</td>
                  <td>{rtypes[r].strict ? "✓" : ""}</td>
                  <td className="muted">{rtypes[r].description}</td>
                  <td>{n === undefined ? "…" : n === null ? "?" : n}</td>
                  {actions("rule", r, useBlockers("rule", r))}
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : tab === "action" ? (
        <table className="compact-table" style={{ width: "100%" }}>
          <thead>
            <tr><th>{t("Nom")}</th><th>{t("Sujet → Objet")}</th><th>{t("Paramètres")}</th><th>{t("Effet")}</th><th>{t("Description")}</th><th>{t("Actions")}</th></tr>
          </thead>
          <tbody>
            {shownActs.map((a) => {
              const n = uses[`action:${a}`];
              return (
                <tr key={a}>
                  <td><strong>{a}</strong></td>
                  <td>{atypes[a].subject}{atypes[a].object ? ` → ${atypes[a].object}` : ""}</td>
                  <td>{(atypes[a].parameters ?? []).join(", ")}</td>
                  <td className="muted">{atypes[a].effect}</td>
                  <td className="muted">{atypes[a].description}</td>
                  <td>{n === undefined ? "…" : n === null ? "?" : n}</td>
                  {actions("action", a, useBlockers("action", a))}
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : (
        <table className="compact-table" style={{ width: "100%" }}>
          <thead>
            <tr><th>{t("Nom")}</th><th>{t("De → Vers")}</th><th>{t("Cardinalité")}</th><th>{t("Description")}</th><th>{t("Actions")}</th></tr>
          </thead>
          <tbody>
            {shownRels.map((r) => (
              <tr key={r}>
                <td><strong>{r}</strong></td>
                <td>{rt[r].domain} → {rt[r].range}</td>
                <td><span className="badge">{rt[r].cardinality}</span></td>
                <td className="muted">{rt[r].description}</td>
                {actions("relation", r)}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Card>
  );
}
