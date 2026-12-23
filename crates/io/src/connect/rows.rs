// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Rows into sheets: a [`Mapping`] says which column is the key, which
//! columns become properties and which foreign keys become links;
//! [`RowSource`] feeds the regular ingester with the records.

use std::collections::VecDeque;

use ahash::AHashMap;
use async_trait::async_trait;
use ontology_graph::{Concept, ConceptId, ConceptType, PropertyValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ResultSet;
use crate::ingest::{IngestError, Source};
use crate::record::Record;

/// A foreign key in the rows: the column's value names a sheet of
/// `target_type` (by its key), and the row's sheet gets a link to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationRule {
    pub column: String,
    pub relation_type: String,
    pub target_type: String,
    /// Create the target as a bare sheet when it is not there yet (the
    /// table it comes from may sync later, and fills it in).
    #[serde(default = "default_true")]
    pub create_target: bool,
}

fn default_true() -> bool {
    true
}

/// How a table becomes sheets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mapping {
    /// The concept type the rows become (declared if needed).
    pub concept_type: String,
    /// The column whose value is the sheet's identity (its name, unless
    /// `name_column` says otherwise); several, comma-separated, for a
    /// composite key, joined with `/` in the sheet's name.
    pub key_column: String,
    /// The column shown as the sheet's name; the key stays a property. A
    /// name two rows share gets the key after it, `name (key)`, on both:
    /// a sheet is one name of its type.
    pub name_column: Option<String>,
    /// The column that becomes the description.
    pub description_column: Option<String>,
    /// The column that dates the row (a ticket's date, a billed day): the
    /// sheet gets `date` as `YYYY-MM-DD`, which retrieval reads to put
    /// the most recent first among equals.
    pub date_column: Option<String>,
    /// Columns read at sync time for the links to the sheets their text
    /// names (a ticket's content and solution), never kept on the sheet:
    /// the prose stays in the source and is fetched live when cited.
    pub scan_columns: Vec<String>,
    /// The columns kept as properties; empty: every column.
    pub property_columns: Vec<String>,
    pub relations: Vec<RelationRule>,
    /// Storage domain of the type when it has to be declared.
    pub ns: Option<String>,
    /// Stamped on every sheet (`source = "<source>/<mapping>"`), so a
    /// later sync can tell its own sheets from the rest.
    pub source_tag: String,
}

/// A JSON cell as a property value; `Null` is no property.
pub fn property(v: &Value) -> Option<PropertyValue> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(PropertyValue::Bool(*b)),
        Value::Number(n) => n.as_f64().map(PropertyValue::Number),
        Value::String(s) => Some(PropertyValue::Text(s.clone())),
        other => Some(PropertyValue::Text(other.to_string())),
    }
}

/// A date as the sheet keeps it: `YYYY-MM-DD` from an ISO text (the time
/// part dropped) or from a day-first `12.03.2019`, `12/03/2019`,
/// `12-03-2019` as the French write; anything else as written, trimmed.
pub fn normalize_date(s: &str) -> String {
    let s = s.trim();
    let b = s.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    if digits(0..4)
        && b.get(4) == Some(&b'-')
        && digits(5..7)
        && b.get(7) == Some(&b'-')
        && digits(8..10)
    {
        return s[..10].to_string();
    }
    let head: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | '-'))
        .collect();
    let parts: Vec<&str> = head.split(['.', '/', '-']).collect();
    if let [d, m, y] = parts[..] {
        let num = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
        if y.len() == 4 && d.len() <= 2 && m.len() <= 2 && num(d) && num(m) && num(y) {
            return format!("{y}-{m:0>2}-{d:0>2}");
        }
    }
    s.to_string()
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The indexes of `spec`'s columns: one, or several comma-separated.
fn columns_of(rs: &ResultSet, spec: &str) -> Result<Vec<usize>, IngestError> {
    spec.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| {
            rs.column_index(c)
                .ok_or_else(|| IngestError::Source(format!("no column `{c}`")))
        })
        .collect()
}

