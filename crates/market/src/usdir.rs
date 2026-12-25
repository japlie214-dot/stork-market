//! The search finds US stocks and ETFs on the computer, without asking anyone
//! as one types (usdir.go): Nasdaq lists every security traded on its market,
//! NYSE's, Arca's and Cboe's listings too, about 11,000 once warrants, units,
//! rights and preferred shares are left out. The list is a megabyte, published
//! every day; OpenBar keeps it a week.

use std::collections::HashMap;

use rb_net::Http;

use crate::{instrument::Instrument, market::get};

const US_LIST_URL: &str = "https://www.nasdaqtrader.com/dynamic/SymDir/nasdaqtraded.txt";

/// Downloads Nasdaq's list, for [`parse_us_list`].
pub async fn us_list(http: &Http) -> anyhow::Result<Vec<u8>> {
    use anyhow::Context;
    let body = get(http, US_LIST_URL).await.context("nasdaq list")?;
    parse_us_list(&body).context("nasdaq list")?;
    Ok(body)
}

/// Reads Nasdaq's list into markets as OpenBar names them ("US:BRK-B": Yahoo
/// writes the class after a dash), with the popular ones marked, and adds the
/// popular ones it lacks.
pub fn parse_us_list(data: &[u8]) -> anyhow::Result<Vec<Instrument>> {
    let text = String::from_utf8_lossy(data);
    let (head, rest) = text.split_once('\n').unwrap_or((&text, ""));
    if rest.is_empty() || !head.starts_with("Nasdaq Traded|Symbol|Security Name|") {
        anyhow::bail!("not Nasdaq's list of symbols");
    }
    let mut at = HashMap::new();
    let mut out = Vec::new();
    for l in rest.lines() {
        let f: Vec<&str> = l.trim_end_matches('\r').splitn(9, '|').collect();
        if f.len() < 8 || f[7] == "Y" {
            continue; // Y: a test issue
        }
        let (code, name) = (f[1], f[2]);
        if !us_code(code) || other(code, name) {
            continue;
        }
        let code = code.replace('.', "-");
        if at.contains_key(&code) {
            continue;
        }
        at.insert(code.clone(), out.len());
        out.push(Instrument {
            id: format!("US:{code}"),
            ticker: code.clone(),
            code,
            tick: 0.01,
            name: short_name(name),
            ..Default::default()
        });
    }
    if out.len() < 1000 {
        anyhow::bail!("only {} symbols", out.len());
    }
    Ok(mark_popular(out, &at))
}

/// Marks the popular markets in `list` and adds those it lacks.
pub fn with_popular(list: Vec<Instrument>) -> Vec<Instrument> {
    let at = list.iter().enumerate().map(|(i, x)| (x.code.clone(), i)).collect();
    mark_popular(list, &at)
}

fn mark_popular(mut list: Vec<Instrument>, at: &HashMap<String, usize>) -> Vec<Instrument> {
    for (r, &(code, zh, py)) in POPULAR.iter().enumerate() {
        let i = at.get(code).copied().unwrap_or_else(|| {
            list.push(Instrument { id: format!("US:{code}"), code: code.into(), ticker: code.into(), tick: 0.01, ..Default::default() });
            list.len() - 1
        });
        (list[i].alias, list[i].pinyin, list[i].rank) = (zh.into(), py.into(), r + 1);
    }
    list
}

// Whether `code` is a stock's or an ETF's, BRK.B's class and all, not a
// preferred share's (ABR$D) or a when-issued one's.
fn us_code(code: &str) -> bool {
    !code.is_empty() && code.matches('.').count() <= 1 && code.bytes().all(|b| b.is_ascii_uppercase() || b == b'.')
}

// Whether a security is a warrant, a unit or a right, by its code (ACME.W,
// ACME.U, ACME.RT) or its name: things the search would bury the stocks under.
fn other(code: &str, name: &str) -> bool {
    if let Some((_, class)) = code.split_once('.')
        && class.starts_with(['W', 'U', 'R'])
    {
        return true;
    }
    let lower = name.to_lowercase();
    let mut last = "";
    for x in lower.split([' ', ',', '-']).filter(|x| !x.is_empty()) {
        last = x;
        if matches!(x, "warrant" | "warrants" | "unit" | "units") {
            return true;
        }
    }
    matches!(last, "" | "right" | "rights")
}

// Drops what Nasdaq's names say after the company: "Meta Platforms, Inc. -
// Class A Common Stock" is "Meta Platforms, Inc.".
pub(crate) fn short_name(name: &str) -> String {
    let mut name = name;
    let mut cut = |s: &str| {
        if let Some(i) = name.find(s).filter(|&i| i > 0) {
            name = &name[..i];
        }
    };
    for s in [
        " - ", " New Common", " Common Stock", " Common stock", " Common Shares", " Ordinary Shares", " Ordinary Share",
        " American Depositary", " American depositary", " Capital Stock",
    ] {
        cut(s);
    }
    let joined = name.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches([' ', ',']).to_owned()
}

/// The popular markets alone, for the search until the list is in.
pub fn popular_only() -> Vec<Instrument> {
    with_popular(Vec::new())
}

