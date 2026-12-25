//! share.go: a chart's snapshot as a file or a link. Owner: api and edgar.
//! It is built field by field from the chart, never from the settings, so no
//! account, password, token or API key can ride along. Nothing is uploaded.

use std::{collections::BTreeMap, io::{Read as _, Write as _}, path::Path};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rb_lang::{t, tf};
use serde::{Deserialize, Serialize};

use crate::{
    bundle::BUNDLE_APP, chart::interval_of, drawing::{Drawing, tool_of}, host::FileKind, indicator::{Indicator, fix_indicators, kind_of},
    model::Model, notes::ChartNote,
};

pub const SNAPSHOT_KIND: &str = "chart";
pub const SNAPSHOT_VERSION: i64 = 1;
pub const SHARE_SCHEME: &str = "openbar://chart/v1/";
/// A link longer than this, or one unpacking past `MAX_SNAPSHOT`, is refused
/// before it is read further: a small link can unzip huge.
pub const MAX_SHARE_LINK: usize = 512 << 10;
pub const MAX_SNAPSHOT: usize = 4 << 20;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSnapshot {
    pub app: String,
    pub kind: String,
    pub version: i64,
    pub symbol: String,
    pub interval: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub chart_type: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub indicators: Vec<Indicator>,
    /// By file name in the indicators folder.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scripts: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drawings: Vec<Drawing>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ChartNote>,
}

/// The 分享图表 dialog's.
#[derive(Debug, Clone, Default)]
pub struct ShareState {
    pub open: bool,
    /// The link pasted to open.
    pub link: String,
    pub message: String,
    pub failed: bool,
    /// Bumped by each change the dialog shows.
    pub rev: u64,
}

pub fn encode_share_link(sn: &ChartSnapshot) -> anyhow::Result<String> {
    let raw = serde_json::to_vec(sn)?;
    let mut zw = GzEncoder::new(Vec::new(), Compression::best());
    zw.write_all(&raw)?;
    Ok(format!("{SHARE_SCHEME}{}", URL_SAFE_NO_PAD.encode(zw.finish()?)))
}

/// The snapshot a link holds, refusing what is not one, is damaged, or is too
/// big, packed or unpacked.
pub fn decode_share_link(link: &str) -> anyhow::Result<ChartSnapshot> {
    let Some(body) = link.trim().strip_prefix(SHARE_SCHEME) else {
        anyhow::bail!(t("这不是 OpenBar 的图表分享链接"));
    };
    if body.len() > MAX_SHARE_LINK {
        anyhow::bail!(t("分享链接太长"));
    }
    let damaged = || anyhow::anyhow!(t("分享链接已损坏"));
    // Go's decoder passes over line breaks a chat may have wrapped it with.
    let body: String = body.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    let packed = URL_SAFE_NO_PAD.decode(body).map_err(|_| damaged())?;
    let mut raw = Vec::new();
    GzDecoder::new(packed.as_slice()).take(MAX_SNAPSHOT as u64 + 1).read_to_end(&mut raw).map_err(|_| damaged())?;
    parse_snapshot(&raw)
}

/// Reads a snapshot file or a link's, keeping of its drawings and notes those
/// that can be shown.
pub fn parse_snapshot(raw: &[u8]) -> anyhow::Result<ChartSnapshot> {
    if raw.len() > MAX_SNAPSHOT {
        anyhow::bail!(t("图表快照太大"));
    }
    let mut sn = match serde_json::from_slice::<ChartSnapshot>(raw) {
        Ok(sn) if sn.app == BUNDLE_APP && sn.kind == SNAPSHOT_KIND => sn,
        _ => anyhow::bail!(t("这不是 OpenBar 的图表快照")),
    };
    if sn.version < 1 || sn.version > SNAPSHOT_VERSION {
        anyhow::bail!(t("这个图表快照来自更新版本的 OpenBar，请先升级"));
    }
    if !valid_symbol(&sn.symbol) {
        anyhow::bail!(t("图表快照里的品种不对"));
    }
    if interval_of(&sn.interval).is_none() {
        anyhow::bail!(t("图表快照里的周期不对"));
    }
    for name in sn.scripts.keys() {
        let plain = Path::new(name).file_name().is_some_and(|f| f == name.as_str());
        let pine = Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("pine"));
        if !plain || name.contains(['/', '\\', ':']) || name.starts_with('.') || !pine {
            anyhow::bail!(tf!("图表快照里的脚本名不对：%s", name));
        }
    }
    sn.drawings.retain(|d| match tool_of(&d.kind) {
        Some(tool) if tool.points <= 0 => d.pts.len() >= 2,
        Some(tool) => d.pts.len() == tool.points as usize,
        None => false,
    });
    sn.notes.retain(ChartNote::valid);
    Ok(sn)
}

