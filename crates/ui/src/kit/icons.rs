//! Every icon of OpenBar's, by the bodies the Go code gives them (16×16,
//! stroked 1.4 with round caps and joins), named as there without "Icon".
//! Draw one with [`Icon::paint`] or [`super::svg::icon`]; `.fine()` is the
//! thinner stroke for drawing it large.

use super::svg::Icon;

const fn icon(body: &'static str) -> Icon {
    Icon::stroked(body)
}


// agent_api.go
/// `csvIcon`
pub const CSV: Icon = icon("<path d='M3 2.5h7l3 3v8a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z'/><path d='M10 2.5v3h3M5 9h6M5 11.5h4'/>");
/// `apiIcon`
pub const API: Icon = icon("<path d='M5 4.5 2 8l3 3.5M11 4.5 14 8l-3 3.5M9.2 3.5l-2.4 9'/>");

// alerts.go
/// `bellIcon`
pub const BELL: Icon = icon("<path d='M4 11.5V7.2a4 4 0 0 1 8 0v4.3l1 1H3z'/><path d='M6.6 14a1.5 1.5 0 0 0 2.8 0'/>");
/// `alarmIcon`
pub const ALARM: Icon = icon("<circle cx='8' cy='8.8' r='5'/><path d='M8 6.3v2.6l1.7 1.1M2.4 3.6l2-1.6M13.6 3.6l-2-1.6'/>");
/// `hlineIcon`
pub const HLINE: Icon = icon("<path d='M1.5 8h13'/><circle cx='8' cy='8' r='1.6' fill='currentColor'/>");

// bottombar.go
/// `calendarIcon`
pub const CALENDAR: Icon = icon("<rect x='2' y='3' width='12' height='11' rx='1.5'/><path d='M2 6.5h12M5.5 1.5v3M10.5 1.5v3'/>");

// drawing.go
/// `drawTools[trend]`
pub const TOOL_TREND: Icon = icon("<path d='M4.4 11.6 11.6 4.4'/><circle cx='3.4' cy='12.6' r='1.4'/><circle cx='12.6' cy='3.4' r='1.4'/>");
/// `drawTools[ray]`
pub const TOOL_RAY: Icon = icon("<circle cx='3.4' cy='12.6' r='1.4'/><path d='M4.4 11.6 14 2M10 2h4v4'/>");
/// `drawTools[hline]`
pub const TOOL_HLINE: Icon = icon("<path d='M1.5 8h4.6M9.9 8h4.6'/><circle cx='8' cy='8' r='1.6'/>");
/// `drawTools[hray]`
pub const TOOL_HRAY: Icon = icon("<circle cx='3.5' cy='8' r='1.6'/><path d='M5.3 8h9.2'/>");
/// `drawTools[vline]`
pub const TOOL_VLINE: Icon = icon("<path d='M8 1.5v4.6M8 9.9v4.6'/><circle cx='8' cy='8' r='1.6'/>");
/// `drawTools[channel]`
pub const TOOL_CHANNEL: Icon = icon("<path d='M2 9.5 9.5 2M6.5 14 14 6.5'/><path d='M4.5 11.5l7-7' stroke-dasharray='1.4 1.8'/>");
/// `drawTools[rect]`
pub const TOOL_RECT: Icon = icon("<rect x='2.5' y='4' width='11' height='8' rx='1'/>");
/// `drawTools[rotrect]`
pub const TOOL_ROTRECT: Icon = icon("<path d='M2.5 9.5 8.5 3.5l5 5-6 6z'/>");
/// `drawTools[circle]`
pub const TOOL_CIRCLE: Icon = icon("<circle cx='8' cy='8' r='5.5'/>");
/// `drawTools[ellipse]`
pub const TOOL_ELLIPSE: Icon = icon("<ellipse cx='8' cy='8' rx='5.5' ry='4'/>");
/// `drawTools[triangle]`
pub const TOOL_TRIANGLE: Icon = icon("<path d='M8 2.8 13.5 13H2.5z'/>");
/// `drawTools[curve]`
pub const TOOL_CURVE: Icon = icon("<path d='M2.5 12Q8 2 13.5 12'/>");
/// `drawTools[double_curve]`
pub const TOOL_DOUBLE_CURVE: Icon = icon("<path d='M2 12C5 2 11 14 14 4'/>");
/// `drawTools[fib]`
pub const TOOL_FIB: Icon = icon("<path d='M2 3h12M2 6h12M2 8.5h12M2 13h12'/>");
/// `drawTools[fib_channel]`
pub const TOOL_FIB_CHANNEL: Icon = icon("<path d='M2 7.5 7.5 2M2 11 11 2M2 14.5 14.5 2M5.5 14.5 14.5 5.5'/>");
/// `drawTools[gann_box]`
pub const TOOL_GANN_BOX: Icon = icon("<rect x='2.5' y='2.5' width='11' height='11'/><path d='M2.5 13.5 13.5 2.5M2.5 2.5l11 11M8 2.5v11M2.5 8h11' stroke-width='.8'/>");
/// `drawTools[avwap]`
pub const TOOL_AVWAP: Icon = icon("<circle cx='3' cy='11.5' r='1.7' fill='currentColor'/><path d='M4.5 10.6C7 9.6 10 8 14 5.5'/><path d='M5 8.2C7.8 6.8 10.8 5 14 2.5' stroke-dasharray='1.6 1.8' stroke-width='1.1'/><path d='M5 13C7.8 12.2 10.8 10.8 14 8.6' stroke-dasharray='1.6 1.8' stroke-width='1.1'/>");
/// `drawTools[vprange]`
pub const TOOL_VPRANGE: Icon = icon("<path d='M2.5 2v12M13.5 2v12'/><path d='M4.5 4.5h4M4.5 7h7M4.5 9.5h5M4.5 12h2.5'/>");
/// `drawTools[range]`
pub const TOOL_RANGE: Icon = icon("<path d='M8 3.5v9M5.8 5.5 8 3.2l2.2 2.3M5.8 10.5 8 12.8l2.2-2.3M3 2.5h10M3 13.5h10'/>");
/// `drawTools[text]`
pub const TOOL_TEXT: Icon = icon("<path d='M3 3.5h10M8 3.5v10M6 13.5h4'/>");
/// `drawTools[long]`
pub const TOOL_LONG: Icon = icon("<rect x='2' y='2.5' width='12' height='11' rx='1'/><path d='M2 9.5h12M8 7.5v-3M6.3 6 8 4.3 9.7 6'/>");
/// `drawTools[short]`
pub const TOOL_SHORT: Icon = icon("<rect x='2' y='2.5' width='12' height='11' rx='1'/><path d='M2 6.5h12M8 8.5v3M6.3 10 8 11.7 9.7 10'/>");
/// `drawTools[arrow_up]`
pub const TOOL_ARROW_UP: Icon = icon("<path d='M8 2.5 13 8h-3v5.5H6V8H3z'/>");
/// `drawTools[arrow_down]`
pub const TOOL_ARROW_DOWN: Icon = icon("<path d='M8 13.5 13 8h-3V2.5H6V8H3z'/>");
/// `drawTools[callout]`
pub const TOOL_CALLOUT: Icon = icon("<path d='M3.5 2.5h9a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H8l-3 3v-3H3.5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1z'/><path d='M5.5 5.5h5'/>");
/// `drawTools[brush]`
pub const TOOL_BRUSH: Icon = icon("<path d='M13.5 2.5 7.8 8.2'/><path d='M7.2 8.8c-1.6-.3-3 .7-3.1 2.2-.1 1.3-.9 2-1.6 2.5 2.4.5 5.5-.3 5.9-2.8z'/>");
/// `drawTools[path]`
pub const TOOL_PATH: Icon = icon("<path d='M2.5 13 6 7.5l3.5 3L13.5 3'/><path d='M10.2 3.4l3.3-.4-.4 3.3'/>");