/// The cells at `idx` as one value, `/` between them; empty when any
/// part is (a composite key with a blank is no key).
fn composite(row: &[Value], idx: &[usize]) -> String {
    let parts: Vec<String> = idx
        .iter()
        .map(|&i| text(row.get(i).unwrap_or(&Value::Null)))
        .collect();
    if parts.iter().any(|p| p.trim().is_empty()) {
        return String::new();
    }
    parts.join("/")
}

/// The records of one result set under a mapping, in the order the
/// ingester needs them: the type declaration, then per row the link
/// targets, the sheet, its links.
pub struct RowSource {
    queue: VecDeque<Record>,
    /// Rows whose key cell was empty: counted, never a sheet.
    pub skipped: usize,
    /// Rows that resolved to a sheet already in this result (the key read
    /// twice): merged into it, the last row's values winning.
    pub duplicates: usize,
    /// The key values seen, for a stale sweep after a full sync.
    pub keys: Vec<String>,
    /// Per sheet name, the text of its `scan_columns`: read for the
    /// mention links, never stored.
    pub texts: Vec<(String, String)>,
}

impl RowSource {
    pub fn new(rs: &ResultSet, m: &Mapping, declare_type: bool) -> Result<Self, IngestError> {
        Self::new_range(rs, m, declare_type, 0..rs.rows.len())
    }

    pub fn new_range(
        rs: &ResultSet,
        m: &Mapping,
        declare_type: bool,
        range: std::ops::Range<usize>,
    ) -> Result<Self, IngestError> {
        Self::build(rs, m, declare_type, range, &mut AHashMap::new())
    }

