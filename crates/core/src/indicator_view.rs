//! indicator_view.go: templates, favourites and the search of the list of
//! indicators, what of it is logic. Owner: indicators.

use crate::{model::Model, style::{Choice, opt}};

pub const LEGEND_INPUTS: usize = 40;
pub const IND_PAGE_FAV: &str = "收藏";
pub const IND_PAGE_MINE: &str = "我的脚本";
pub const IND_PAGE_TPL: &str = "指标模板";
pub const IND_PAGE_ALL: &str = "全部";
/// The settings dialog's tabs.
pub const IND_TABS: [&str; 3] = ["输入", "样式", "可见范围"];
pub const PRECISION_OPTS: [Choice; 10] = [opt("", "系统预设"), opt("0", "0"), opt("1", "1"), opt("2", "2"), opt("3", "3"),
    opt("4", "4"), opt("5", "5"), opt("6", "6"), opt("7", "7"), opt("8", "8")];

impl Model {}