// drawing_view.go
/// `cursorIcon`
pub const CURSOR: Icon = icon("<path d='M4 2.5v10l2.8-2.6 1.8 4 1.7-.8-1.8-3.9H12z'/>");
/// `magnetIcon`
pub const MAGNET: Icon = icon("<path d='M3.5 2.5h3v5a1.5 1.5 0 0 0 3 0v-5h3v5a4.5 4.5 0 0 1-9 0z'/><path d='M3.5 5h3M9.5 5h3'/>");
/// `strongIcon`
pub const STRONG: Icon = icon("<path d='M3.5 2.5h3v5a1.5 1.5 0 0 0 3 0v-5h3v5a4.5 4.5 0 0 1-9 0z'/><path d='M3.5 2.5h3V5h-3zM9.5 2.5h3V5h-3z' fill='currentColor'/>");
/// `eyeIcon`
pub const EYE: Icon = icon("<path d='M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8 12.1 12.5 8 12.5 1.5 8 1.5 8z'/><circle cx='8' cy='8' r='2'/>");
/// `eyeOffIcon`
pub const EYE_OFF: Icon = icon("<path d='M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8 12.1 12.5 8 12.5 1.5 8 1.5 8z'/><circle cx='8' cy='8' r='2'/><path d='M2.5 2.5l11 11'/>");
/// `trashIcon`
pub const TRASH: Icon = icon("<path d='M2.5 4.5h11M6.5 4.5V3h3v1.5M4 4.5l.7 9h6.6l.7-9'/>");
/// `copyIcon`
pub const COPY: Icon = icon("<rect x='5.5' y='5.5' width='8' height='8' rx='1.2'/><path d='M10.5 3.5v-.3a.7.7 0 0 0-.7-.7H3.2a.7.7 0 0 0-.7.7v6.6a.7.7 0 0 0 .7.7h.3'/>");
/// `lockIcon`
pub const LOCK: Icon = icon("<rect x='3' y='7' width='10' height='7' rx='1.2'/><path d='M5.5 7V5a2.5 2.5 0 0 1 5 0v2'/>");
/// `unlockIcon`
pub const UNLOCK: Icon = icon("<rect x='3' y='7' width='10' height='7' rx='1.2'/><path d='M5.5 7V5a2.5 2.5 0 0 1 4.9-.7'/>");
/// `drawIcon`
pub const DRAW: Icon = icon("<path d='M2.5 13.5 3.3 10 10.6 2.7a1.3 1.3 0 0 1 1.8 0l.9.9a1.3 1.3 0 0 1 0 1.8L6 12.7z'/><path d='m9.5 3.8 2.7 2.7M9 13.5h4.5'/>");
/// `stayIcon`
pub const STAY: Icon = icon("<path d='M2.5 13.5 3.2 10.3 9.4 4.1a1.2 1.2 0 0 1 1.7 0l.8.8a1.2 1.2 0 0 1 0 1.7L5.7 12.8z'/><rect x='10' y='10.5' width='4.5' height='3.5' rx='.6'/><path d='M11 10.5v-.9a1.25 1.25 0 0 1 2.5 0v.9'/>");
/// `layersIcon`
pub const LAYERS: Icon = icon("<path d='M8 2 14 5.2 8 8.4 2 5.2z'/><path d='M2 8l6 3.2L14 8M2 10.8 8 14l6-3.2'/>");
/// `moreIcon`
pub const MORE: Icon = icon("<path d='M12.5 9.5v3h-3z' fill='currentColor'/>");
/// `foldLeftIcon`
pub const FOLD_LEFT: Icon = icon("<path d='M7.6 3.5 3.6 8l4 4.5'/><path d='M12.2 3.5 8.2 8l4 4.5'/>");
/// `foldRightIcon`
pub const FOLD_RIGHT: Icon = icon("<path d='M8.4 3.5 12.4 8l-4 4.5'/><path d='M3.8 3.5 7.8 8l-4 4.5'/>");

