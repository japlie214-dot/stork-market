//! strategy_inputs.go: a strategy's inputs as a table of names and values, in
//! a worksheet or a CSV file. Owner: indicators.

use std::collections::{HashMap, HashSet};

use rb_lang::{t, tf};

use crate::{
    host::FileKind,
    indicator::{IndKind, Indicator, PARAM_BOOL, PARAM_CHOICE, PARAM_COLOR, PARAM_FIXED, PARAM_NUM_CHOICE, ParamDef, format_float},
    model::Model,
    style::HexColor,
};

#[derive(Debug, Clone, PartialEq)]
pub enum InputValue {
    Number(f64),
    Bool(bool),
    Text(String),
}

/// One input of a strategy.
#[derive(Debug, Clone, PartialEq)]
pub struct StrategyInput {
    /// No two of a strategy's the same.
    pub name: String,
    /// As the settings show it.
    pub value: InputValue,
    /// Its place among the kind's params, -1 for one not to be set.
    pub at: i64,
}

/// The parameter's value `v` as the settings show it.
fn shown(pd: &ParamDef, v: f64) -> InputValue {
    match pd.kind {
        PARAM_BOOL => InputValue::Bool(v != 0.0),
        PARAM_CHOICE => {
            let key = (v as i64).to_string();
            let label = pd.opts.iter().find(|o| o.0 == key).or(pd.opts.first()).map_or("", |o| o.1.as_str());
            InputValue::Text(t(label))
        }
        PARAM_COLOR => InputValue::Text(match rb_pine::unpack(v) {
            Some((r, g, b, 255)) => format!("#{r:02x}{g:02x}{b:02x}"),
            Some((r, g, b, a)) => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
            None => "na".into(),
        }),
        _ if v.is_nan() => InputValue::Text("na".into()),
        _ => InputValue::Number(v),
    }
}

/// The value `s` names, as `shown` writes it, or why it is none the parameter
/// takes; `whole` is that it takes integers only.
fn read(pd: &ParamDef, s: &str, whole: bool) -> Result<f64, String> {
    if pd.kind == PARAM_CHOICE {
        // as it is written: an option's spaces are its own
        return pd.opts.iter().position(|o| t(&o.1) == s).map(|i| i as f64).ok_or_else(|| t("不在选项里"));
    }
    let s = s.trim();
    if s == "na" && shown(pd, pd.def) == InputValue::Text("na".into()) {
        return Ok(pd.def);
    }
    match pd.kind {
        // a spreadsheet writes them in capitals
        PARAM_BOOL => {
            return match s.to_lowercase().as_str() {
                "true" => Ok(1.0),
                "false" => Ok(0.0),
                _ => Err(t("要写 true 或 false")),
            };
        }
        PARAM_COLOR => {
            let h = HexColor::parse(s).filter(|_| !s.is_empty()).ok_or_else(|| t("不是颜色，要写成 #rrggbb"))?;
            return Ok(rb_pine::pack(h.r, h.g, h.b, h.a));
        }
        _ => {}
    }
    let Some(v) = s.parse::<f64>().ok().filter(|v| !v.is_nan()) else { return Err(t("不是数字")) };
    match pd.kind {
        PARAM_NUM_CHOICE if pd.fit(v) != v => Err(t("不在选项里")),
        PARAM_NUM_CHOICE => Ok(v),
        _ if whole && v != v.trunc() => Err(t("要是整数")),
        _ if v < pd.lo || v > pd.hi => Err(tf!("超出范围 %s ~ %s", format_float(pd.lo), format_float(pd.hi))),
        _ => Ok(v),
    }
}

