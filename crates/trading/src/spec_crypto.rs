//! Order-size rules for every USDT-margined perpetual on Binance, Bitget and
//! OKX, generated from the public contract endpoints on 2026-12-07. Rules
//! already verified by hand in spec.go are never overwritten.
//! For OKX, MinQty and Face are in contracts, as elsewhere in the rule book.

use crate::{Exchange, spec::Book, spec::add_crypto as add};

#[rustfmt::skip]
pub(crate) fn register(book: &mut Book) {
    add(book, Exchange::Binance, 1.0, 1.0, 5.0, 1.0, false, &[
        "0G", "1000BONK", "1000CAT", "1000CHEEMS", "1000FLOKI", "1000LUNC", "1000PEPE", "1000RATS",
        "1000SATS", "1000SHIB", "1000XEC", "1INCH", "1MBABYDOGE", "2Z", "4", "A", "ACH", "ACT",
        "ACU", "ADA", "AGLD", "AGT", "AIA", "AIGENSYN", "AIN", "AIO", "AIOT", "AIXBT", "AKE",
        "ALCH", "ALLO", "ALT", "ANIME", "ANKR", "APE", "APR", "ARC", "ARIA", "ARK", "ARKM", "ARPA",
        "ARX", "ASTER", "ASTR", "AT", "ATH", "AVAAI", "AVAX", "AVNT", "AWE", "AXS", "AZTEC", "B",
        "B2", "BABY", "BAN", "BANANAS31", "BANK", "BARD", "BAS", "BASED", "BB", "BEAMX", "BEAT",
        "BEL", "BICO", "BIGTIME", "BILL", "BIO", "BIRB", "BLESS", "BLUAI", "BLUR", "BMT", "BNT",
        "BOME", "BR", "BRETT", "BREV", "BROCCOLI714", "BROCCOLIF3B", "BSB", "BTR", "BTW", "BULLA",
        "C", "C98", "CAKE", "CAP", "CARV", "CATI", "CC", "CELR", "CETUS", "CFG", "CFX", "CGPT",
        "CHILLGUY", "CHIP", "CHR", "CHZ", "CKB", "CLO", "COAI", "COLLECT", "COOKIE", "COTI", "COW",
        "CROSS", "CT", "CTK", "CTR", "CTSI", "CVC", "CYS", "DATAIP", "DEEP", "DIA", "DODOX", "DOGE",
        "DOGS", "DOLO", "DOOD", "DOS", "DRIFT", "DUSK", "EDEN", "EDGE", "EDU", "ELSA", "ENA", "ENJ",
        "ERA", "ESP", "ESPORTS", "ETHW", "F", "FET", "FF", "FHE", "FIDA", "FIGHT", "FLOCK", "FLUX",
        "FOGO", "FRAX", "G", "GALA", "GENIUS", "GLM", "GMT", "GOAT", "GPS", "GRIFFAIN", "GRT",
        "GRVT", "GUA", "GUN", "GWEI", "H", "HAEDAL", "HANA", "HBAR", "HEMI", "HIVE", "HMSTR",
        "HOLO", "HOME", "HOT", "HUMA", "HYPER", "ICNT", "ICP", "ID", "IDOL", "IMX", "IN", "INIT",
        "INX", "IOST", "IOTX", "IRYS", "JASMY", "JCT", "JELLYJELLY", "JOE", "JST", "JTO", "JUP",
        "KAIA", "KAS", "KAT", "KERNEL", "KGEN", "KITE", "KMNO", "KNC", "KOMA", "LAB", "LDO",
        "LIGHT", "LINEA", "LISTA", "LSK", "LUNA2", "LYN", "M", "MAGMA", "MANA", "MANTRA",
        "MARSCOIN", "MASK", "MAV", "MAVIA", "MEGA", "MEME", "MERL", "MET", "MEW", "MINA", "MIRA",
        "MMT", "MOCA", "MON", "MOODENG", "MOVE", "MTL", "MUBARAK", "MYX", "NAORIS", "NEAR", "NEIRO",
        "NEWT", "NIGHT", "NOM", "NOT", "NXPC", "O", "OGN", "ON", "ONE", "ONG", "OPEN", "OPG", "OPN",
        "ORDER", "PARTI", "PENDLE", "PENGU", "PEOPLE", "PHA", "PHAROS", "PIEVERSE", "PIPPIN",
        "PIXEL", "PLAY", "PLUME", "PNUT", "POL", "POLYX", "PONS", "POPCAT", "POWER", "POWR",
        "PREDICT", "PRL", "PUMP", "PUNDIX", "PYTH", "Q", "RARE", "RAVE", "RE", "RECALL", "RED",
        "RESOLV", "REZ", "RIF", "ROBO", "ROSE", "RSR", "RUNE", "RVN", "S", "SAFE", "SAHARA", "SAND",
        "SAPIEN", "SCR", "SEI", "SENT", "SFP", "SHELL", "SIGN", "SIREN", "SKL", "SKR", "SKY",
        "SKYAI", "SLP", "SLX", "SOLV", "SOMI", "SOON", "SOPH", "SPACE", "SPELL", "SPK", "SPORTFUN",
        "SPX", "SQD", "STABLE", "STAR", "STBL", "STEEM", "STO", "STX", "SUN", "SUPER", "SUSHI",
        "SWARMS", "SXT", "SYN", "SYRUP", "T", "TA", "TAC", "TAG", "TAIKO", "TAKE", "TIA", "TLM",
        "TOSHI", "TOWNS", "TRADOOR", "TREE", "TRIA", "TRUST", "TRUTH", "TRX", "TST", "TURBO",
        "TURTLE", "TUT", "TWT", "UAI", "UB", "UMA", "UNI", "US", "USDC", "USELESS", "USTC", "USUAL",
        "VELVET", "VET", "VTHO", "WAL", "WAXP", "WCT", "WET", "WLD", "WLFI", "WOO", "XAI", "XAN",
        "XLM", "XNY", "XPIN", "XPL", "XVG", "YB", "YGG", "ZAMA", "ZBT", "ZEREBRO", "ZEST", "ZETA",
        "ZIL", "ZK", "ZKC", "ZKP", "ZORA", "哈基米", "币安人生", "我踏马来了", "牛来", "龙虾",
    ]);
    add(book, Exchange::Binance, 0.1, 0.1, 5.0, 1.0, false, &[
        "1000000MOG", "AAVE", "AERO", "AEVO", "AKT", "ALGO", "ALICE", "ALPINE", "API3", "APT", "AR",
        "ARB", "ASR", "AVA", "AXL", "BANANA", "BAND", "BAT", "BERA", "BSV", "CELO", "CRV", "CVX",
        "CYBER", "DOT", "DYDX", "DYM", "EGLD", "EIGEN", "ENS", "ENSO", "ETHFI", "EUL", "EVAA",
        "FARTCOIN", "FIL", "FLOW", "FLUID", "FOLKS", "FORM", "GAS", "GRAM", "GRASS", "GTC", "HEI",
        "ILV", "INJ", "IO", "IOTA", "KAITO", "KAVA", "KSM", "LA", "LAYER", "LIT", "LPT", "LQTY",
        "LUMIA", "MAGIC", "MANTA", "ME", "MORPHO", "NIL", "NMR", "OG", "ONDO", "ONT", "OP", "ORCA",
        "ORDI", "PORTAL", "PROM", "PROVE", "QNT", "QTUM", "RAYSOL", "RENDER", "RIVER", "RLC",
        "RONIN", "RPL", "SAGA", "SANTOS", "SNX", "SONIC", "STRK", "SUI", "THE", "THETA", "TNSR",
        "TRB", "VIRTUAL", "W", "WIF", "XRP", "XTZ", "XVS", "ZEN", "ZRO", "ZRX",
    ]);
    add(book, Exchange::Binance, 0.01, 0.01, 5.0, 1.0, false, &[
        "ACE", "ATOM", "AUCTION", "BNB", "CLANKER", "DEXE", "GIGGLE", "GMX", "HYPE", "MELANIA",
        "METIS", "MOVR", "NEO", "SOL", "SSV", "TRUMP", "VANA", "VVV",
    ]);
    add(book, Exchange::Binance, 0.001, 0.001, 5.0, 1.0, false, &[
        "BTCDOM", "COMP", "DASH", "PAXG", "TAO", "XAUT", "XMR", "YFI", "ZEC",
    ]);
    add(book, Exchange::Binance, 0.001, 0.001, 20.0, 1.0, false, &[
        "BCH", "ETH", "LTC",
    ]);
    add(book, Exchange::Binance, 0.01, 0.01, 20.0, 1.0, false, &[
        "ETC", "LINK",
    ]);
    add(book, Exchange::Binance, 0.001, 0.001, 50.0, 1.0, false, &[
        "BTC",
    ]);
    add(book, Exchange::Binance, 1.0, 10.0, 5.0, 1.0, false, &[
        "ALL",
    ]);
    add(book, Exchange::Bitget, 1.0, 1.0, 5.0, 1.0, false, &[
        "0G", "1000000MOG", "1000BONK", "1000CAT", "1000RATS", "1000SATS", "1000XEC", "1MBABYDOGE",
        "1MCHEEMS", "2Z", "A", "ACH", "ACT", "ACU", "ADA", "AEON", "AERO", "AIO", "AIXBT", "AKE",
        "ALCH", "ALLO", "ALT", "ANIME", "ANKR", "APR", "ARC", "ARIA", "ARK", "ARKM", "ARPA", "ARX",
        "ASR", "ASTER", "ASTR", "AT", "ATOM", "AVA", "AVNT", "AWE", "AXIS", "AXL", "AZTEC", "B",
        "B2", "BABY", "BAN", "BANK", "BARD", "BASED", "BB", "BEAM", "BEAT", "BGB", "BICO",
        "BIGTIME", "BILL", "BIO", "BIRB", "BLESS", "BNT", "BOME", "BR", "BREV", "BSB", "BTW", "C",
        "CAP", "CARV", "CATI", "CC", "CELR", "CETUS", "CFG", "CFX", "CGPT", "CHILLGUY", "CHIP",
        "CKB", "COAI", "COOKIE", "COTI", "COW", "CP", "CRO", "CROSS", "CRV", "CT", "CTK", "CTR",
        "CTSI", "CVC", "CYS", "DGAI", "DIA", "DOGE", "DOLO", "DOOD", "DOS", "DOT", "DRIFT", "DYDX",
        "EDGE", "EIGEN", "ELSA", "ENA", "ENSO", "ERA", "ESP", "ETC", "ETHW", "EVAA", "F", "FET",
        "FF", "FIDA", "FIGHT", "FLOCK", "FLOKI", "FLUID", "FLUX", "FOGO", "FOLKS", "FORM", "FRAX",
        "GALA", "GENIUS", "GLM", "GMT", "GPS", "GRASS", "GRIFFAIN", "GRVT", "GUN", "GWEI", "H",
        "HAEDAL", "HBAR", "HIVE", "HOLO", "HOME", "HOT", "HUMA", "HYPER", "ICNT", "IDOL", "IN",
        "INIT", "INX", "IO", "IOST", "IOTX", "IRYS", "JASMY", "JCT", "JTO", "JUP", "KAS", "KAT",
        "KERNEL", "KGEN", "KITE", "LA", "LAB", "LINEA", "LINK", "LISTA", "LIT", "LSK", "LUMIA",
        "LUNA", "LUNC", "LYN", "M", "MAGMA", "MANA", "MANTRA", "MARSCOIN", "ME", "MEGA", "MEME",
        "MET", "MIRA", "MMT", "MOCA", "MON", "MOODENG", "MORPHO", "MOVE", "MUBARAK", "MYX",
        "NAORIS", "NEAR", "NEIROCTO", "NEWT", "NIGHT", "NIL", "NXPC", "O", "OGN", "ONE", "ONG",
        "OPEN", "OPG", "OPN", "ORDER", "PENDLE", "PENGU", "PEOPLE", "PHA", "PI", "PIEVERSE",
        "PIPPIN", "PIXEL", "PNUT", "POL", "POLYX", "PONS", "POPCAT", "POWER", "POWR", "PRL", "PROS",
        "PROVE", "PUMP", "PUNDIX", "PYTH", "Q", "RARE", "RAVE", "RE", "RECALL", "RESOLV", "REZ",
        "RIVER", "ROBO", "ROSE", "RSR", "RVN", "S", "SAHARA", "SAND", "SANTOS", "SAPIEN", "SEI",
        "SENT", "SIGN", "SKL", "SKR", "SKY", "SKYAI", "SLP", "SLX", "SOMI", "SONIC", "SOON", "SOPH",
        "SPACE", "SPELL", "SPK", "SPX", "SQD", "STABLE", "STEEM", "STO", "STONK", "SUPER", "SUSHI",
        "SXT", "SYN", "TAG", "TAIKO", "THE", "THETA", "TLM", "TOWNS", "TREE", "TRIA", "TRUST",
        "TRX", "TURBO", "UAI", "UB", "UNI", "UNITAS", "US", "USELESS", "USTC", "USUAL", "VELVET",
        "VET", "VIRTUAL", "WAL", "WAXP", "WCT", "WET", "WLD", "WLFI", "XAI", "XAN", "XLM", "XPIN",
        "XPL", "XRP", "XTZ", "XVG", "YB", "ZAMA", "ZBT", "ZEST", "ZETA", "ZIL", "ZK", "ZKC", "ZKP",
        "ZORA", "ZRO", "ZRX", "哈基米", "牛来", "龙虾",
    ]);
    add(book, Exchange::Bitget, 0.1, 0.1, 5.0, 1.0, false, &[
        "1INCH", "AAVE", "AEVO", "AGLD", "AKT", "ALGO", "ALICE", "APE", "API3", "AR", "AVAX", "AXS",
        "BAND", "BAT", "BERA", "BLUR", "C98", "CAKE", "CELO", "CHR", "CYBER", "DATA", "DEXE", "DYM",
        "EGLD", "ENS", "ETHFI", "EUL", "FARTCOIN", "FIL", "GAS", "GRAM", "GRT", "ILV", "IMX", "INJ",
        "IOTA", "JOE", "KAIA", "KAITO", "KAVA", "KSM", "LAYER", "LDO", "LPT", "LQTY", "LTC",
        "MAGIC", "MANTA", "MASK", "MELANIA", "MERL", "MINA", "MTL", "NMR", "OG", "ONDO", "ONT",
        "OP", "ORCA", "PARTI", "PROM", "QTUM", "RAY", "RED", "RENDER", "RPL", "RUNE", "SAFE", "SFP",
        "SHELL", "SNX", "SOL", "STRK", "STX", "SUI", "TIA", "TNSR", "TRB", "TRUMP", "UMA", "USDC",
        "VANA", "W", "WIF", "WOO", "XVS", "YGG", "ZEN",
    ]);
    add(book, Exchange::Bitget, 0.01, 0.01, 5.0, 1.0, false, &[
        "ACE", "ARB", "AUCTION", "BANANA", "BCH", "BNB", "BSV", "CLANKER", "COMP", "CVX", "DASH",
        "ETH", "GIGGLE", "GMX", "HYPE", "ICP", "ID", "MAV", "METIS", "MOVR", "NEO", "ORDI", "QNT",
        "SSV", "VVV", "XMR",
    ]);
    add(book, Exchange::Bitget, 10.0, 10.0, 5.0, 1.0, false, &[
        "ATH", "BRETT", "BROCCOLI", "G", "JST", "KMNO", "NOT", "PLUME", "SIREN", "SUN", "SYRUP",
        "T",
    ]);
    add(book, Exchange::Bitget, 100.0, 100.0, 5.0, 1.0, false, &[
        "DEEP", "DOGS", "MEW", "TUT", "VTHO",
    ]);
    add(book, Exchange::Bitget, 0.001, 0.001, 5.0, 1.0, false, &[
        "APT", "TAO", "ZEC",
    ]);
    add(book, Exchange::Bitget, 1000.0, 1000.0, 5.0, 1.0, false, &[
        "BANANAS31", "PEPE", "TOSHI",
    ]);
    add(book, Exchange::Bitget, 0.0001, 0.0001, 5.0, 1.0, false, &[
        "BTC",
    ]);
    add(book, Exchange::Bitget, 10000.0, 10000.0, 5.0, 1.0, false, &[
        "SHIB",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 1.0, true, &[
        "AAOI", "AAPL", "ABBV", "ACN", "ADBE", "ADI", "ALAB", "AMAT", "AMD", "AMGN", "AMZN", "APP",
        "ARM", "ASTS", "AVGO", "AXTI", "BE", "BRKB", "BWET", "BX", "CBRS", "CEG", "CIEN", "COHR",
        "COIN", "CRDO", "CRM", "CRWD", "CRWV", "CSCO", "DDOG", "DELL", "DIS", "EWJ", "EWT", "EWY",
        "GE", "GILD", "GLW", "GOOGL", "GS", "HANMI", "HUT", "HYUNDAI", "IBM", "ILMN", "ISRG", "IWM",
        "JNJ", "JPM", "KIOXIA", "KLAC", "KORU", "LGELECTRONICS", "LITE", "LLY", "LRCX", "MCD",
        "META", "MRK", "MRNA", "MRVL", "MSFT", "MSTR", "MU", "MUU", "NAVER", "NBIS", "NET", "NFLX",
        "NOW", "NVDA", "OKTA", "OPENAI", "ORCL", "PANW", "PEP", "PLTR", "QCOM", "QQQ", "RDDT",
        "RKLB", "ROK", "SAMSUNG", "SHOP", "SIMO", "SKHY", "SMH", "SNOW", "SOL", "SOXL", "SOXX",
        "SPCX", "SPY", "TEAM", "TER", "TSEM", "TSLA", "TSM", "TTMI", "TTWO", "TWLO", "TWST", "TXN",
        "UNH", "UNITREE", "USO", "V", "VICR", "VRT", "VST", "WDC", "WMT", "XBI", "XLV", "XOM",
        "ZHIPU", "ZHONGJI",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 1.0, true, &[
        "0G", "1INCH", "ACT", "AEVO", "AGLD", "AGPU", "AMC", "API3", "APT", "ARKM", "ASTER", "ATOM",
        "AVNT", "BAND", "BARD", "BB", "BICO", "BIO", "BREV", "BTW", "CELO", "CORE", "CRML", "CRV",
        "CSOPSAMSUNG2L", "CSOPSKHYNIX2L", "CVX", "CXMT", "CYPH", "DJT", "DOT", "DYDX", "EDEN",
        "EIDO", "EIGEN", "ENSO", "ETHFI", "FARTCOIN", "FWDI", "GAS", "GMT", "GPRO", "GRAM", "GRASS",
        "H100", "IMX", "JTO", "KAITO", "KUAISHOU", "LAYER", "LDO", "LIGHT", "LIT", "LQTY", "LUNA",
        "MAGIC", "MASK", "ME", "MEITUAN", "MERL", "MET", "MINA", "MORPHO", "NEO", "NG", "ONDS",
        "OP", "PENDLE", "PI", "PROS", "PROVE", "QTUM", "RAY", "RENDER", "RUM", "SHEIN", "SMR",
        "SNX", "SPCH", "SPX", "SSPC", "STRK", "SUI", "SUSHI", "TIA", "TSLL", "UNI", "VIRTUAL", "W",
        "WEN", "WIF", "WLD", "WUXIBIO", "XCU", "XIAOMI", "XTZ", "YB", "YGG", "ZBT", "ZRO",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 1.0, true, &[
        "AEHR", "AMDL", "APLD", "AVAX", "BAC", "BIDU", "BILI", "BITO", "BMNR", "BOT", "BSP", "CGNX",
        "CRCL", "CVNA", "DKNG", "DRAM", "EWZ", "EWZS", "FLEX", "FLNC", "FLY", "GIGADEV", "GME",
        "GTLB", "HIMS", "HOOD", "HPE", "IBIT", "IBKR", "INFQ", "INTC", "INTW", "IONQ", "IREN", "JD",
        "KO", "KSTR", "KWEB", "LI", "LINK", "LTC", "LUNR", "LYTE", "MARA", "MINIMAX", "MOONSHOT",
        "MP", "MSTU", "MURATA", "MVLL", "NKE", "NOK", "NVDL", "NVO", "OKLO", "ON", "OSCR", "OURA",
        "OUST", "OXY", "PDD", "PENG", "PFE", "POET", "POPMART", "PURR", "PYPL", "QNT", "RAM", "RDW",
        "RIOT", "RIVN", "SECZ", "SHAZ", "SHLD", "SKDD", "SKUU", "SMCI", "SNXX", "SOFI", "SOFTBANK",
        "SONY", "SOXS", "SQQQ", "STRC", "TEM", "TENCENT", "TLT", "TMF", "TQQQ", "UMC", "URNM",
        "USAR", "UVXY", "XLE", "XLF", "ZM",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 10.0, true, &[
        "2Z", "A", "ACU", "AEON", "AERO", "AIXBT", "ALGO", "ALLO", "ANIME", "APR", "ARX", "AT",
        "AXIS", "BABY", "BASED", "BAT", "BIGTIME", "BLEND", "BLUR", "BSB", "CASHCAT", "CC", "CFX",
        "CHZ", "CNPY", "CRO", "CT", "DATA", "DGAI", "DNA", "DOS", "EDGE", "ENA", "ENJ", "FET",
        "FLOW", "FOGO", "GALA", "GLM", "GPS", "GRT", "GRVT", "INIT", "IOTA", "JUP", "KGEN", "KITE",
        "LA", "MANA", "MEGA", "MMT", "MON", "MOODENG", "MOVE", "NES", "O", "ONDO", "ONT", "OPG",
        "OPN", "ORDER", "PARTI", "PIPPIN", "PLUME", "PNUT", "POL", "PONS", "POPCAT", "PYTH", "RE",
        "RECALL", "RESOLV", "S", "SAHARA", "SAND", "SAPIEN", "SEI", "SHELL", "SLX", "SYRUP",
        "TRUST", "UP", "USDC", "USELESS", "WAL", "WCT", "WET", "WLFI", "WOO", "XPL", "ZAMA", "ZETA",
        "ZK", "ZKP", "ZORA", "ZRX",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 100.0, true, &[
        "ACH", "AI", "AKE", "ATH", "AZTEC", "BILL", "BRETT", "CAP", "CHIP", "CP", "ESP", "F",
        "FLOCK", "HMSTR", "HOME", "HUMA", "IRYS", "JELLYJELLY", "KAT", "KII", "KMNO", "LINEA",
        "MEME", "MUBARAK", "NIGHT", "NOT", "OFC", "OL", "ONE", "PENGU", "PEOPLE", "RLS", "ROBO",
        "RSR", "SENT", "SIGN", "SKY", "SPACE", "SPK", "STABLE", "TRIA", "TRUTH", "UB", "XDP", "ZIL",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 0.1, true, &[
        "APE", "AR", "AUCTION", "AXS", "BERA", "CL", "COAI", "COMP", "EGLD", "ENS", "ETHW", "FIL",
        "GMX", "HYPE", "INJ", "KSM", "LPT", "METIS", "NMR", "ORDI", "RIVER", "SSV", "TRB", "TRUMP",
        "UMA", "VANA", "VVV", "ZEN",
    ]);
    add(book, Exchange::OKX, 0.001, 0.001, 0.0, 1.0, true, &[
        "ANTHROPIC", "ASML", "COST", "GEV", "KR200", "MELI", "MPWR", "SKHYNIX", "SNDK", "US500",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 0.01, true, &[
        "BNB", "BZ", "DASH", "GIGGLE", "ICP", "OKB", "QUANT", "TAO", "XAG", "ZEC",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 10.0, true, &[
        "ARB", "BEAT", "LAB", "NEAR", "PIEVERSE", "SOON", "STX", "THETA",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 1000.0, true, &[
        "BOME", "DOOD", "IOST", "JCT", "MEW", "NEIRO", "PUMP",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 100.0, true, &[
        "ADA", "H", "HBAR", "XLM",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 0.001, true, &[
        "XAU", "XPD", "XPT",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 1000.0, true, &[
        "DOGE", "TRX",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 0.1, true, &[
        "AAVE", "BCH",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 100000.0, true, &[
        "BONK", "FLOKI",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 10.0, true, &[
        "ETC", "RAVE",
    ]);
    add(book, Exchange::OKX, 0.0001, 0.0001, 0.0, 1.0, true, &[
        "JP225", "US100",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 0.01, true, &[
        "BTC",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 0.1, true, &[
        "ETH",
    ]);
    add(book, Exchange::OKX, 0.01, 0.01, 0.0, 100.0, true, &[
        "XRP",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 10000000.0, true, &[
        "PEPE",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 10000000.0, true, &[
        "SATS",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 1000000.0, true, &[
        "SHIB",
    ]);
    add(book, Exchange::OKX, 0.1, 0.1, 0.0, 10000.0, true, &[
        "TURBO",
    ]);
    add(book, Exchange::OKX, 1.0, 1.0, 0.0, 0.0001, true, &[
        "YFI",
    ]);
}