// favbar.go
/// `starIcon`
pub const STAR: Icon = icon("<path d='M8 1.8l1.9 3.9 4.2.6-3 3 .7 4.2L8 11.5l-3.8 2 .7-4.2-3-3 4.2-.6z'/>");
/// `starFillIcon`
pub const STAR_FILL: Icon = icon("<path d='M8 1.8l1.9 3.9 4.2.6-3 3 .7 4.2L8 11.5l-3.8 2 .7-4.2-3-3 4.2-.6z' fill='currentColor'/>");
/// `gripIcon`
pub const GRIP: Icon = icon("<circle cx='6' cy='4' r='.9' fill='currentColor'/><circle cx='10' cy='4' r='.9' fill='currentColor'/><circle cx='6' cy='8' r='.9' fill='currentColor'/><circle cx='10' cy='8' r='.9' fill='currentColor'/><circle cx='6' cy='12' r='.9' fill='currentColor'/><circle cx='10' cy='12' r='.9' fill='currentColor'/>");

// gex_view.go
/// `gexIcon`
pub const GEX: Icon = icon("<path d='M1.5 13.5h13'/><path d='M2 12.5C5 12.5 5.5 3 8 3s3 9.5 6 9.5'/>");

// indicator_view.go
/// `fxIcon`
pub const FX: Icon = icon("<path d='M3 13.5c1.6 0 2.1-.9 2.4-2.6l1.2-6.8C6.9 2.4 7.5 2 9 2'/><path d='M4 6.5h4.4M10 8.5l3.5 5M13.5 8.5l-3.5 5'/>");
/// `plusIcon`
pub const PLUS: Icon = icon("<path d='M8 3v10M3 8h10'/>");
/// `switchIcon`
pub const SWITCH: Icon = icon("<rect x='1.5' y='4.5' width='13' height='7' rx='3.5'/><circle cx='11' cy='8' r='1.6'/>");
/// `indPageIcons[indPageMine]`
pub const IND_MINE: Icon = icon("<path d='M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5M9 3l-2 10'/>");
/// `indPageIcons[indPageTpl]`
pub const IND_TEMPLATES: Icon = icon("<path d='M8 2l6 3-6 3-6-3z'/><path d='M2 8l6 3 6-3M2 11l6 3 6-3'/>");
/// `indPageIcons[indPageAll]`
pub const IND_ALL: Icon = icon("<rect x='2.5' y='2.5' width='4.5' height='4.5' rx='1'/><rect x='9' y='2.5' width='4.5' height='4.5' rx='1'/><rect x='2.5' y='9' width='4.5' height='4.5' rx='1'/><rect x='9' y='9' width='4.5' height='4.5' rx='1'/>");
/// `indPageIcons["策略"]`
pub const IND_STRATEGY: Icon = icon("<circle cx='8' cy='8' r='5.8'/><circle cx='8' cy='8' r='2.8'/>");
/// `indPageIcons["形态"]`
pub const IND_PATTERN: Icon = icon("<path d='M2 12.5l3.5-6 2.5 3.5 2.5-5 3.5 7.5'/>");
/// `indPageIcons["均线"]`
pub const IND_MA: Icon = icon("<path d='M2 10.5c2 0 2.5-4 4.5-4s2.5 3 4.5 3 2-2.5 3-2.5'/>");
/// `indPageIcons["通道"]`
pub const IND_CHANNEL: Icon = icon("<path d='M2 5.5c2.5-1.5 4 .8 6-.8s4-1.6 6-.8M2 12c2.5-1.5 4 .8 6-.8s4-1.6 6-.8'/>");
/// `indPageIcons["趋势"]`
pub const IND_TREND: Icon = icon("<path d='M2 12l4-4 2.5 2.5L14 5'/><path d='M10.5 5H14v3.5'/>");
/// `indPageIcons["震荡"]`
pub const IND_OSCILLATOR: Icon = icon("<path d='M2 8c1.2-4 2.4-4 3.2 0s2 4 3.2 0 2-4 3.2 0 1.6 3.2 2.4 1.6'/>");
/// `indPageIcons["波动"]`
pub const IND_VOLATILITY: Icon = icon("<path d='M2 8h2.5L6 4l2.5 8L10 6.5 11.2 8H14'/>");
/// `indPageIcons["成交量"]`
pub const IND_VOLUME: Icon = icon("<path d='M3.5 13V9M6.5 13V5M9.5 13V7.5M12.5 13V3.5'/>");
/// `indPageIcons["订单流"]`
pub const IND_ORDER_FLOW: Icon = icon("<path d='M2.5 4h7M2.5 7h10M2.5 10h5.5M2.5 13h11'/>");
/// `editIcon`
pub const EDIT: Icon = icon("<path d='M10.5 3 13 5.5 6 12.5H3.5V10z'/><path d='M9 4.5 11.5 7'/>");
/// `tipIcon`
pub const TIP: Icon = icon("<circle cx='8' cy='8' r='6.2'/><path d='M8 4.6v4.2'/><circle cx='8' cy='11.4' r='.6' fill='currentColor' stroke='none'/>");

