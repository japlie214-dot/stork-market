//! xlsx.go: a minimal Excel workbook writer and reader. Owner: strategy runs.

use std::io::{Cursor, Write};

use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::model::Model;

#[derive(Debug, Clone, PartialEq)]
pub enum XlsxCell {
    Empty,
    Number(f64),
    Bool(bool),
    Text(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct XlsxSheet {
    pub name: String,
    pub rows: Vec<Vec<XlsxCell>>,
}

impl Model {}

const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const SHEET_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/// Column `n`, from 1: A, B, … Z, AA.
pub fn col_name(mut n: usize) -> String {
    let mut name = String::new();
    while n > 0 {
        n -= 1;
        name.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    name
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c if c < ' ' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// One cell, nothing for an empty one or a NaN or infinity, which leave it
/// blank. A header's is bold.
fn cell_xml(at: &str, v: &XlsxCell, head: bool) -> String {
    let style = if head { r#" s="1""# } else { "" };
    match v {
        XlsxCell::Number(v) if v.is_finite() => format!(r#"<c r="{at}"{style}><v>{}</v></c>"#, rb_lang::go::format_float(*v, 'f', -1)),
        XlsxCell::Text(v) if !v.is_empty() => format!(r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, escape(v)),
        XlsxCell::Bool(v) => format!(r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{v}</t></is></c>"#),
        _ => String::new(),
    }
}

fn sheet_xml(sh: &XlsxSheet) -> String {
    let mut b = format!(r#"{HEAD}<worksheet xmlns="{MAIN}"><sheetData>"#);
    for (ri, row) in sh.rows.iter().enumerate() {
        b.push_str(&format!(r#"<row r="{}">"#, ri + 1));
        for (ci, v) in row.iter().enumerate() {
            b.push_str(&cell_xml(&format!("{}{}", col_name(ci + 1), ri + 1), v, ri == 0));
        }
        b.push_str("</row>");
    }
    b.push_str("</sheetData></worksheet>");
    b
}

/// Excel's limits on a sheet's name: 31 characters, some forbidden.
fn sheet_name(s: &str) -> String {
    s.chars()
        .filter(|c| !"?*[]".contains(*c))
        .map(|c| if "/\\:".contains(c) { '-' } else { c })
        .take(31)
        .collect()
}

/// A workbook of `sheets`, the first one active.
pub fn build(sheets: &[XlsxSheet]) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(!sheets.is_empty(), "no sheets");
    let mut types = format!(
        r#"{HEAD}<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{SHEET_TYPE}.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="{SHEET_TYPE}.styles+xml"/>"#
    );
    let mut book = format!(r#"{HEAD}<workbook xmlns="{MAIN}" xmlns:r="{OFFICE}"><sheets>"#);
    let mut rels = format!(r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships">"#);
    for (i, sh) in sheets.iter().enumerate() {
        let n = i + 1;
        types.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="{SHEET_TYPE}.worksheet+xml"/>"#));
        book.push_str(&format!(r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#, escape(&sheet_name(&sh.name))));
        rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="{OFFICE}/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
    }
    types.push_str("</Types>");
    book.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    let root = format!(r#"{HEAD}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{OFFICE}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#);
    // styles: 0 normal, 1 the bold header
    let styles = format!(
        r#"{HEAD}<styleSheet xmlns="{MAIN}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let parts = [("[Content_Types].xml", types), ("_rels/.rels", root), ("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", rels), ("xl/styles.xml", styles)];
    let sheets = sheets.iter().enumerate().map(|(i, sh)| (format!("xl/worksheets/sheet{}.xml", i + 1), sheet_xml(sh)));
    for (name, content) in parts.into_iter().map(|(n, c)| (n.to_string(), c)).chain(sheets) {
        zip.start_file(name, options)?;
        zip.write_all(content.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}
