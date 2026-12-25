//! An enum is a type of the script's own whose values are its fields: enum
//! name, its fields below it, each perhaps = "its title". A value is its
//! field's place, a number the compiler knows as of the enum, so ==, switch and
//! map keys take it as a number and str.tostring as its title.

use std::sync::Arc;

use rb_lang::{t, tf};

use crate::compile::{CResult, Compiler, Cx, VKind, konst_x};
use crate::lex::{Text, Token, err_at};
use crate::parse::EnumS;

pub(crate) struct EnumT {
    pub name: Text,
    pub fields: Vec<Text>,
    /// the field's name when it has none
    pub titles: Vec<Text>,
}

impl Compiler {
    pub(crate) fn declare_enum(&mut self, st: &EnumS) -> CResult<()> {
        if self.types.contains_key(&st.name) || self.enums.contains_key(&st.name) {
            return Err(err_at(&st.t, tf!("类型 %s 已经定义过了", &*st.name)));
        }
        let mut e = EnumT { name: st.name.clone(), fields: Vec::new(), titles: Vec::new() };
        for (f, title) in st.fields.iter().zip(&st.titles) {
            if e.fields.contains(&f.text) {
                return Err(err_at(f, tf!("字段 %s 重复了", &*f.text)));
            }
            let title = match title {
                Some(x) => {
                    let global = self.global;
                    let v = self.expr(x, global)?;
                    if !v.konst || v.k != VKind::Str {
                        return Err(err_at(x.at(), t("enum 字段的标题要是固定的文字")));
                    }
                    v.ks
                }
                None => f.text.clone(),
            };
            e.fields.push(f.text.clone());
            e.titles.push(title);
        }
        self.enums.insert(st.name.clone(), Arc::new(e));
        Ok(())
    }
}

impl EnumT {
    /// The field name of the enum, as name.field reads it.
    pub(crate) fn value(&self, field: &str, t: &Token) -> CResult {
        let Some(i) = self.fields.iter().position(|f| &**f == field) else {
            return Err(err_at(t, tf!("%s 没有字段 %s", &*self.name, field)));
        };
        let mut v: Cx = konst_x(i as f64);
        v.r.obj = self.name.clone();
        v.tok = t.clone();
        Ok(v)
    }

    /// The title of the field at v; na's, "".
    pub(crate) fn title(&self, v: f64) -> Text {
        if v.is_nan() || v < 0.0 {
            return Text::default();
        }
        self.titles.get(v as usize).cloned().unwrap_or_default()
    }

    /// What input.enum lists: the fields of options, those of the enum for
    /// none, as their titles, a field with an empty one by its name; and where
    /// def is among them.
    pub(crate) fn enum_input(&self, options: &[f64], def: f64) -> (Vec<usize>, Vec<String>, usize) {
        let fields: Vec<usize> = if options.is_empty() {
            (0..self.fields.len()).collect()
        } else {
            options.iter().map(|&o| o as usize).collect()
        };
        let labels = fields
            .iter()
            .map(|&i| if self.titles[i].is_empty() { &self.fields[i] } else { &self.titles[i] }.to_string())
            .collect();
        let at = fields.iter().position(|&i| i == def as usize).unwrap_or(0);
        (fields, labels, at)
    }
}