// keys.go
/// `keysIcon`
pub const KEYS: Icon = icon("<rect x='1.5' y='3.5' width='13' height='9' rx='1.5'/><path d='M4 6.5h1M7.5 6.5h1M11 6.5h1M5 9.5h6'/>");

// layout.go
/// `maximizeIcon`
pub const MAXIMIZE: Icon = icon("<path d='M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10'/>");
/// `restoreIcon`
pub const RESTORE: Icon = icon("<path d='M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10h3.5M2.5 10H6v3.5'/>");

// measure.go
/// `rulerIcon`
pub const RULER: Icon = icon("<path d='M2 11.3 11.3 2 14 4.7 4.7 14z'/><path d='M5.2 8.1l1.3 1.3M7.1 6.2l.9.9M9 4.3l1.3 1.3'/>");

// news.go
/// `newsIcon`
pub const NEWS: Icon = icon("<rect x='2' y='3' width='12' height='10' rx='1.5'/><path d='M4.5 6h4M4.5 8.5h7M4.5 11h7'/><rect x='10' y='5.3' width='1.6' height='1.6'/>");

// notes.go
/// `notesIcon`
pub const NOTES: Icon = icon("<rect x='3' y='2' width='10' height='12' rx='1.5'/><path d='M5.5 5.5h5M5.5 8.5h5M5.5 11.5h3'/>");

// objtree.go
/// `upIcon`
pub const UP: Icon = icon("<path d='M8 13V3M4 7l4-4 4 4'/>");
/// `downIcon`
pub const DOWN: Icon = icon("<path d='M8 3v10M4 9l4 4 4-4'/>");

// orderbook.go
/// `orderBookIcon`
pub const ORDER_BOOK: Icon = icon("<path d='M2 12.5V5.5h2.5V8h2.5v4.5M14 12.5V4h-2.5v3.5H9v5'/><path d='M1.5 12.5h13'/>");

// paper_live.go
/// `paperIcon`
pub const PAPER: Icon = icon("<path d='M2.5 13.5h11M4.5 11V7.5M8 11V4M11.5 11V6'/><circle cx='11.5' cy='3.5' r='1.3'/>");

// replay.go
/// `replayIcon`
pub const REPLAY: Icon = icon("<path d='M7.5 4 2.5 8l5 4zM13.5 4l-5 4 5 4z'/>");
/// `scissorIcon`
pub const SCISSOR: Icon = icon("<circle cx='4' cy='4.5' r='2'/><circle cx='4' cy='11.5' r='2'/><path d='M5.6 5.6 14 12.5M5.6 10.4 14 3.5'/>");
/// `backIcon`
pub const BACK: Icon = icon("<path d='M4 3.5v9M13 3.5 6.5 8l6.5 4.5z'/>");
/// `stepIcon`
pub const STEP: Icon = icon("<path d='M12 3.5v9M3 3.5 9.5 8 3 12.5z'/>");
/// `playIcon`
pub const PLAY: Icon = icon("<path d='M4.5 3v10l8.5-5z' fill='currentColor'/>");
/// `pauseIcon`
pub const PAUSE: Icon = icon("<path d='M5 3.5v9M11 3.5v9' stroke-width='2.4'/>");

// screener.go
/// `refreshIcon`
pub const REFRESH: Icon = icon("<path d='M13 8a5 5 0 1 1-1.3-3.4'/><path d='M13 2.5v2.8h-2.8'/>");

