//! workspace.go: indicator templates and saved layouts. Owner: settings.
//!
//! Ported by the lead: the types, `clone_chart`, `fix_kept`, `keep_named`,
//! `put_named`.

use serde::{Deserialize, Serialize};

use crate::{
    indicator::{Indicator, fix_indicators, kind_of},
    layout::{MAX_CELLS, SyncSettings, layout_of},
    model::Model,
    settings::{ChartSettings, Settings},
};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct IndTemplate {
    pub name: String,
    pub indicators: Vec<Indicator>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Workspace {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub layout: String,
    pub charts: Vec<ChartSettings>,
    pub active: i64,
    pub sync: SyncSettings,
    /// The layout's splits as dragged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<Option<Vec<f64>>>,
}

/// `cs` sharing nothing with it.
pub fn clone_chart(cs: &ChartSettings) -> ChartSettings {
    cs.clone()
}

/// Drops those with no name and, of those named alike, the earlier.
pub fn keep_named<T>(list: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(list.len());
    for v in list {
        if name(&v).trim().is_empty() {
            continue;
        }
        out.retain(|o| name(o) != name(&v));
        out.push(v);
    }
    out
}

/// `list` with `v` in place of the one named alike, else at the end.
pub fn put_named<T: Clone>(list: &[T], v: T, name: impl Fn(&T) -> &str) -> Vec<T> {
    let mut out = list.to_vec();
    match out.iter().position(|o| name(o) == name(&v)) {
        Some(i) => out[i] = v,
        None => out.push(v),
    }
    out
}

/// Fits what a damaged file holds: no name, a name kept twice (the last wins,
/// as saving again under it does), charts too few for the layout or more than
/// there can be.
pub fn fix_kept(s: &mut Settings) {
    s.templates = keep_named(std::mem::take(&mut s.templates), |t| &t.name);
    for t in &mut s.templates {
        t.indicators = fix_indicators(std::mem::take(&mut t.indicators));
    }
    s.workspaces = keep_named(std::mem::take(&mut s.workspaces), |w| &w.name);
    s.workspaces.retain(|w| !w.charts.is_empty());
    for w in &mut s.workspaces {
        w.charts.truncate(MAX_CELLS);
        w.charts.iter_mut().for_each(ChartSettings::fix);
        let n = layout_of(&w.layout).1;
        if n == 1 {
            w.layout.clear(); // one chart, or a name this version does not know
        }
        while w.charts.len() < n {
            w.charts.push(clone_chart(&w.charts[0]));
        }
        w.active = w.active.clamp(0, n as i64 - 1);
    }
    if !s.workspaces.iter().any(|w| w.name == s.workspace) {
        s.workspace.clear();
    }
}

impl Model {
    /// Keeps the active chart's indicators as `name`.
    pub fn save_template(&mut self, name: &str) {
        let name = name.trim();
        let indicators = self.active_cell().indicators.clone();
        if name.is_empty() || indicators.is_empty() {
            return;
        }
        let tp = IndTemplate { name: name.into(), indicators };
        self.set.templates = put_named(&self.set.templates, tp, |t| &t.name);
        self.save();
    }

    /// Puts `tp`'s indicators on the chart in place of its own, as
    /// TradingView's templates do; `adding`, after its own.
    pub fn apply_template(&mut self, tp: &IndTemplate, adding: bool) {
        let mut add = tp.indicators.clone();
        let Some(c) = self.c_mut() else { return };
        if !adding {
            c.indicators = fix_indicators(add);
            c.series.clear();
            c.pane_views.clear();
        } else {
            for ind in &mut add {
                ind.id = 0; // numbered after the chart's own
            }
            let mut all = std::mem::take(&mut c.indicators);
            all.extend(add);
            c.indicators = fix_indicators(all);
        }
        self.save();
        self.publish_ui();
    }

    pub fn delete_template(&mut self, name: &str) {
        self.set.templates.retain(|t| t.name != name);
        self.save();
    }

    /// The indicators' short names, as a name to start from.
    pub fn default_template_name(&self) -> String {
        let parts: Vec<String> = self.active_cell().indicators.iter().filter_map(|i| kind_of(&i.kind).map(|k| k.short.clone())).collect();
        let name = parts.join(" + ");
        match name.char_indices().nth(40) {
            Some((at, _)) => format!("{}…", &name[..at]),
            None => name,
        }
    }

    pub fn save_workspace(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let mut tab = self.tab_shown();
        tab.charts.truncate(layout_of(&tab.layout).1);
        let workspace = Workspace {
            name: name.into(), layout: tab.layout, charts: tab.charts,
            active: tab.active, sync: tab.sync, splits: tab.splits,
        };
        self.set.workspaces = put_named(&self.set.workspaces, workspace, |w| &w.name);
        self.set.workspace = name.into();
        self.save();
    }

    pub fn delete_workspace(&mut self, name: &str) {
        self.set.workspaces.retain(|w| w.name != name);
        if self.set.workspace == name {
            self.set.workspace.clear();
        }
        self.save();
    }

    pub fn restore_workspace(&mut self, name: &str, new_tab: bool) {
        let Some(w) = self.set.workspaces.iter().find(|w| w.name == name) else { return };
        let ts = self.tab_from(w);
        self.set.workspace = name.into();
        if new_tab {
            self.add_tab(ts);
        } else {
            self.replace_current_tab(ts);
        }
    }
}