/// The US stocks and ETFs looked up most, by people in China not least, with
/// the Chinese names they go by and those names' pinyin, a syllable a word
/// (code, names, pinyin): the search puts them first among as good matches, and
/// finds them by those names, typed or spelled (ywd, yingweida: 英伟达).
pub const POPULAR: &[(&str, &str, &str)] = &[
    ("NVDA", "英伟达", "ying wei da"),
    ("TSLA", "特斯拉", "te si la"),
    ("AAPL", "苹果", "ping guo"),
    ("SPY", "标普500ETF", "biao pu"),
    ("QQQ", "纳指100ETF", "na zhi"),
    ("MSFT", "微软", "wei ruan"),
    ("AMZN", "亚马逊", "ya ma xun"),
    ("META", "脸书 Meta", "lian shu"),
    ("GOOGL", "谷歌", "gu ge"),
    ("GOOG", "谷歌C", "gu ge"),
    ("AMD", "超威半导体", "chao wei ban dao ti"),
    ("AVGO", "博通", "bo tong"),
    ("TSM", "台积电", "tai ji dian"),
    ("PLTR", "帕兰提尔", "pa lan ti er"),
    ("MSTR", "微策略", "wei ce lve"),
    ("COIN", "Coinbase", ""),
    ("NFLX", "奈飞", "nai fei"),
    ("BABA", "阿里巴巴", "a li ba ba"),
    ("PDD", "拼多多", "pin duo duo"),
    ("JD", "京东", "jing dong"),
    ("BIDU", "百度", "bai du"),
    ("NIO", "蔚来", "wei lai"),
    ("LI", "理想汽车", "li xiang qi che"),
    ("XPEV", "小鹏汽车", "xiao peng qi che"),
    ("BILI", "哔哩哔哩 B站", "bi li bi li"),
    ("NTES", "网易", "wang yi"),
    ("TME", "腾讯音乐", "teng xun yin yue"),
    ("FUTU", "富途", "fu tu"),
    ("TCOM", "携程", "xie cheng"),
    ("BEKE", "贝壳", "bei ke"),
    ("ZTO", "中通快递", "zhong tong kuai di"),
    ("YUMC", "百胜中国", "bai sheng zhong guo"),
    ("BRK-B", "伯克希尔", "bo ke xi er"),
    ("JPM", "摩根大通", "mo gen da tong"),
    ("V", "维萨 Visa", "wei sa"),
    ("MA", "万事达", "wan shi da"),
    ("LLY", "礼来", "li lai"),
    ("UNH", "联合健康", "lian he jian kang"),
    ("XOM", "埃克森美孚", "ai ke sen mei fu"),
    ("WMT", "沃尔玛", "wo er ma"),
    ("COST", "好市多 Costco", "hao shi duo"),
    ("INTC", "英特尔", "ying te er"),
    ("ORCL", "甲骨文", "jia gu wen"),
    ("QCOM", "高通", "gao tong"),
    ("MU", "美光", "mei guang"),
    ("ARM", "安谋", "an mou"),
    ("SMCI", "超微电脑", "chao wei dian nao"),
    ("ASML", "阿斯麦", "a si mai"),
    ("CRM", "赛富时", "sai fu shi"),
    ("ADBE", "奥多比", "ao duo bi"),
    ("HOOD", "罗宾汉", "luo bin han"),
    ("UBER", "优步", "you bu"),
    ("ABNB", "爱彼迎", "ai bi ying"),
    ("DIS", "迪士尼", "di shi ni"),
    ("NKE", "耐克", "nai ke"),
    ("KO", "可口可乐", "ke kou ke le"),
    ("PEP", "百事", "bai shi"),
    ("MCD", "麦当劳", "mai dang lao"),
    ("SBUX", "星巴克", "xing ba ke"),
    ("BA", "波音", "bo yin"),
    ("GS", "高盛", "gao sheng"),
    ("MS", "摩根士丹利", "mo gen shi dan li"),
    ("BAC", "美国银行", "mei guo yin hang"),
    ("C", "花旗", "hua qi"),
    ("PYPL", "贝宝 PayPal", "bei bao"),
    ("F", "福特", "fu te"),
    ("GM", "通用汽车", "tong yong qi che"),
    ("RIVN", "Rivian", ""),
    ("SOFI", "SoFi", ""),
    ("CRWD", "CrowdStrike", ""),
    ("VOO", "先锋标普500ETF", "xian feng biao pu"),
    ("IWM", "罗素2000ETF", "luo su"),
    ("DIA", "道指ETF", "dao zhi"),
    ("TQQQ", "三倍做多纳指", "san bei zuo duo na zhi"),
    ("SQQQ", "三倍做空纳指", "san bei zuo kong na zhi"),
    ("SOXL", "三倍做多半导体", "san bei zuo duo ban dao ti"),
    ("SOXS", "三倍做空半导体", "san bei zuo kong ban dao ti"),
    ("SMH", "半导体ETF", "ban dao ti"),
    ("ARKK", "方舟创新ETF", "fang zhou chuang xin"),
    ("GLD", "黄金ETF", "huang jin"),
    ("SLV", "白银ETF", "bai yin"),
    ("TLT", "20年美债ETF", "nian mei zhai"),
    ("UVXY", "恐慌指数ETF", "kong huang zhi shu"),
    ("KWEB", "中概互联网ETF", "zhong gai hu lian wang"),
    ("FXI", "中国大盘股ETF", "zhong guo da pan gu"),
    ("YINN", "三倍做多中国", "san bei zuo duo zhong guo"),
    ("IBIT", "比特币ETF", "bi te bi"),
    ("ETHA", "以太坊ETF", "yi tai fang"),
    ("XLK", "科技ETF", "ke ji"),
    ("XLF", "金融ETF", "jin rong"),
    ("XLE", "能源ETF", "neng yuan"),
    ("SNDK", "闪迪", "shan di"),
    ("SKHY", "SK海力士 海力士", "hai li shi"),
    ("WDC", "西部数据", "xi bu shu ju"),
    ("STX", "希捷科技 希捷", "xi jie ke ji"),
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Nasdaq's list with `n` made-up stocks and the lines given.
    pub(crate) fn fake_us_list(n: usize, lines: &[&str]) -> Vec<u8> {
        let mut b = String::from("Nasdaq Traded|Symbol|Security Name|Listing Exchange|Market Category|ETF|Round Lot Size|Test Issue|Financial Status|CQS Symbol|NASDAQ Symbol|NextShares\n");
        let letter = |i: usize| (b'A' + (i % 26) as u8) as char;
        for i in 0..n {
            b += &format!("Y|Z{}{}{}|Made Up {i} Inc. Common Stock|N| |N|100|N||Z|Z|N\n", letter(i / 676), letter(i / 26), letter(i));
        }
        for l in lines {
            b += l;
            b += "\n";
        }
        b += "File Creation Time: 1029202604:01|||||||||||\n";
        b.into_bytes()
    }

    // The list keeps stocks and ETFs, by Yahoo's codes and short names, and
    // leaves out test issues, preferred shares, warrants, units and rights.
    #[test]
    fn us_list_parses() {
        let list = parse_us_list(&fake_us_list(
            1000,
            &[
                "Y|AAPL|Apple Inc. - Common Stock|Q|Q|N|100|N|N||AAPL|N",
                "Y|BRK.B|Berkshire Hathaway Inc. New Common Stock|N| |N|100|N||BRK.B|BRK.B|N",
                "Y|PDD|PDD Holdings Inc. - American Depositary Shares|Q|Q|N|100|N|N||PDD|N",
                "Y|QQQ|Invesco QQQ Trust, Series 1|Q|G|Y|100|N|N||QQQ|N",
                "Y|ZZTEST|Test Issue Common Stock|Q|Q|N|100|Y|N||ZZTEST|N",
                "Y|ABR$D|Arbor Realty Trust 6.375% Series D Preferred Stock|N| |N|100|N||ABRpD|ABR$D|N",
                "Y|AAC.W|Ares Acquisition Corporation III Redeemable warrants, each whole warrant exercisable for one Class A ordinary share at|N| |N|100|N||AAC.W|AAC.W|N",
                "Y|ACAQU|Acme Acquisition Corp - Units|Q|S|N|100|N|N||ACAQU|N",
                "Y|ACAQR|Acme Acquisition Corp - Rights|Q|S|N|100|N|N||ACAQR|N",
                "Y|UNH|UnitedHealth Group Incorporated Common Stock (DE)|N| |N|100|N||UNH|UNH|N",
                "Y|ACME.U|Acme Acquisition Corp|N| |N|100|N||ACME.U|ACME.U|N", // a unit by its code alone
            ],
        ))
        .unwrap();
        let by: HashMap<&str, &Instrument> = list.iter().map(|i| (i.code.as_str(), i)).collect();
        for (code, name) in [
            ("AAPL", "Apple Inc."),
            ("BRK-B", "Berkshire Hathaway Inc."),
            ("PDD", "PDD Holdings Inc."),
            ("QQQ", "Invesco QQQ Trust, Series 1"),
            ("UNH", "UnitedHealth Group Incorporated"),
        ] {
            let i = by[code];
            assert_eq!((i.name.as_str(), i.id.clone(), i.ticker.as_str(), i.tick), (name, format!("US:{code}"), code, 0.01));
        }
        for code in ["ZZTEST", "ABR$D", "AAC.W", "AAC-W", "ACAQU", "ACAQR", "ACME-U"] {
            assert!(!by.contains_key(code), "{code} is in the list");
        }
        assert_eq!((by["AAPL"].alias.as_str(), by["AAPL"].rank, by["NVDA"].rank, by["NVDA"].alias.as_str()), ("苹果", 3, 1, "英伟达"));
        // the made up, the five kept, the popular but those five
        assert_eq!(list.len(), 1000 + 5 + POPULAR.len() - 5);
        for bad in [b"<html>Access denied</html>".to_vec(), fake_us_list(10, &[])] {
            assert!(parse_us_list(&bad).is_err());
        }
    }
}
