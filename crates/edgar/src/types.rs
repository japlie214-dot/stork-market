//! The one table shape every method answers with, and its companions.
//! Decoding is tolerant: a missing or `null` field is its default, an unknown
//! column type is text, a short row is padded with nulls.

use std::cmp::Ordering;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::error::{Error, ErrorKind, Result};
use crate::format::{self, FormatOptions};

fn or_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnType {
    #[default]
    Text,
    Int,
    Float,
    Bool,
    Date,
    DateTime,
    Money,
    Shares,
    Percent,
    Ratio,
    PerShare,
    Url,
}

impl ColumnType {
    pub fn is_numeric(self) -> bool {
        use ColumnType::*;
        matches!(self, Int | Float | Money | Shares | Percent | Ratio | PerShare)
    }
}

impl<'de> Deserialize<'de> for ColumnType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match Option::<String>::deserialize(d)?.as_deref() {
            Some("int") => Self::Int,
            Some("float") => Self::Float,
            Some("bool") => Self::Bool,
            Some("date") => Self::Date,
            Some("datetime") => Self::DateTime,
            Some("money") => Self::Money,
            Some("shares") => Self::Shares,
            Some("percent") => Self::Percent,
            Some("ratio") => Self::Ratio,
            Some("per_share") => Self::PerShare,
            Some("url") => Self::Url,
            _ => Self::Text,
        })
    }
}

/// One value. Dates and URLs are `Text`; the column's type says which.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Cell {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Cell {
    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Cell::Int(v) => Some(*v as f64),
            Cell::Float(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Cell::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Cell::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Cell::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Order of two present values: numbers by value, text ignoring case.
    fn compare(&self, other: &Cell) -> Ordering {
        match (self, other) {
            (Cell::Int(a), Cell::Int(b)) => a.cmp(b),
            (Cell::Bool(a), Cell::Bool(b)) => a.cmp(b),
            (Cell::Text(a), Cell::Text(b)) => {
                a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
            }
            _ => match (self.as_f64(), other.as_f64()) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        }
    }
}

impl<'de> Deserialize<'de> for Cell {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::Null => Cell::Null,
            Value::Bool(b) => Cell::Bool(b),
            Value::Number(n) => match n.as_i64() {
                Some(i) => Cell::Int(i),
                None => n.as_f64().map_or(Cell::Null, Cell::Float),
            },
            Value::String(s) => Cell::Text(s),
            other => Cell::Text(other.to_string()),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Column {
    #[serde(deserialize_with = "or_default")]
    pub key: String,
    #[serde(deserialize_with = "or_default")]
    pub label: String,
    #[serde(rename = "type")]
    pub kind: ColumnType,
    pub unit: Option<String>,
    pub group: Option<String>,
    pub description: Option<String>,
    pub concept: Option<String>,
    pub filer_label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Row {
    #[serde(deserialize_with = "or_default")]
    pub key: String,
    /// One per column, in column order.
    #[serde(deserialize_with = "or_default")]
    pub values: Vec<Cell>,
    /// Indices into [`Dataset::sources`].
    #[serde(deserialize_with = "or_default")]
    pub src: Vec<usize>,
    /// Column key to marks: `restated`, `derived`, `split_adjusted`, `suspect`.
    #[serde(deserialize_with = "or_default")]
    pub flags: std::collections::BTreeMap<String, Vec<String>>,
    /// Column key to where that one value is from, in financial tables.
    #[serde(deserialize_with = "or_default")]
    pub cells: std::collections::BTreeMap<String, Told>,
}

/// What the service says of one value: its filings, or why it is blank.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Told {
    /// Indices into [`Dataset::sources`], the filing that states it first.
    #[serde(deserialize_with = "or_default")]
    pub src: Vec<usize>,
    /// Its XBRL concept, where it is not the column's.
    pub concept: Option<String>,
    /// What was first reported, when a later filing changed it.
    pub first: Option<f64>,
    pub first_src: Option<usize>,
    /// Why there is no value: `never_tagged`, `needs_parts`, ...
    pub why: Option<String>,
    /// The lines `needs_parts` is about.
    #[serde(deserialize_with = "or_default")]
    pub needs: Vec<String>,
}

/// A column left out because no row has a value for it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Missing {
    #[serde(deserialize_with = "or_default")]
    pub key: String,
    #[serde(deserialize_with = "or_default")]
    pub label: String,
    #[serde(flatten)]
    pub told: Told,
}