fn valid_symbol(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl Model {
    /// The active chart as a `ChartSnapshot`.
    pub fn share_snapshot(&self) -> ChartSnapshot {
        let c = self.active_cell();
        let mut sn = ChartSnapshot {
            app: BUNDLE_APP.into(),
            kind: SNAPSHOT_KIND.into(),
            version: SNAPSHOT_VERSION,
            symbol: c.symbol.clone(),
            interval: c.interval.clone(),
            chart_type: self.set.chart.kind.clone(),
            indicators: c.indicators.clone(),
            scripts: BTreeMap::new(),
            drawings: self.set.drawings.get(&c.symbol).cloned().unwrap_or_default(),
            notes: self.set.notes.get(&c.symbol).cloned().unwrap_or_default(),
        };
        for ind in &sn.indicators {
            let Some(k) = kind_of(&ind.kind).filter(|k| !k.custom.is_empty()) else { continue };
            if let (Ok(src), Some(name)) = (std::fs::read_to_string(&k.custom), Path::new(&k.custom).file_name()) {
                sn.scripts.insert(name.to_string_lossy().into_owned(), src);
            }
        }
        sn
    }

    /// Shows `sn` on the active chart: its scripts go into the indicators
    /// folder, a script named alike that differs staying as it is (the names
    /// of those are returned); its market, bars, type and indicators become
    /// the chart's; its drawings and notes join this machine's of the market,
    /// once each.
    pub fn apply_snapshot(&mut self, sn: &ChartSnapshot) -> anyhow::Result<Vec<String>> {
        let mut kept = Vec::new();
        if !sn.scripts.is_empty() {
            let Some(dir) = self.indicators_dir() else { anyhow::bail!(t("没有放指标的文件夹")) };
            std::fs::create_dir_all(&dir)?;
            for (name, src) in &sn.scripts {
                let path = dir.join(name);
                if let Ok(have) = std::fs::read(&path) {
                    if have != src.as_bytes() {
                        kept.push(name.clone());
                    }
                    continue;
                }
                crate::settings::write_atomic(&path, src.as_bytes(), 0o644)?;
            }
            let (files, _) = crate::custom::read_scripts(&dir, &Default::default());
            self.take_scripts(files, true);
        }
        self.open_synced(&sn.symbol, &sn.interval);
        if let Some(c) = self.c_mut() {
            c.indicators = fix_indicators(sn.indicators.clone());
            c.series.clear();
            c.pane_views.clear();
        }
        if sn.chart_type != self.set.chart.kind {
            self.set.chart.kind = sn.chart_type.clone();
            self.set.chart.fix();
        }
        let mut ds = self.set.drawings.get(&sn.symbol).cloned().unwrap_or_default();
        for d in &sn.drawings {
            if !ds.iter().any(|x| x.kind == d.kind && x.pts == d.pts) {
                self.draw.next_id += 1;
                ds.push(Drawing { id: self.draw.next_id, ..d.clone() });
            }
        }
        if !ds.is_empty() {
            self.set.drawings.insert(sn.symbol.clone(), ds);
        }
        let mut ns = self.set.notes.get(&sn.symbol).cloned().unwrap_or_default();
        for n in &sn.notes {
            if !ns.iter().any(|x| x.text == n.text && x.created_at == n.created_at) {
                self.notes.id = self.notes.id.max(crate::notes::max_note_id(&self.set.notes)) + 1;
                ns.push(ChartNote { id: self.notes.id, ..n.clone() });
            }
        }
        if !ns.is_empty() {
            self.set.notes.insert(sn.symbol.clone(), ns);
        }
        self.save();
        Ok(kept)
    }

    pub fn open_share(&mut self) {
        self.share = ShareState { open: true, rev: self.share.rev + 1, ..Default::default() };
        self.publish_ui();
    }

    fn share_said(&mut self, message: String, failed: bool) {
        (self.share.message, self.share.failed) = (message, failed);
        self.share.rev += 1;
        self.publish_ui();
    }

    /// Applies `sn` and says how it went.
    fn share_opened(&mut self, sn: anyhow::Result<ChartSnapshot>) {
        match sn.and_then(|sn| Ok((self.apply_snapshot(&sn)?, sn.symbol))) {
            Ok((kept, symbol)) => {
                let mut msg = tf!("已打开 %s 的图表快照", self.alert_name(&symbol));
                if !kept.is_empty() {
                    msg += &tf!("；本机已有同名脚本，保留了本机版本：%s", kept.join(", "));
                }
                self.share_said(msg, false);
            }
            Err(e) => self.share_said(e.to_string(), true),
        }
    }

    pub fn export_snapshot(&mut self) {
        let sn = self.share_snapshot();
        let Ok(data) = serde_json::to_vec_pretty(&sn) else { return };
        let name = format!("OpenBar-{}-{}.json", sn.symbol.replace([':', '/', '\\'], "_"), sn.interval);
        match self.host.save_file(FileKind::Snapshot, &name, &data) {
            Err(e) => self.share_said(tf!("导出失败：%s", e), true),
            Ok(path) if !path.is_empty() => self.share_said(tf!("图表快照已导出到 %s", path), false),
            Ok(_) => {}
        }
    }

    pub fn import_snapshot(&mut self) {
        match self.host.open_file(FileKind::Snapshot) {
            Err(e) => self.share_said(tf!("导入失败：%s", e), true),
            Ok(Some(data)) => self.share_opened(parse_snapshot(&data)),
            Ok(None) => {}
        }
    }

    pub fn copy_share_link(&mut self) {
        match encode_share_link(&self.share_snapshot()) {
            Ok(link) => {
                self.host.copy_text(&link);
                self.share_said(tf!("分享链接已复制（%d 个字符）", link.len()), false);
            }
            Err(e) => self.share_said(e.to_string(), true),
        }
    }

    pub fn open_share_link(&mut self) {
        let sn = decode_share_link(&self.share.link);
        self.share_opened(sn);
    }
}
