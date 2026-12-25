//! Equity and commodity perpetuals (Binance TRADIFI_PERPETUAL, Bitget RWA)
//! carry their own order-size rules, different from the crypto rule book in
//! spec.go. Generated from the exchanges' public contract endpoints on
//! 2026-12-07; refresh the lists when new symbols are listed.

use crate::{Exchange, spec::Book, spec::add_rwa as add};

#[rustfmt::skip]
pub(crate) fn register(book: &mut Book) {
    add(book, Exchange::Binance, 0.01, 0.01, &[
        "AAOI", "AAPL", "ABBV", "ACN", "ADBE", "AGPU", "AKAM", "ALAB", "AMAT", "AMC", "AMD", "AMDL",
        "AMGN", "AMZN", "ANDD", "ANET", "ANT", "ANTHROPIC", "ANUU", "APLD", "APP", "ARM", "ARTY",
        "ASE", "ASML", "ASTS", "AVGO", "AXTI", "BABA", "BAC", "BBX", "BE", "BITO", "BMNR", "BNC",
        "BOT", "BRKB", "BSP", "BWET", "BX", "BYD", "BZ", "CAT", "CBRS", "CCJ", "CEG", "CIEN", "CL",
        "COHR", "COIN", "COST", "CRCL", "CRDO", "CRM", "CRML", "CRWD", "CRWV", "CSCO",
        "CSOPSAMSUNG2L", "CSOPSKHYNIX2L", "CVNA", "CXMT", "CYPH", "DAMD", "DDOG", "DELL", "DIS",
        "DJT", "DKNG", "DRAM", "EBAY", "EIDO", "EQT", "ETN", "EWJ", "EWT", "EWY", "EWZ", "EWZS",
        "FLEX", "FLNC", "FOXCONN", "FRHC", "FWDI", "GDX", "GEV", "GIGADEV", "GLW", "GME", "GOOGL",
        "GPRO", "GS", "GTLB", "HANMI", "HD", "HIMS", "HK0625", "HK0700", "HK0992", "HK1810",
        "HK1888", "HOOD", "HPE", "HUT", "HYUNDAI", "IBIT", "IBKR", "IBM", "IGV", "INTC", "INTW",
        "IONQ", "IREN", "IWM", "JNJ", "JPM", "KLAC", "KO", "KODEX200", "KORU", "KSTR", "KUAISHOU",
        "LGELECTRONICS", "LITE", "LLY", "LRCX", "LYTE", "MARA", "MCD", "MDB", "MDT", "MEDIATEK",
        "MEITUAN", "MELI", "META", "MINIMAX", "MOONSHOT", "MP", "MRK", "MRNA", "MRVL", "MSFT",
        "MSTR", "MSTU", "MU", "MUU", "MVLL", "NAVER", "NBIS", "NET", "NFLX", "NIO", "NKE", "NOK",
        "NOW", "NU", "NVD", "NVDA", "NVDL", "NVO", "OKLO", "ONDS", "OPENAI", "ORCL", "OURA", "OXY",
        "PANW", "PATH", "PAYP", "PDD", "PENG", "PFE", "PLTR", "POPMART", "PYPL", "QCOM", "QNTX",
        "QQQ", "RAM", "RDDT", "RDW", "RIVN", "RKLB", "RUM", "SAMSUNG", "SAMSUNGEM", "SECZ", "SHAZ",
        "SHOP", "SKDD", "SKHY", "SKHYNIX", "SKUU", "SMCI", "SMH", "SMR", "SNDK", "SNOW", "SNPS",
        "SNXX", "SOFI", "SONY", "SOXL", "SOXS", "SOXX", "SPCX", "SPY", "SQQQ", "STM", "STRC",
        "STXX", "TBT", "TEAM", "TEM", "TENCENT", "TER", "TMF", "TQQQ", "TSLA", "TSLL", "TSM",
        "TTWO", "TWST", "TXN", "TZA", "UBER", "UNH", "UNITREE", "URNM", "USAR", "USDBRL", "USDEX",
        "UVXY", "V", "VKTX", "VRT", "VST", "WDC", "WEN", "WMT", "XBI", "XIAOMI", "XLE", "XOM",
        "ZCSH", "ZHIPU", "ZHONGJI", "ZM", "ZS",
    ]);
    add(book, Exchange::Binance, 0.001, 0.001, &[
        "XAG", "XAU", "XPD", "XPT",
    ]);
    add(book, Exchange::Binance, 0.1, 0.1, &[
        "COPPER", "NATGAS",
    ]);
    add(book, Exchange::Bitget, 0.01, 0.01, &[
        "AAL", "AAOI", "AAPL", "AAPU", "ABBV", "ABNB", "ACHR", "ACNSTOCK", "ADBE", "ADI",
        "ADVANTEST", "AEHR", "AGPU", "AKAM", "AKESOHKD", "ALAB", "AMAT", "AMC", "AMD", "AMGN",
        "AMKR", "AMZN", "AMZU", "ANET", "ANT", "ANTD", "ANTO", "APD", "APLD", "APP", "ARM", "ARQQ",
        "ARTY", "ASML", "ASTS", "ASX", "AVAV", "AVGO", "AXON", "AXTI", "BA", "BABA", "BAC",
        "BBSTOCK", "BE", "BEONEHKD", "BHARTIARTL", "BHP", "BIDU", "BILIHKD", "BIRENHKD", "BKNG",
        "BLSH", "BMNR", "BNC", "BOT", "BOTZ", "BP", "BRKB", "BSP", "BUD", "BWET", "BX", "BYD", "BZ",
        "CAT", "CATLHKD", "CBRS", "CCJ", "CCL", "CEG", "CGNX", "CIEN", "CL", "CLS", "CLSK", "CMCSA",
        "COHR", "COIN", "CONL", "COP", "CORZ", "COST", "CPNG", "CRCL", "CRDO", "CRM", "CRML",
        "CRWD", "CRWV", "CSCO", "CSOPSK2LHKD", "CSOPSS2LHKD", "CSTOCK", "CSX", "CVNA", "CVXSTOCK",
        "CXMT", "DASHSTOCK", "DDOG", "DE", "DELL", "DFEN", "DHR", "DIASTOCK", "DIS", "DISK", "DJT",
        "DKNG", "DOOSBOT", "DOOSENER", "DRAM", "DXY", "DXYZ", "EBAY", "ECHO", "EIDO", "ELICE",
        "EQT", "ETN", "EUV", "EVEX", "EWH", "EWJ", "EWT", "EWY", "EWZ", "EWZS", "FASTRETAILING",
        "FCX", "FISV", "FLEX", "FLNC", "FLY", "FOXA", "FRHC", "FTNT", "FUTU", "FWDI", "FXI", "GDX",
        "GE", "GEV", "GFS", "GGLL", "GIGADEVICE", "GILD", "GLW", "GME", "GNRC", "GOOGL", "GPRO",
        "GS", "GTLB", "HANMI", "HD", "HDFCBANK", "HINDUNILVR", "HLT", "HONHAI", "HOOD", "HPE",
        "HPQ", "HUAHONGHKD", "HUT", "HYUNDAI", "IBB", "IBIT", "IBKR", "IBM", "ICICIBANK", "IGV",
        "ILUVATARHKD", "INDA", "INFQ", "INFY", "INTC", "INTW", "IONQ", "IREN", "ISRG", "ITUB",
        "IWM", "JD", "JEPQ", "JIO", "JMKE", "JNJ", "JOBY", "JPM", "JPMUFG", "JPSONY", "KAKAO",
        "KBFG", "KBHKD", "KIA", "KIOXIA", "KMB", "KO", "KOD", "KOPN", "KORU", "KSTR", "KTOS",
        "KUAISHOU", "KWEB", "LASERTEC", "LEN", "LENOVOHKD", "LGELECTRONICS", "LGENERGY", "LIN",
        "LITE", "LLY", "LMT", "LNG", "LRCX", "LT", "LWLG", "LYTE", "MA", "MAR", "MARA", "MCD",
        "MDB", "MDT", "MEDIATEK", "MEITUAN", "META", "METU", "MINIMAXHKD", "MO", "MOONSHOT", "MP",
        "MRK", "MRNA", "MRVL", "MS", "MSCI", "MSFT", "MSFU", "MSTR", "MSTU", "MU", "MUFG", "MURATA",
        "MUU", "MVLL", "NANYA", "NAVER", "NBIS", "NEM", "NET", "NETEASE", "NFLX", "NIO", "NKE",
        "NOC", "NOKSTOCK", "NOW", "NTAP", "NU", "NVDA", "NVDL", "NVO", "NVS", "OKLO", "OKTA",
        "ONDS", "ORCL", "OSS", "OURA", "OUST", "OXY", "PANW", "PATH", "PBR", "PCVX", "PDD", "PENG",
        "PEP", "PFE", "PG", "PL", "PLTR", "POET", "POLYMARKET", "POPMART", "PURR", "PYPL", "QBTS",
        "QCOM", "QLD", "QNTSTOCK", "QQQ", "QUBT", "RAM", "RDDT", "RDW", "RELIANCE", "RGTI", "RIO",
        "RIVN", "RKLB", "ROK", "RTXSTOCK", "RUM", "SAMSUNG", "SATL", "SBIN", "SBUX", "SDGR", "SECZ",
        "SGOV", "SHAZ", "SHEIN", "SHEINHKD", "SHOP", "SIMO", "SITM", "SKDD", "SKHY", "SKHYNIX",
        "SKUU", "SMCI", "SMH", "SMIC", "SMR", "SNOW", "SNPS", "SOFI", "SOFTBANK", "SONY", "SOXL",
        "SOXS", "SOXX", "SPCH", "SPCX", "SPIR", "SPOT", "SPY", "SQQQ", "SSPC", "STM", "STRC",
        "STXSTOCK", "SUMIELEC", "TAIYOYUDEN", "TBT", "TCS", "TEAM", "TEM", "TENCENT", "TENCENTHKD",
        "TER", "TLT", "TM", "TMF", "TOKYOEL", "TOYOTA", "TQQQ", "TSEM", "TSLA", "TSLL", "TSM",
        "TSTOCK", "TTWO", "TWASX", "TWDELTA", "TWLO", "TWST", "TWTSM", "TXN", "TZA", "UBER",
        "UBTECHHKD", "UNH", "UNITREE", "URNM", "USAR", "USDBRL", "USDESTOCK", "USDJPY", "UVXY", "V",
        "VALE", "VEEV", "VGTHKD", "VKTX", "VLO", "VOO", "VRT", "VST", "WALSIN", "WDC", "WEN", "WMT",
        "WUXIBIOHKD", "XAG", "XAU", "XAUT", "XBI", "XIAOMI", "XIAOMIHKD", "XLE", "XLF", "XLK",
        "XLU", "XLV", "XNDU", "XOM", "XP", "YAGEO", "YINN", "YOFCHKD", "ZCSH", "ZHIPU", "ZHIPUHKD",
        "ZHONGJI", "ZIJINHKD", "ZM", "ZS",
    ]);
    add(book, Exchange::Bitget, 0.001, 0.001, &[
        "BITO", "KLAC", "KR200", "MELI", "OPENAI", "PAXG", "SAMSUNGEM", "SNDK", "SSBIOLOGICS",
        "XPD", "XPT",
    ]);
    add(book, Exchange::Bitget, 0.00001, 0.00001, &[
        "SNXX",
    ]);
    add(book, Exchange::Bitget, 0.1, 0.1, &[
        "AMDL", "COPPER", "CYPH", "EURUSD", "GBPUSD", "ITC", "MINIMAX", "NATGAS", "TWUMC",
        "WINBOND",
    ]);
    add(book, Exchange::Bitget, 0.0001, 0.0001, &[
        "HSI", "JP225", "NDX100", "SP500",
    ]);
    add(book, Exchange::Bitget, 1.0, 1.0, &[
        "B200", "H100",
    ]);
}