// settings_view.go
/// `gearIcon`
pub const GEAR: Icon = icon("<path d='M4.5 1.938h7L15 8l-3.5 6.062h-7L1 8z'/><circle cx='8' cy='8' r='2.5'/>");
/// `lookIcon`
pub const LOOK: Icon = icon("<circle cx='8' cy='8' r='5.5'/><path d='M8 2.5a5.5 5.5 0 0 1 0 11z' fill='currentColor'/>");
/// `scaleIcon`
pub const SCALE: Icon = icon("<path d='M2.5 2v11.5H14'/><path d='m5 10 3-3 2 2 3.5-4.5'/>");
/// `chartIcon`
pub const CHART: Icon = icon("<rect x='2.5' y='2.5' width='11' height='11' rx='1.5'/><path d='M2.5 8h11M8 2.5v11'/>");
/// `dataIcon`
pub const DATA: Icon = icon("<path d='M3 4.5c0-1.2 2.5-2 5-2s5 .8 5 2-2.5 2-5 2-5-.8-5-2z'/><path d='M3 4.5v3c0 1.2 2.5 2 5 2s5-.8 5-2v-3'/><path d='M3 7.5v3c0 1.2 2.5 2 5 2s5-.8 5-2v-3'/>");
/// `syncIcon`
pub const SYNC: Icon = icon("<path d='M13 6.5A5 5 0 0 0 3.6 5M3 9.5A5 5 0 0 0 12.4 11'/><path d='M3.5 2.5V5H6M12.5 13.5V11H10'/>");
/// `aboutIcon`
pub const ABOUT: Icon = icon("<circle cx='8' cy='8' r='6'/><path d='M8 7.3v3.9'/><circle cx='8' cy='5.1' r='.5' fill='currentColor'/>");
/// `tradeIcon`
pub const TRADE: Icon = icon("<path d='M2.5 12.5 6 8.5l2.8 2.2L13.5 4.5'/><path d='M10.5 4.5h3v3'/><path d='M2.5 14.5h11'/>");

// share.go
/// `shareIcon`
pub const SHARE: Icon = icon("<circle cx='4' cy='8' r='2'/><circle cx='12' cy='3.5' r='2'/><circle cx='12' cy='12.5' r='2'/><path d='M5.8 7l4.4-2.5M5.8 9l4.4 2.5'/>");

// tabs.go
/// `closeIcon`
pub const CLOSE: Icon = icon("<path d='M4 4l8 8M12 4l-8 8'/>");

// topbar.go
/// `chartTypeIcons[hollow]`
pub const CHART_HOLLOW: Icon = icon("<path d='M5 1.5v3M5 11v3.5M11 3v3M11 10.5V13'/><rect x='3' y='4.5' width='4' height='6.5' rx='.6'/><rect x='9' y='6' width='4' height='4.5' rx='.6'/>");
/// `chartTypeIcons[heikin]`
pub const CHART_HEIKIN: Icon = icon("<path d='M3.5 7v2M8 4v2M12.5 1.5v2'/><rect x='2' y='9' width='3' height='4.5' rx='.5' fill='currentColor'/><rect x='6.5' y='6' width='3' height='5' rx='.5' fill='currentColor'/><rect x='11' y='3.5' width='3' height='5' rx='.5' fill='currentColor'/>");
/// `chartTypeIcons[renko]`
pub const CHART_RENKO: Icon = icon("<rect x='2' y='9' width='4' height='4.5' rx='.4' fill='currentColor'/><rect x='6' y='4.5' width='4' height='4.5' rx='.4' fill='currentColor'/><rect x='10' y='9' width='4' height='4.5' rx='.4'/>");
/// `chartTypeIcons[bars]`
pub const CHART_BARS: Icon = icon("<path d='M5 2v12M3 5h2M5 11h2M11 3v10M9 9h2M11 5h2'/>");
/// `chartTypeIcons[line]`
pub const CHART_LINE: Icon = icon("<path d='M1.5 12l4-5 3 3 6-7'/>");
/// `chartTypeIcons[area]`
pub const CHART_AREA: Icon = icon("<path d='M1.5 12l4-5 3 3 6-7v11.5h-13z' fill='currentColor' opacity='.25' stroke='none'/><path d='M1.5 12l4-5 3 3 6-7'/>");
/// `chartTypeIcons[footprint]`
pub const CHART_FOOTPRINT: Icon = icon("<path d='M4 1.5v13'/><rect x='6.5' y='3' width='8' height='10' rx='.6'/><path d='M10.5 3v10M6.5 6.3h8M6.5 9.7h8'/>");
/// `chartTypeIcons[baseline]`
pub const CHART_BASELINE: Icon = icon("<path d='M1.5 8.5h1.5M5 8.5h1.5M8.5 8.5h1.5M12 8.5h2.5' opacity='.55'/><path d='M1.5 8.5 5 3 8.5 8.5z' fill='currentColor' opacity='.25' stroke='none'/><path d='M8.5 8.5 11.5 13 14.5 8.5z' fill='currentColor' opacity='.18' stroke='none'/><path d='M1.5 8.5 5 3l3.5 5.5 3 4.5 3-4.5'/>");
/// `compareIcon`
pub const COMPARE: Icon = icon("<circle cx='8' cy='8' r='5.8'/><path d='M8 5v6M5 8h6'/>");
/// `undoIcon`
pub const UNDO: Icon = icon("<path d='M5 3.5 2 6.5l3 3'/><path d='M2 6.5h7.5a3.5 3.5 0 0 1 0 7H7'/>");
/// `redoIcon`
pub const REDO: Icon = icon("<path d='M11 3.5l3 3-3 3'/><path d='M14 6.5H6.5a3.5 3.5 0 0 0 0 7H9'/>");
/// `cameraIcon`
pub const CAMERA: Icon = icon("<path d='M2 5.5a1 1 0 0 1 1-1h2l1-1.5h4l1 1.5h2a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z'/><circle cx='8' cy='8.5' r='2.3'/>");
/// `saveIcon`
pub const SAVE: Icon = icon("<path d='M8 2v8M4.5 6.5 8 10l3.5-3.5M2.5 11v2.5h11V11'/>");
/// `toolsIcon`
pub const TOOLS: Icon = icon("<rect x='2' y='5' width='12' height='8.5' rx='1.5'/><path d='M5.5 5V3.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1V5M2 8.8h12M7 8.8v1.6h2V8.8'/>");
/// `marketMapIcon`
pub const MARKET_MAP: Icon = icon("<rect x='2' y='2' width='12' height='12' rx='1.5'/><path d='M8 2v12M8 8.5h6M2 10h6M11 8.5V14'/>");
/// `screenerIcon`
pub const SCREENER: Icon = icon("<circle cx='8' cy='8' r='5.8'/><circle cx='8' cy='8' r='2.6'/><path d='M8 8l4-3.2'/>");
/// `strategyIcon`
pub const STRATEGY: Icon = icon("<path d='M2.5 12.5 6 8.5l2.8 2.2L13.5 4.5'/><path d='M10.5 4.5h3v3'/>");
/// `liveTradeIcon`
pub const LIVE_TRADE: Icon = icon("<path d='M9.2 1.5 3.4 8.8h3.5L6.4 14.5 12.6 7.1H9.1z'/>");
/// `exchangeAPIcon`
pub const EXCHANGE_API: Icon = icon("<circle cx='5' cy='5.2' r='2.7'/><path d='M6.9 7.1 13.2 13.4M10.2 10.2l1.7-1.7M12 12l1.6-1.6'/>");