impl Row {
    pub fn cell(&self, column: usize) -> &Cell {
        self.values.get(column).unwrap_or(&Cell::Null)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Entity {
    pub cik: Option<String>,
    pub name: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub tickers: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub exchanges: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Source {
    pub accession: Option<String>,
    pub form: Option<String>,
    pub filed: Option<String>,
    pub period: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Cleaning {
    #[serde(deserialize_with = "or_default")]
    pub rule: String,
    #[serde(deserialize_with = "or_default")]
    pub count: u64,
    #[serde(deserialize_with = "or_default")]
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Check {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    pub row: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub ok: bool,
    pub difference: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Dataset {
    #[serde(deserialize_with = "or_default")]
    pub schema: u32,
    #[serde(rename = "dataset", deserialize_with = "or_default")]
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    pub entity: Option<Entity>,
    pub currency: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub columns: Vec<Column>,
    #[serde(deserialize_with = "or_default")]
    pub rows: Vec<Row>,
    #[serde(deserialize_with = "or_default")]
    pub sources: Vec<Source>,
    #[serde(deserialize_with = "or_default")]
    pub cleaning: Vec<Cleaning>,
    #[serde(deserialize_with = "or_default")]
    pub checks: Vec<Check>,
    #[serde(deserialize_with = "or_default")]
    pub warnings: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub missing: Vec<Missing>,
    /// Cursor of the next page.
    pub next: Option<String>,
}

impl Dataset {
    pub fn column_index(&self, key: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.key == key)
    }

    pub fn column(&self, key: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.key == key)
    }

    pub fn row(&self, key: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.key == key)
    }

    /// The cell at a row and column key; `Null` when either is absent.
    pub fn value(&self, row: &str, column: &str) -> &Cell {
        match (self.row(row), self.column_index(column)) {
            (Some(row), Some(i)) => row.cell(i),
            _ => &Cell::Null,
        }
    }

    pub fn flags(&self, row: usize, column: &str) -> &[String] {
        self.rows.get(row).and_then(|r| r.flags.get(column)).map_or(&[], Vec::as_slice)
    }

    pub fn row_sources(&self, row: usize) -> Vec<&Source> {
        self.rows
            .get(row)
            .map(|r| r.src.iter().filter_map(|&i| self.sources.get(i)).collect())
            .unwrap_or_default()
    }

    pub fn told(&self, row: usize, column: &str) -> Option<&Told> {
        self.rows.get(row)?.cells.get(column)
    }

    /// The filings one value is from; None when the service says it only of
    /// the row.
    pub fn cell_sources(&self, row: usize, column: &str) -> Option<Vec<&Source>> {
        Some(self.told(row, column)?.src.iter().filter_map(|&i| self.sources.get(i)).collect())
    }

    pub fn failed_checks(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| !c.ok)
    }

    /// Row indices ordered by a column. Nulls are last in both directions,
    /// and equal values keep their order.
    pub fn sorted(&self, column: usize, ascending: bool) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (self.rows[a].cell(column), self.rows[b].cell(column));
            match (a.is_null(), b.is_null()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                _ if ascending => a.compare(b),
                _ => b.compare(a),
            }
        });
        order
    }

    /// A cell as the screen shows it.
    pub fn display(&self, row: usize, column: usize, options: &FormatOptions) -> String {
        match (self.rows.get(row), self.columns.get(column)) {
            (Some(row), Some(col)) => format::cell(row.cell(column), col.kind, options),
            _ => String::new(),
        }
    }

    /// Raw values (not the display forms), headed by the column labels, with
    /// the row key first.
    pub fn to_csv(&self) -> String {
        format::csv(self)
    }

    fn pad(mut self) -> Self {
        let width = self.columns.len();
        for row in &mut self.rows {
            row.values.resize(width, Cell::Null);
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Section {
    #[serde(deserialize_with = "or_default")]
    pub id: String,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    #[serde(deserialize_with = "or_default")]
    pub markdown: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Document {
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    #[serde(deserialize_with = "or_default")]
    pub sections: Vec<Section>,
    pub source: Option<Source>,
}

/// The answer to a method.
#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    Dataset(Dataset),
    /// Several named tables, in the service's order.
    Datasets(Vec<(String, Dataset)>),
    Document(Document),
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|e| Error::new(ErrorKind::Parse, format!("unreadable answer from the data service: {e}")))
}

impl Response {
    pub fn from_value(mut value: Value) -> Result<Response> {
        if let Some(document) = value.get_mut("document") {
            return Ok(Response::Document(parse(document.take())?));
        }
        if let Some(Value::Object(tables)) = value.get_mut("datasets") {
            return std::mem::take(tables)
                .into_iter()
                .map(|(name, table)| Ok((name, parse::<Dataset>(table)?.pad())))
                .collect::<Result<_>>()
                .map(Response::Datasets);
        }
        if value.get("columns").is_some() || value.get("rows").is_some() {
            return Ok(Response::Dataset(parse::<Dataset>(value)?.pad()));
        }
        Err(Error::new(ErrorKind::Parse, "the data service answered with no table or document"))
    }

    /// The only or first table.
    pub fn dataset(&self) -> Result<&Dataset> {
        match self {
            Response::Dataset(d) => Some(d),
            Response::Datasets(all) => all.first().map(|(_, d)| d),
            Response::Document(_) => None,
        }
        .ok_or_else(|| Error::new(ErrorKind::NoData, "the answer has no table"))
    }

    pub fn table(&self, name: &str) -> Option<&Dataset> {
        match self {
            Response::Dataset(d) => (d.name == name).then_some(d),
            Response::Datasets(all) => all.iter().find(|(n, _)| n == name).map(|(_, d)| d),
            Response::Document(_) => None,
        }
    }

    pub fn datasets(&self) -> Vec<&Dataset> {
        match self {
            Response::Dataset(d) => vec![d],
            Response::Datasets(all) => all.iter().map(|(_, d)| d).collect(),
            Response::Document(_) => Vec::new(),
        }
    }

    pub fn document(&self) -> Option<&Document> {
        match self {
            Response::Document(d) => Some(d),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ParamInfo {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(rename = "type", deserialize_with = "or_default")]
    pub kind: String,
    #[serde(deserialize_with = "or_default")]
    pub required: bool,
    pub default: Value,
    #[serde(deserialize_with = "or_default")]
    pub choices: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MethodInfo {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
    #[serde(deserialize_with = "or_default")]
    pub params: Vec<ParamInfo>,
    #[serde(deserialize_with = "or_default")]
    pub forms: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hello {
    #[serde(deserialize_with = "or_default")]
    pub protocol: u32,
    #[serde(deserialize_with = "or_default")]
    pub edgartools: String,
    #[serde(deserialize_with = "or_default")]
    pub python: String,
    #[serde(deserialize_with = "or_default")]
    pub methods: Vec<MethodInfo>,
}
