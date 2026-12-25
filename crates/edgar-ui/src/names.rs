//! Chinese names of the service's columns and tables. In English the
//! service's own labels are shown.

use rb_edgar::Column;
use rb_lang::is_english;

#[rustfmt::skip]
const NAMES: &[(&str, &str)] = &[
    ("revenue", "营业收入"), ("cost_of_revenue", "营业成本"), ("gross_profit", "毛利"),
    ("research_and_development", "研发费用"), ("sga", "销售及管理费用"), ("selling_and_marketing", "销售费用"),
    ("general_and_administrative", "管理费用"), ("operating_expenses", "营业费用"), ("costs_and_expenses", "成本与费用合计"),
    ("net_interest_income", "净利息收入"), ("noninterest_income", "非利息收入"), ("noninterest_expense", "非利息支出"),
    ("provision_for_credit_losses", "信用减值准备"), ("operating_income", "营业利润"), ("interest_expense", "利息支出"),
    ("nonoperating_income", "营业外收支"), ("pretax_income", "税前利润"), ("income_tax", "所得税"),
    ("net_income_incl_nci", "含少数股东净利润"), ("net_income_nci", "少数股东损益"), ("net_income", "净利润"),
    ("net_income_common", "普通股股东净利润"), ("eps_basic", "基本每股收益"), ("eps_diluted", "稀释每股收益"),
    ("dividends_per_share", "每股股利"), ("shares_basic", "加权平均股数（基本）"), ("shares_diluted", "加权平均股数（稀释）"),
    ("cash", "现金及等价物"), ("short_term_investments", "短期投资"), ("receivables", "应收账款"), ("inventory", "存货"),
    ("total_current_assets", "流动资产合计"), ("ppe", "固定资产"), ("goodwill", "商誉"), ("intangibles", "无形资产"),
    ("long_term_investments", "长期投资"), ("total_assets", "资产总计"), ("accounts_payable", "应付账款"),
    ("deferred_revenue", "递延收入"), ("short_term_borrowings", "短期借款"), ("current_long_term_debt", "一年内到期的长期负债"),
    ("long_term_debt", "长期借款"), ("total_current_liabilities", "流动负债合计"), ("total_liabilities", "负债合计"),
    ("stockholders_equity", "股东权益"), ("total_equity", "权益合计"), ("retained_earnings", "留存收益"),
    ("total_debt", "有息负债"), ("shares_outstanding", "流通股数"),
    ("operating_cash_flow", "经营现金流"), ("investing_cash_flow", "投资现金流"), ("financing_cash_flow", "筹资现金流"),
    ("capital_expenditures", "资本开支"), ("free_cash_flow", "自由现金流"), ("dividends_paid", "支付股利"),
    ("share_buybacks", "股票回购"), ("depreciation_amortization", "折旧与摊销"), ("share_based_compensation", "股权激励费用"),
    ("gross_margin", "毛利率"), ("operating_margin", "营业利润率"), ("net_margin", "净利率"), ("fcf_margin", "自由现金流率"),
    ("revenue_growth", "营收同比"), ("net_income_growth", "净利润同比"), ("eps_growth", "每股收益同比"),
    ("return_on_equity", "净资产收益率"), ("return_on_assets", "总资产收益率"), ("effective_tax_rate", "实际税率"),
    ("payout_ratio", "股利支付率"), ("current_ratio", "流动比率"), ("debt_to_equity", "负债权益比"), ("liabilities_to_assets", "资产负债率"),
    ("accession", "受理号"), ("form", "表格"), ("filed", "提交日期"), ("period", "期间"), ("accepted", "受理时间"),
    ("company", "公司"), ("description", "说明"), ("items", "事项"), ("name", "名称"), ("ticker", "代码"), ("exchange", "交易所"),
    ("date", "日期"), ("insider", "内部人"), ("relationship", "关系"), ("officer_title", "职务"), ("security", "证券"),
    ("code", "代号"), ("action", "行为"), ("shares", "股数"), ("price", "价格"), ("value", "金额"), ("shares_after", "交易后持股"),
    ("issuer", "发行人"), ("class", "类别"), ("weight", "占比"), ("prior_shares", "上季股数"), ("share_change", "增减"),
    ("share_change_percent", "增减幅"), ("status", "状态"), ("holder", "持有人"), ("percent", "持股比例"), ("event", "事件"),
    ("seller", "出售人"), ("auditor", "审计师"), ("proposal", "议案"), ("amount", "金额"), ("confirmed", "定期报告已证实"), ("number", "数量"), ("statement", "报表"), ("line", "项目"),
    ("rank", "排名"), ("location", "所在地"), ("start", "开始"), ("end", "结束"), ("size", "大小"),
    ("deposits", "存款"),
    ("temporary_equity", "临时权益"),
    ("common_stock", "股本及资本公积"),
    ("aoci", "累计其他综合收益"),
    ("treasury_stock", "库存股"),
    ("minority_interest", "少数股东权益"),
    ("total_liabilities_and_equity", "负债和权益总计"),
    ("deferred_taxes", "递延所得税"),
    ("increase_receivables", "应收账款增加"),
    ("increase_inventory", "存货增加"),
    ("increase_payables", "应付账款增加"),
    ("acquisitions", "收购支出"),
    ("purchases_of_investments", "购买投资"),
    ("debt_issued", "借款所得"),
    ("debt_repaid", "偿还借款"),
    ("fx_effect", "汇率影响"),
    ("net_change_in_cash", "现金净变动"),
    ("cash_beginning", "期初现金"),
    ("cash_end", "期末现金"),
    ("beginning_equity", "期初权益"),
    ("ending_equity", "期末权益"),
    ("dividends", "股利"),
    ("stock_issued", "发行股票"),
    ("other_comprehensive_income", "其他综合收益"),
    ("foreign_currency", "外币折算"),
    ("securities", "证券"),
    ("hedges", "套期"),
    ("pension", "养老金"),
    ("comprehensive_income", "综合收益"),
    ("comprehensive_income_nci", "少数股东综合收益"),
    ("comprehensive_income_parent", "母公司股东综合收益"),
];

/// What a line is called, knowing its key: `d` may have it as a column.
pub(crate) fn of(d: &rb_edgar::Dataset, key: &str) -> String {
    let label = d.column(key).map(|c| c.label.clone())
        .or_else(|| d.missing.iter().find(|m| m.key == key).map(|m| m.label.clone()))
        .unwrap_or_else(|| key.replace('_', " "));
    column(&Column { key: key.to_owned(), label, ..Default::default() })
}

/// A column's heading in the language shown.
pub(crate) fn column(c: &Column) -> String {
    let label = if c.label.is_empty() { &c.key } else { &c.label };
    if is_english() {
        return label.clone();
    }
    NAMES.iter().find(|(key, _)| *key == c.key).map_or_else(|| label.clone(), |(_, name)| (*name).to_owned())
}

/// A group heading of a statement in the language shown.
pub(crate) fn group(label: &str) -> String {
    let name = match label {
        "Operating expenses" => "营业费用",
        "Banking" => "银行业务",
        "Profit" => "利润",
        "Per share" => "每股数据",
        "Assets" => "资产",
        "Liabilities" => "负债",
        "Equity" => "权益",
        "Operating" => "经营活动",
        "Investing" => "投资活动",
        "Financing" => "筹资活动",
        "Cash" => "现金",
        _ => label,
    };
    if is_english() { label } else { name }.to_owned()
}