// view.go
/// `candleIcon`
pub const CANDLE: Icon = icon("<path d='M5 1.5v13M11 3v10'/><rect x='3' y='4.5' width='4' height='6.5' rx='.6' fill='currentColor'/><rect x='9' y='6' width='4' height='4.5' rx='.6'/>");
/// `searchIcon`
pub const SEARCH: Icon = icon("<circle cx='7' cy='7' r='4.5'/><path d='m10.5 10.5 3.5 3.5'/>");
/// `clearIcon`
pub const CLEAR: Icon = icon("<path d='m4 4 8 8M12 4l-8 8'/>");
/// `powerIcon`
pub const POWER: Icon = icon("<path d='M8 1.5v6'/><path d='M4.6 4.6a5 5 0 1 0 6.8 0'/>");
/// `latestIcon`
pub const LATEST: Icon = icon("<path d='m4 4 4 4-4 4M9 4l4 4-4 4'/>");
/// `minusIcon`
pub const MINUS: Icon = icon("<path d='M3.5 8h9'/>");
/// `scrollLeftIcon`
pub const SCROLL_LEFT: Icon = icon("<path d='M9.5 3 4.5 8l5 5'/>");
/// `scrollRightIcon`
pub const SCROLL_RIGHT: Icon = icon("<path d='m6.5 3 5 5-5 5'/>");
/// `resetIcon`
pub const RESET: Icon = icon("<path d='M13 8A5.6 5.6 0 1 1 11.3 3.8'/><path d='M13.6 1 13 5.2 8.9 3.9z' fill='currentColor' stroke='none'/>");
/// `watchRightIcon`
pub const WATCH_RIGHT: Icon = icon("<rect x='1.5' y='2.5' width='13' height='11' rx='1.5'/><path d='M10 2.5v11'/>");
/// `watchBottomIcon`
pub const WATCH_BOTTOM: Icon = icon("<rect x='1.5' y='2.5' width='13' height='11' rx='1.5'/><path d='M1.5 9.5h13'/>");
/// `watchHiddenIcon`
pub const WATCH_HIDDEN: Icon = icon("<rect x='1.5' y='2.5' width='13' height='11' rx='1.5'/>");
/// `checkIcon`
pub const CHECK: Icon = icon("<path d='m3.5 8.5 3 3 6-7'/>");

// watchcols.go
/// `columnsIcon`
pub const COLUMNS: Icon = icon("<rect x='2' y='3' width='12' height='10' rx='1.5'/><path d='M6.5 3v10M10 3v10'/>");

// watchlist.go
/// `chevronIcon`
pub const CHEVRON: Icon = icon("<path d='m6 3.5 4.5 4.5-4.5 4.5'/>");
/// `flagIcon`
pub const FLAG: Icon = Icon::filled("<path d='M0 0h10L7 7l3 7H0z' fill='currentColor'/>", [10.0, 14.0]);
/// `flagLine`
pub const FLAG_LINE: Icon = icon("<path d='M4 14V2.5M4 2.5h8l-2 3.25 2 3.25H4'/>");
/// `moreChevron`
pub const MORE_CHEVRON: Icon = icon("<path d='m4.5 6 3.5 3.5L11.5 6'/>");