/// Tells inputs of one title apart: by their groups, then by a number each.
/// None keeps the bare title, which could mean any of them.
fn name_apart(inputs: &mut [StrategyInput], groups: &[String]) {
    let count = |inputs: &[StrategyInput]| {
        let mut n: HashMap<String, usize> = HashMap::new();
        inputs.iter().for_each(|i| *n.entry(i.name.clone()).or_default() += 1);
        n
    };
    let same = count(inputs);
    for (i, input) in inputs.iter_mut().enumerate() {
        if same[&input.name] > 1 && !groups[i].is_empty() {
            input.name = format!("{} ({})", input.name, groups[i]);
        }
    }
    let mut same = count(inputs);
    for input in inputs.iter_mut() {
        if same[&input.name] > 1 {
            let title = input.name.clone();
            let mut n = 1;
            while same.get(&input.name).is_some_and(|&c| c > 0) {
                input.name = format!("{title} #{n}");
                n += 1;
            }
            *same.entry(input.name.clone()).or_default() += 1;
        }
    }
}

/// `k`'s inputs at `params` in the script's order, with those not to be set,
/// whose values `fixed` has.
pub fn strategy_inputs(k: &IndKind, params: &[f64], fixed: &[rb_pine::FixedInput]) -> Vec<StrategyInput> {
    let (mut out, mut groups, mut fixed) = (Vec::new(), Vec::new(), fixed.iter().peekable());
    let mut add = |j: usize, at: i64, title: &str, group: &str, value: InputValue| {
        let mut name = t(title).trim().to_string();
        if name.is_empty() {
            name = tf!("参数 %d", j + 1); // as the settings read an untitled one out
        }
        out.push(StrategyInput { name, value, at });
        groups.push(t(group));
    };
    for j in 0..=k.params.len() {
        while let Some(f) = fixed.next_if(|f| f.at == j) {
            add(j, -1, &f.input.title, &f.input.group, InputValue::Text(f.input.fixed.clone()));
        }
        let Some(pd) = k.params.get(j) else { continue };
        if pd.kind == PARAM_FIXED {
            let value = k.script.as_ref().and_then(|s| s.inputs.get(j)).map(|i| i.fixed.clone()).unwrap_or_default();
            add(j, -1, &pd.name, &pd.group, InputValue::Text(value));
        } else {
            add(j, j as i64, &pd.name, &pd.group, shown(pd, params[j]));
        }
    }
    name_apart(&mut out, &groups);
    out
}

/// Text as a CSV cell no spreadsheet runs as a formula: a ' goes before what
/// starts like one, and before a ' of its own, so that `csv_plain` gets every
/// text back.
fn csv_text(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r', '\'']) { format!("'{s}") } else { s.to_string() }
}

fn csv_plain(s: &str) -> &str {
    s.strip_prefix('\'').unwrap_or(s)
}