    /// The records of the rows in `range` — names made unique over the
    /// whole result and over `known` (name → key of the sheet that owns
    /// it, from the pages before), so a sync read by pages names a sheet
    /// the same whichever page it is in. `known` learns this result's.
    pub fn build(
        rs: &ResultSet,
        m: &Mapping,
        declare_type: bool,
        range: std::ops::Range<usize>,
        known: &mut AHashMap<String, String>,
    ) -> Result<Self, IngestError> {
        let key = columns_of(rs, &m.key_column)?;
        if key.is_empty() {
            return Err(IngestError::Source("a key column is required".into()));
        }
        let name = match &m.name_column {
            Some(c) => Some(
                rs.column_index(c)
                    .ok_or_else(|| IngestError::Source(format!("no column `{c}`")))?,
            ),
            None => None,
        };
        let description = match &m.description_column {
            Some(c) => Some(
                rs.column_index(c)
                    .ok_or_else(|| IngestError::Source(format!("no column `{c}`")))?,
            ),
            None => None,
        };
        let date = match &m.date_column {
            Some(c) => Some(
                rs.column_index(c)
                    .ok_or_else(|| IngestError::Source(format!("no column `{c}`")))?,
            ),
            None => None,
        };
        let mut props: Vec<usize> = if m.property_columns.is_empty() {
            (0..rs.columns.len()).collect()
        } else {
            m.property_columns
                .iter()
                .map(|c| {
                    rs.column_index(c)
                        .ok_or_else(|| IngestError::Source(format!("no column `{c}`")))
                })
                .collect::<Result<_, _>>()?
        };
        let scan = columns_of(rs, &m.scan_columns.join(","))?;
        props.retain(|i| Some(*i) != description && Some(*i) != date && !scan.contains(i));
        let rules: Vec<(Vec<usize>, &RelationRule)> = m
            .relations
            .iter()
            .map(|r| columns_of(rs, &r.column).map(|i| (i, r)))
            .collect::<Result<_, _>>()?;

        let mut queue = VecDeque::new();
        if declare_type {
            queue.push_back(Record::ConceptTypeDecl(ConceptType {
                name: m.concept_type.clone(),
                properties: None,
                ns: m.ns.clone(),
                ..Default::default()
            }));
            for r in &m.relations {
                if r.create_target && r.target_type != m.concept_type {
                    queue.push_back(Record::ConceptTypeDecl(ConceptType {
                        name: r.target_type.clone(),
                        properties: None,
                        ns: m.ns.clone(),
                        ..Default::default()
                    }));
                }
            }
        }
        let named = |row: &Vec<Value>| {
            name.and_then(|i| row.get(i))
                .map(text)
                .filter(|s| !s.trim().is_empty())
        };
        // The names that rows of different keys carry, over every row: the
        // same key again (a re-read, a join's repeat) is the same sheet.
        // Compared lowercased, as the graph compares names.
        let mut shared: ahash::AHashSet<String> = ahash::AHashSet::new();
        for row in &rs.rows {
            if let Some(n) = named(row).map(|n| n.to_lowercase()) {
                let k = composite(row, &key);
                match known.get(&n) {
                    Some(seen) if *seen != k => {
                        shared.insert(n);
                    }
                    Some(_) => {}
                    None => {
                        known.insert(n, k);
                    }
                }
            }
        }
        let mut skipped = 0;
        let mut duplicates = 0;
        let mut keys = Vec::with_capacity(range.len());
        // Sheets of this range in order; a key read twice lands on the
        // same entry, the later row's values over the earlier ones.
        let mut built: Vec<(Concept, Vec<Record>, String)> = Vec::with_capacity(range.len());
        let mut at: AHashMap<String, usize> = AHashMap::new();
        for row in &rs.rows[range] {
            let k = composite(row, &key);
            if k.is_empty() {
                skipped += 1;
                continue;
            }
            let sheet_name = match named(row) {
                Some(n)
                    if {
                        let l = n.to_lowercase();
                        shared.contains(&l) || known.get(&l).is_some_and(|seen| *seen != k)
                    } =>
                {
                    format!("{n} ({k})")
                }
                Some(n) => n,
                None => k.clone(),
            };
            let mut c = Concept::new(ConceptId(0), m.concept_type.clone(), sheet_name);
            if let Some(d) = description.and_then(|i| row.get(i)) {
                c.description = text(d);
            }
            for &i in &props {
                if let Some(v) = row.get(i).and_then(property) {
                    c.properties.insert(rs.columns[i].name.clone(), v);
                }
            }
            if let Some(d) = date
                .and_then(|i| row.get(i))
                .map(text)
                .filter(|d| !d.trim().is_empty())
            {
                c.properties
                    .insert("date".into(), PropertyValue::Text(normalize_date(&d)));
            }
            c.properties
                .insert("source".into(), PropertyValue::Text(m.source_tag.clone()));
            c.properties
                .insert("stale".into(), PropertyValue::Bool(false));
            // A row's link targets go right before its sheet, as the
            // ingester takes them row by row.
            let mut links = Vec::new();
            for (i, rule) in &rules {
                let target = composite(row, i);
                if target.is_empty() {
                    continue;
                }
                if rule.create_target {
                    let mut t =
                        Concept::new(ConceptId(0), rule.target_type.clone(), target.clone());
                    t.properties
                        .insert("source".into(), PropertyValue::Text(m.source_tag.clone()));
                    links.push(Record::Concept(t));
                }
                links.push(Record::NamedRelation {
                    relation_type: rule.relation_type.clone(),
                    source_type: m.concept_type.clone(),
                    source_name: c.name.clone(),
                    target_type: rule.target_type.clone(),
                    target_name: target,
                    weight: 1.0,
                    properties: AHashMap::new(),
                });
            }
            let extra: String = scan
                .iter()
                .map(|&i| text(row.get(i).unwrap_or(&Value::Null)))
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            match at.get(&c.name) {
                Some(&i) => {
                    duplicates += 1;
                    let (earlier, trailing, more) = &mut built[i];
                    earlier.properties.extend(c.properties);
                    if !c.description.is_empty() {
                        earlier.description = c.description;
                    }
                    *trailing = links;
                    if !extra.is_empty() {
                        more.push('\n');
                        more.push_str(&extra);
                    }
                }
                None => {
                    at.insert(c.name.clone(), built.len());
                    keys.push(c.name.clone());
                    built.push((c, links, extra));
                }
            }
        }
        let mut texts = Vec::new();
        for (c, links, extra) in built {
            if !extra.is_empty() {
                texts.push((c.name.clone(), extra));
            }
            let (stubs, rels): (Vec<Record>, Vec<Record>) = links
                .into_iter()
                .partition(|r| matches!(r, Record::Concept(_)));
            queue.extend(stubs);
            queue.push_back(Record::Concept(c));
            queue.extend(rels);
        }
        Ok(Self {
            queue,
            skipped,
            duplicates,
            keys,
            texts,
        })
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

#[async_trait]
impl Source for RowSource {
    async fn next(&mut self) -> Result<Option<Record>, IngestError> {
        Ok(self.queue.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::ColumnInfo;
    use serde_json::json;

    #[test]
    fn scan_columns_are_read_for_the_links_and_never_kept() {
        let rs = ResultSet {
            columns: ["id", "title", "content", "solution"]
                .iter()
                .map(|c| ColumnInfo {
                    name: c.to_string(),
                    data_type: "any".into(),
                })
                .collect(),
            rows: vec![
                vec![
                    json!("T-1"),
                    json!("TVA"),
                    json!("gl100 plante"),
                    json!("voir gl101"),
                ],
                vec![json!("T-2"), json!("Vide"), Value::Null, json!("")],
                vec![
                    json!("T-1"),
                    json!("TVA"),
                    json!("encore gl100"),
                    Value::Null,
                ],
            ],
            truncated: false,
        };
        let m = Mapping {
            concept_type: "Ticket".into(),
            key_column: "id".into(),
            name_column: Some("title".into()),
            scan_columns: vec!["content".into(), "solution".into()],
            ..Default::default()
        };
        let mut known = AHashMap::new();
        let src = RowSource::build(&rs, &m, true, 0..3, &mut known).unwrap();
        // The same key twice: one sheet, its texts joined.
        assert_eq!(
            src.texts,
            vec![(
                "TVA".to_string(),
                "gl100 plante\nvoir gl101\nencore gl100".to_string()
            )]
        );
        let sheets: Vec<&Concept> = src
            .queue
            .iter()
            .filter_map(|r| match r {
                Record::Concept(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(sheets.len(), 2);
        for s in &sheets {
            assert!(!s.properties.contains_key("content"), "{:?}", s.properties);
            assert!(!s.properties.contains_key("solution"));
            assert!(s.properties.contains_key("id"));
        }
        let bad = Mapping {
            scan_columns: vec!["nope".into()],
            ..m
        };
        assert!(RowSource::build(&rs, &bad, true, 0..3, &mut known).is_err());
    }

    #[test]
    fn dates_are_normalised_to_iso_or_kept_as_written() {
        assert_eq!(normalize_date(" 2019-03-12 "), "2019-03-12");
        assert_eq!(normalize_date("2019-03-12T10:00:00Z"), "2019-03-12");
        assert_eq!(normalize_date("12.03.2019"), "2019-03-12");
        assert_eq!(normalize_date("3/4/2019"), "2019-04-03");
        assert_eq!(normalize_date("12-03-2019 08:00"), "2019-03-12");
        assert_eq!(normalize_date("mars 2019"), "mars 2019");
        assert_eq!(normalize_date("2019"), "2019");
    }

    #[test]
    fn a_date_column_becomes_the_date_property_and_leaves_the_raw_column_out() {
        let rs = ResultSet {
            columns: ["id", "when", "text"]
                .iter()
                .map(|c| ColumnInfo {
                    name: c.to_string(),
                    data_type: "any".into(),
                })
                .collect(),
            rows: vec![
                vec![json!("L-1"), json!("12.03.2019"), json!("corr. gl100")],
                vec![json!("L-2"), json!("2024-05-03T10:00:00"), json!("x")],
                vec![json!("L-3"), Value::Null, json!("y")],
            ],
            truncated: false,
        };
        let m = Mapping {
            concept_type: "WorkEntry".into(),
            key_column: "id".into(),
            date_column: Some("when".into()),
            description_column: Some("text".into()),
            ..Default::default()
        };
        let mut known = AHashMap::new();
        let src = RowSource::build(&rs, &m, true, 0..3, &mut known).unwrap();
        let sheets: Vec<&Concept> = src
            .queue
            .iter()
            .filter_map(|r| match r {
                Record::Concept(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(
            sheets[0].properties["date"],
            PropertyValue::Text("2019-03-12".into())
        );
        assert!(
            !sheets[0].properties.contains_key("when"),
            "{:?}",
            sheets[0].properties
        );
        assert_eq!(
            sheets[1].properties["date"],
            PropertyValue::Text("2024-05-03".into())
        );
        assert!(!sheets[2].properties.contains_key("date"));
        let bad = Mapping {
            date_column: Some("nope".into()),
            ..m
        };
        assert!(RowSource::build(&rs, &bad, true, 0..3, &mut known).is_err());
    }

    fn rs() -> ResultSet {
        ResultSet {
            columns: ["id", "label", "amount", "customer", "note"]
                .iter()
                .map(|c| ColumnInfo {
                    name: c.to_string(),
                    data_type: "any".into(),
                })
                .collect(),
            rows: vec![
                vec![
                    json!("O-1"),
                    json!("First order"),
                    json!(12.5),
                    json!("C-7"),
                    json!("rush"),
                ],
                vec![
                    json!(""),
                    json!("no key"),
                    json!(1),
                    json!("C-7"),
                    Value::Null,
                ],
                vec![
                    json!("O-2"),
                    Value::Null,
                    json!(true),
                    Value::Null,
                    json!(""),
                ],
            ],
            truncated: false,
        }
    }

    #[tokio::test]
    async fn rows_become_typed_sheets_with_properties_and_links() {
        let m = Mapping {
            concept_type: "Order".into(),
            key_column: "ID".into(),
            name_column: Some("label".into()),
            description_column: Some("note".into()),
            date_column: None,
            scan_columns: Vec::new(),
            property_columns: vec![],
            relations: vec![RelationRule {
                column: "customer".into(),
                relation_type: "placed_by".into(),
                target_type: "Customer".into(),
                create_target: true,
            }],
            ns: Some("erp".into()),
            source_tag: "crm/orders".into(),
        };
        let mut src = RowSource::new(&rs(), &m, true).unwrap();
        assert_eq!(src.skipped, 1);
        assert_eq!(src.keys, ["First order", "O-2"]);
        let mut out = Vec::new();
        while let Some(r) = src.next().await.unwrap() {
            out.push(r);
        }
        // Two type declarations, then: customer stub, order, link; then order 2.
        assert!(
            matches!(&out[0], Record::ConceptTypeDecl(t) if t.name == "Order" && t.ns.as_deref() == Some("erp"))
        );
        assert!(matches!(&out[1], Record::ConceptTypeDecl(t) if t.name == "Customer"));
        assert!(
            matches!(&out[2], Record::Concept(c) if c.concept_type == "Customer" && c.name == "C-7")
        );
        let Record::Concept(order) = &out[3] else {
            panic!("{:?}", out[3]);
        };
        assert_eq!(order.name, "First order");
        assert_eq!(order.description, "rush");
        assert_eq!(order.properties["id"], PropertyValue::Text("O-1".into()));
        assert_eq!(order.properties["amount"], PropertyValue::Number(12.5));
        assert_eq!(
            order.properties["source"],
            PropertyValue::Text("crm/orders".into())
        );
        assert_eq!(order.properties["stale"], PropertyValue::Bool(false));
        assert!(
            !order.properties.contains_key("note"),
            "the description is not a property too"
        );
        assert!(
            matches!(&out[4], Record::NamedRelation { relation_type, source_name, target_name, .. }
            if relation_type == "placed_by" && source_name == "First order" && target_name == "C-7")
        );
        let Record::Concept(second) = &out[5] else {
            panic!("{:?}", out[5]);
        };
        assert_eq!(second.name, "O-2", "no label: the key is the name");
        assert_eq!(second.properties["amount"], PropertyValue::Bool(true));
        assert!(
            !second.properties.contains_key("customer"),
            "null is no property"
        );
        assert_eq!(out.len(), 6, "no link without a target value");
    }

    /// Two rows with the same name: both are named with their key, in
    /// whichever batch they fall.
    #[test]
    fn a_shared_name_is_told_apart_by_the_key() {
        let mut rs = rs();
        rs.rows[2][1] = json!("First order");
        let m = Mapping {
            concept_type: "Order".into(),
            key_column: "id".into(),
            name_column: Some("label".into()),
            description_column: None,
            date_column: None,
            scan_columns: Vec::new(),
            property_columns: vec![],
            relations: vec![],
            ns: None,
            source_tag: "t".into(),
        };
        let whole = RowSource::new(&rs, &m, false).unwrap();
        assert_eq!(whole.keys, ["First order (O-1)", "First order (O-2)"]);
        // The same key twice is one sheet, not a shared name: merged, the
        // later row's values winning, counted.
        let mut again = rs.clone();
        again.rows[2][0] = json!("O-1");
        again.rows[2][2] = json!(99);
        let merged = RowSource::new(&again, &m, false).unwrap();
        assert_eq!(merged.keys, ["First order"]);
        assert_eq!(merged.duplicates, 1);
        let sheets: Vec<&Concept> = merged
            .queue
            .iter()
            .filter_map(|r| match r {
                Record::Concept(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].properties["amount"], PropertyValue::Number(99.0));
        // A later page knows the names of the pages before: a name owned
        // by another key there gets its key here.
        let mut known = AHashMap::new();
        known.insert("first order".to_string(), "O-0".to_string());
        let later = RowSource::build(&rs, &m, false, 0..1, &mut known).unwrap();
        assert_eq!(later.keys, ["First order (O-1)"]);
        // A name that differs only by case is the same name to the graph.
        let mut cased = rs.clone();
        cased.rows[2][1] = json!("FIRST order");
        let cased = RowSource::new(&cased, &m, false).unwrap();
        assert_eq!(cased.keys, ["First order (O-1)", "FIRST order (O-2)"]);
        // By batches of one row: the same names.
        let last = RowSource::new_range(&rs, &m, false, 2..3).unwrap();
        assert_eq!(last.keys, ["First order (O-2)"]);
        assert_eq!(last.skipped, 0, "the blank-key row is not in this batch");
    }

    /// A composite key: the parts joined with `/`, a row with a blank part
    /// skipped; a link's column may be composite too.
    #[tokio::test]
    async fn a_composite_key_joins_its_columns() {
        let m = Mapping {
            concept_type: "Line".into(),
            key_column: "customer, id".into(),
            name_column: None,
            description_column: None,
            date_column: None,
            scan_columns: Vec::new(),
            property_columns: vec!["amount".into()],
            relations: vec![RelationRule {
                column: "customer,label".into(),
                relation_type: "of".into(),
                target_type: "Customer".into(),
                create_target: false,
            }],
            ns: None,
            source_tag: "t".into(),
        };
        let src = RowSource::new(&rs(), &m, false).unwrap();
        assert_eq!(src.keys, ["C-7/O-1"]);
        assert_eq!(src.skipped, 2, "a blank customer or id is no key");
        let names: Vec<String> = src
            .queue
            .iter()
            .filter_map(|r| match r {
                Record::NamedRelation { target_name, .. } => Some(target_name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["C-7/First order"]);
        let empty = Mapping {
            key_column: " , ".into(),
            ..m
        };
        assert!(RowSource::new(&rs(), &empty, false).is_err());
    }

    #[test]
    fn a_mapping_names_a_column_that_is_not_there() {
        let bad = Mapping {
            concept_type: "Order".into(),
            key_column: "nope".into(),
            ..Default::default()
        };
        assert!(RowSource::new(&rs(), &bad, false).is_err());
        let bad_prop = Mapping {
            concept_type: "Order".into(),
            key_column: "id".into(),
            property_columns: vec!["ghost".into()],
            ..Default::default()
        };
        assert!(RowSource::new(&rs(), &bad_prop, false).is_err());
        let ok = RowSource::new(
            &rs(),
            &Mapping {
                concept_type: "Order".into(),
                key_column: "id".into(),
                property_columns: vec!["amount".into()],
                ..Default::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(ok.len(), 2, "no declaration, two sheets");
        assert!(!ok.is_empty());
        assert_eq!(
            property(&json!({"a": 1})),
            Some(PropertyValue::Text("{\"a\":1}".into()))
        );
    }
}