/// A drawing tool's icon by its kind ("trend", "fib", ...).
pub fn draw_tool(key: &str) -> Option<Icon> {
    Some(match key {
        "trend" => TOOL_TREND,
        "ray" => TOOL_RAY,
        "hline" => TOOL_HLINE,
        "hray" => TOOL_HRAY,
        "vline" => TOOL_VLINE,
        "channel" => TOOL_CHANNEL,
        "rect" => TOOL_RECT,
        "rotrect" => TOOL_ROTRECT,
        "circle" => TOOL_CIRCLE,
        "ellipse" => TOOL_ELLIPSE,
        "triangle" => TOOL_TRIANGLE,
        "curve" => TOOL_CURVE,
        "double_curve" => TOOL_DOUBLE_CURVE,
        "fib" => TOOL_FIB,
        "fib_channel" => TOOL_FIB_CHANNEL,
        "gann_box" => TOOL_GANN_BOX,
        "avwap" => TOOL_AVWAP,
        "vprange" => TOOL_VPRANGE,
        "range" => TOOL_RANGE,
        "text" => TOOL_TEXT,
        "long" => TOOL_LONG,
        "short" => TOOL_SHORT,
        "arrow_up" => TOOL_ARROW_UP,
        "arrow_down" => TOOL_ARROW_DOWN,
        "callout" => TOOL_CALLOUT,
        "brush" => TOOL_BRUSH,
        "path" => TOOL_PATH,
        _ => return None,
    })
}

/// A chart type's icon ("hollow", "heikin", ...); "" is the plain candles'.
pub fn chart_type(key: &str) -> Option<Icon> {
    Some(match key {
        "" => CANDLE,
        "hollow" => CHART_HOLLOW,
        "heikin" => CHART_HEIKIN,
        "renko" => CHART_RENKO,
        "bars" => CHART_BARS,
        "line" => CHART_LINE,
        "area" => CHART_AREA,
        "footprint" => CHART_FOOTPRINT,
        "baseline" => CHART_BASELINE,
        _ => return None,
    })
}

/// The icon of a page of the indicator dialog: "mine", "templates", "all", or a group by its Chinese key.
pub fn ind_page(key: &str) -> Option<Icon> {
    Some(match key {
        "mine" => IND_MINE,
        "templates" => IND_TEMPLATES,
        "all" => IND_ALL,
        "策略" => IND_STRATEGY,
        "形态" => IND_PATTERN,
        "均线" => IND_MA,
        "通道" => IND_CHANNEL,
        "趋势" => IND_TREND,
        "震荡" => IND_OSCILLATOR,
        "波动" => IND_VOLATILITY,
        "成交量" => IND_VOLUME,
        "订单流" => IND_ORDER_FLOW,
        _ => return None,
    })
}

/// The watchlist's place: "" on the right, "bottom", "hidden".
pub fn watch_layout(key: &str) -> Option<Icon> {
    Some(match key {
        "" => WATCH_RIGHT,
        "bottom" => WATCH_BOTTOM,
        "hidden" => WATCH_HIDDEN,
        _ => return None,
    })
}