/// A field as Go's csv.Writer puts it.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) || s.starts_with([' ', '\t']) || s == "\\." {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The rows of a CSV file, quotes read loosely; empty lines are none.
fn csv_rows(s: &str) -> Vec<Vec<String>> {
    let mut chars = s.chars().peekable();
    let (mut rows, mut row, mut field, mut quoted, mut begun) = (Vec::new(), Vec::new(), String::new(), false, false);
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' if matches!(chars.peek(), None | Some(',' | '\r' | '\n')) => quoted = false,
                '\r' if chars.peek() == Some(&'\n') => {}
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => (quoted, begun) = (true, true),
            ',' => {
                row.push(std::mem::take(&mut field));
                begun = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                if begun {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    begun = false;
                }
            }
            c => {
                field.push(c);
                begun = true;
            }
        }
    }
    if begun {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// `inputs` as a CSV file, with a BOM when it is not all ASCII: Excel reads it
/// in the system's own encoding without one.
pub fn strategy_inputs_csv(inputs: &[StrategyInput]) -> Vec<u8> {
    let mut out = String::from("parameter,value\n");
    for i in inputs {
        let value = match &i.value {
            InputValue::Text(s) => csv_text(s),
            InputValue::Number(v) => format_float(*v),
            InputValue::Bool(b) => b.to_string(),
        };
        out += &format!("{},{}\n", csv_field(&csv_text(&i.name)), csv_field(&value));
    }
    if !out.is_ascii() {
        out.insert(0, '\u{feff}');
    }
    out.into_bytes()
}

/// Sets `params`, `k`'s, by the rows of a CSV file that name one of `inputs`.
/// Returns how many it set and the rows it left out, with why. What the file
/// does not name stays.
pub fn load_strategy_inputs(data: &[u8], k: &IndKind, inputs: &[StrategyInput], params: &mut [f64]) -> Result<(usize, Vec<String>), String> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let Ok(data) = std::str::from_utf8(data) else { return Err(t("文件不是 UTF-8 编码，请另存为「CSV UTF-8」")) };
    let rows = csv_rows(data);
    // The Excel report's sheet has rows of its own above the header.
    let head = rows.iter().position(|r| {
        r.len() > 1 && (r[0].eq_ignore_ascii_case("parameter") && r[1].eq_ignore_ascii_case("value") || r[0] == t("参数|表头") && r[1] == t("数值|表头"))
    });
    let (mut loaded, mut skipped, mut seen) = (0, Vec::new(), HashSet::new());
    for row in &rows[head.map_or(0, |h| h + 1)..] {
        let name = csv_plain(&row[0]).trim().to_string();
        let value = row.get(1).map_or("", |v| csv_plain(v));
        if name.is_empty() && value.is_empty() {
            continue;
        }
        let why = match inputs.iter().find(|i| i.name == name) {
            None => Some(t("没有这个参数")),
            Some(_) if seen.contains(&name) => Some(t("重复，用了前面那个")),
            Some(i) if i.at < 0 => (!matches!(&i.value, InputValue::Text(v) if v == value)).then(|| t("OpenBar 里不能改")),
            Some(i) => {
                let at = i.at as usize;
                let whole = k.script.as_ref().and_then(|s| s.inputs.get(at)).is_some_and(|i| i.kind == "int");
                match read(&k.params[at], value, whole) {
                    Ok(v) => {
                        params[at] = v;
                        loaded += 1;
                        None
                    }
                    Err(why) => Some(why),
                }
            }
        };
        if let Some(why) = why {
            skipped.push(format!("{name} — {why}"));
        }
        seen.insert(name);
    }
    Ok((loaded, skipped))
}

impl Model {
    fn inputs_of(&mut self, k: &IndKind, ind: &Indicator) -> Vec<StrategyInput> {
        self.update_series(ind);
        let fixed = self.c_mut().and_then(|c| c.series.get_mut(&ind.id)).and_then(|s| s.vm.as_mut()).map(|vm| vm.fixed_inputs());
        strategy_inputs(k, &ind.params, &fixed.unwrap_or_default())
    }

    /// Saves `ind`'s inputs as they are set now, and says how that went, ""
    /// when canceled.
    pub fn export_strategy_inputs(&mut self, k: &IndKind, ind: &Indicator) -> String {
        let data = strategy_inputs_csv(&self.inputs_of(k, ind));
        let name = format!("{}_inputs.csv", crate::mcp_scripts::file_name(&t(&k.name)));
        match self.host.save_file(FileKind::Csv, &name, &data) {
            Err(e) => tf!("CSV 没导出上：%s", e),
            Ok(path) if !path.is_empty() => tf!("已导出 CSV：%s", path),
            Ok(_) => String::new(),
        }
    }

    /// Sets `ind`'s inputs from a file the user picks, as setting them by hand
    /// does, and says how that went, "" when canceled.
    pub fn import_strategy_inputs(&mut self, k: &IndKind, ind: &mut Indicator) -> String {
        let data = match self.host.open_file(FileKind::StrategyInputs) {
            Ok(None) => return String::new(),
            Ok(Some(data)) => data,
            Err(e) => return tf!("导入失败：%s", e),
        };
        let inputs = self.inputs_of(k, ind);
        match load_strategy_inputs(&data, k, &inputs, &mut ind.params) {
            Err(e) => tf!("导入失败：%s", e),
            Ok((loaded, skipped)) => {
                let mut said = tf!("已加载 %d 个参数", loaded);
                if !skipped.is_empty() {
                    said += &tf!("，跳过 %d 个：", skipped.len());
                    said += "\n";
                    said += &skipped.join("\n");
                }
                said
            }
        }
    }
}