/// All of them, by constant name.
pub const ALL: &[(&str, Icon)] = &[
    ("CSV", CSV),
    ("API", API),
    ("BELL", BELL),
    ("ALARM", ALARM),
    ("HLINE", HLINE),
    ("CALENDAR", CALENDAR),
    ("TOOL_TREND", TOOL_TREND),
    ("TOOL_RAY", TOOL_RAY),
    ("TOOL_HLINE", TOOL_HLINE),
    ("TOOL_HRAY", TOOL_HRAY),
    ("TOOL_VLINE", TOOL_VLINE),
    ("TOOL_CHANNEL", TOOL_CHANNEL),
    ("TOOL_RECT", TOOL_RECT),
    ("TOOL_ROTRECT", TOOL_ROTRECT),
    ("TOOL_CIRCLE", TOOL_CIRCLE),
    ("TOOL_ELLIPSE", TOOL_ELLIPSE),
    ("TOOL_TRIANGLE", TOOL_TRIANGLE),
    ("TOOL_CURVE", TOOL_CURVE),
    ("TOOL_DOUBLE_CURVE", TOOL_DOUBLE_CURVE),
    ("TOOL_FIB", TOOL_FIB),
    ("TOOL_FIB_CHANNEL", TOOL_FIB_CHANNEL),
    ("TOOL_GANN_BOX", TOOL_GANN_BOX),
    ("TOOL_AVWAP", TOOL_AVWAP),
    ("TOOL_VPRANGE", TOOL_VPRANGE),
    ("TOOL_RANGE", TOOL_RANGE),
    ("TOOL_TEXT", TOOL_TEXT),
    ("TOOL_LONG", TOOL_LONG),
    ("TOOL_SHORT", TOOL_SHORT),
    ("TOOL_ARROW_UP", TOOL_ARROW_UP),
    ("TOOL_ARROW_DOWN", TOOL_ARROW_DOWN),
    ("TOOL_CALLOUT", TOOL_CALLOUT),
    ("TOOL_BRUSH", TOOL_BRUSH),
    ("TOOL_PATH", TOOL_PATH),
    ("CURSOR", CURSOR),
    ("MAGNET", MAGNET),
    ("STRONG", STRONG),
    ("EYE", EYE),
    ("EYE_OFF", EYE_OFF),
    ("TRASH", TRASH),
    ("COPY", COPY),
    ("LOCK", LOCK),
    ("UNLOCK", UNLOCK),
    ("DRAW", DRAW),
    ("STAY", STAY),
    ("LAYERS", LAYERS),
    ("MORE", MORE),
    ("FOLD_LEFT", FOLD_LEFT),
    ("FOLD_RIGHT", FOLD_RIGHT),
    ("STAR", STAR),
    ("STAR_FILL", STAR_FILL),
    ("GRIP", GRIP),
    ("GEX", GEX),
    ("FX", FX),
    ("PLUS", PLUS),
    ("SWITCH", SWITCH),
    ("IND_MINE", IND_MINE),
    ("IND_TEMPLATES", IND_TEMPLATES),
    ("IND_ALL", IND_ALL),
    ("IND_STRATEGY", IND_STRATEGY),
    ("IND_PATTERN", IND_PATTERN),
    ("IND_MA", IND_MA),
    ("IND_CHANNEL", IND_CHANNEL),
    ("IND_TREND", IND_TREND),
    ("IND_OSCILLATOR", IND_OSCILLATOR),
    ("IND_VOLATILITY", IND_VOLATILITY),
    ("IND_VOLUME", IND_VOLUME),
    ("IND_ORDER_FLOW", IND_ORDER_FLOW),
    ("EDIT", EDIT),
    ("TIP", TIP),
    ("KEYS", KEYS),
    ("MAXIMIZE", MAXIMIZE),
    ("RESTORE", RESTORE),
    ("RULER", RULER),
    ("NEWS", NEWS),
    ("NOTES", NOTES),
    ("UP", UP),
    ("DOWN", DOWN),
    ("ORDER_BOOK", ORDER_BOOK),
    ("PAPER", PAPER),
    ("REPLAY", REPLAY),
    ("SCISSOR", SCISSOR),
    ("BACK", BACK),
    ("STEP", STEP),
    ("PLAY", PLAY),
    ("PAUSE", PAUSE),
    ("REFRESH", REFRESH),
    ("GEAR", GEAR),
    ("LOOK", LOOK),
    ("SCALE", SCALE),
    ("CHART", CHART),
    ("DATA", DATA),
    ("SYNC", SYNC),
    ("ABOUT", ABOUT),
    ("TRADE", TRADE),
    ("SHARE", SHARE),
    ("CLOSE", CLOSE),
    ("CHART_HOLLOW", CHART_HOLLOW),
    ("CHART_HEIKIN", CHART_HEIKIN),
    ("CHART_RENKO", CHART_RENKO),
    ("CHART_BARS", CHART_BARS),
    ("CHART_LINE", CHART_LINE),
    ("CHART_AREA", CHART_AREA),
    ("CHART_FOOTPRINT", CHART_FOOTPRINT),
    ("CHART_BASELINE", CHART_BASELINE),
    ("COMPARE", COMPARE),
    ("UNDO", UNDO),
    ("REDO", REDO),
    ("CAMERA", CAMERA),
    ("SAVE", SAVE),
    ("TOOLS", TOOLS),
    ("MARKET_MAP", MARKET_MAP),
    ("SCREENER", SCREENER),
    ("STRATEGY", STRATEGY),
    ("LIVE_TRADE", LIVE_TRADE),
    ("EXCHANGE_API", EXCHANGE_API),
    ("CANDLE", CANDLE),
    ("SEARCH", SEARCH),
    ("CLEAR", CLEAR),
    ("POWER", POWER),
    ("LATEST", LATEST),
    ("MINUS", MINUS),
    ("SCROLL_LEFT", SCROLL_LEFT),
    ("SCROLL_RIGHT", SCROLL_RIGHT),
    ("RESET", RESET),
    ("WATCH_RIGHT", WATCH_RIGHT),
    ("WATCH_BOTTOM", WATCH_BOTTOM),
    ("WATCH_HIDDEN", WATCH_HIDDEN),
    ("CHECK", CHECK),
    ("COLUMNS", COLUMNS),
    ("CHEVRON", CHEVRON),
    ("FLAG", FLAG),
    ("FLAG_LINE", FLAG_LINE),
    ("MORE_CHEVRON", MORE_CHEVRON),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_and_draws_something() {
        for (name, icon) in ALL {
            for px in [16, 24, 32] {
                for icon in [*icon, icon.fine()] {
                    let mask = icon.mask(px, px);
                    let ink: u64 = mask.iter().map(|&a| u64::from(a)).sum();
                    assert!(ink > 0, "{name} at {px} is empty");
                    // Nothing fills the whole box: a sign of a broken path.
                    assert!(
                        ink < u64::from(px * px) * 255 * 8 / 10,
                        "{name} at {px} is a blot"
                    );
                }
            }
        }
    }

    #[test]
    fn tables_name_their_icons() {
        assert_eq!(draw_tool("trend"), Some(TOOL_TREND));
        assert_eq!(chart_type(""), Some(CANDLE));
        assert_eq!(chart_type("renko"), Some(CHART_RENKO));
        assert_eq!(ind_page("成交量"), Some(IND_VOLUME));
        assert_eq!(watch_layout("bottom"), Some(WATCH_BOTTOM));
        assert_eq!(draw_tool("none"), None);
    }
}
