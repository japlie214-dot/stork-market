//! compat_doc_test.go: OpenBar's docs/pine-compatibility.md is what its
//! compiler says of TradingView's reference names, so the port's compiler must
//! say the same.

use std::fmt::Write;

use crate::*;

const REFERENCE: [(&str, &str); 21] = [
    ("ta", "accdist alma( atr( barssince( bb( bbw( cci( change( cmo( cog( correlation( cross( crossover( crossunder( cum( dev( dmi( ema( falling( highest( highestbars( hma( iii kc( kcw( linreg( lowest( lowestbars( macd( max( median( mfi( min( mode( mom( nvi obv percentile_linear_interpolation( percentile_nearest_rank( percentrank( pivot_point_levels( pivothigh( pivotlow( pvi pvt range( rising( rma( roc( rsi( sar( sma( stdev( stoch( supertrend( swma( tr tr( tsi( valuewhen( variance( vwap vwap( vwma( wad wma( wpr( wvad"),
    ("math", "abs( acos( asin( atan( avg( ceil( cos( e exp( floor( log( log10( max( min( phi pi pow( random( round( round_to_mintick( rphi sign( sin( sqrt( sum( tan( todegrees( toradians("),
    ("str", "contains( endswith( format( format_time( length( lower( match( pos( repeat( replace( replace_all( split( startswith( substring( tonumber( tostring( trim( upper("),
    ("array", "abs( avg( binary_search( clear( concat( copy( covariance( every( fill( first( from( get( includes( indexof( insert( join( last( lastindexof( max( median( min( mode( new_bool( new_box( new_color( new_float( new_int( new_label( new_line( new_string( percentile_linear_interpolation( percentrank( pop( push( range( remove( reverse( set( shift( size( slice( some( sort( sort_indices( standardize( stdev( sum( unshift( variance("),
    ("matrix", "add_row( columns( det( get( inv( mult( new( rows( set( transpose("),
    ("map", "clear( contains( get( keys( new( put( remove( size( values("),
    ("request", "currency_rate( dividends( earnings( economic( financial( quandl( security( security_lower_tf( seed( splits("),
    ("strategy", "cancel( cancel_all( close( close_all( closedtrades closedtrades.entry_price( entry( equity exit( grossloss grossprofit initial_capital losstrades max_drawdown netprofit openprofit opentrades opentrades.entry_price( order( position_avg_price position_size risk.allow_entry_in( wintrades"),
    ("line", "all copy( delete( get_price( get_x1( get_x2( get_y1( get_y2( new( set_color( set_extend( set_style( set_width( set_xy1( set_xy2("),
    ("box", "all copy( delete( get_bottom( get_left( get_right( get_top( new( set_bgcolor( set_border_color( set_lefttop( set_rightbottom( set_text("),
    ("label", "all copy( delete( get_text( get_x( get_y( new( set_color( set_size( set_style( set_text( set_textcolor( set_tooltip( set_xy("),
    ("table", "all cell( cell_set_bgcolor( cell_set_text( clear( delete( merge_cells( new( set_position("),
    ("polyline", "all delete( new("),
    ("linefill", "all delete( get_line1( new( set_color("),
    ("chart.point", "copy( from_index( from_time( new( now("),
    ("input", "bool( color( enum( float( int( price( session( source( string( symbol( text_area( time( timeframe("),
    ("timeframe", "change( from_seconds( in_seconds( isdaily isintraday isminutes ismonthly isseconds isticks isweekly main_period multiplier period"),
    ("ticker", "heikinashi( inherit( kagi( linebreak( modify( new( pointfigure( renko( standard("),
    ("syminfo", "basecurrency currency description mintick pointvalue prefix root session ticker tickerid timezone type"),
    ("barstate", "isconfirmed isfirst ishistory islast islastconfirmedhistory isnew isrealtime"),
    ("color", "b( from_gradient( g( new( r( rgb( t("),
];

const SYNTAX: [(&str, &str); 14] = [
    ("var / varip", "var float a = 0.\nvarip float b = 0.\nplot(a + b)"),
    ("if / else", "x = if close > open\n    1\nelse\n    0\nplot(x)"),
    ("switch", "x = switch\n    close > open => 1\n    => 0\nplot(x)"),
    ("for / for…in / while", "s = 0.\nfor i = 0 to 3\n    s += i\nfor v in array.from(1, 2)\n    s += v\nwhile s > 100\n    s -= 1\nplot(s)"),
    ("functions and tuples", "f(x) => [x, x * 2]\n[a, b] = f(close)\nplot(a + b)"),
    ("methods", "type pivot\n    float price\nmethod twice(pivot p) => p.price * 2\np = pivot.new(close)\nplot(p.twice())"),
    ("types (UDT)", "type pivot\n    float price\np = pivot.new(close)\nplot(p.price)"),
    ("array<float> generics", "a = array.new<float>()\nplot(a.size())"),
    ("array<string>", "a = array.new<string>()\nplot(a.size())"),
    ("matrix<float>", "m = matrix.new<float>(2, 2)\nplot(0)"),
    ("map<string, float>", "m = map.new<string, float>()\nplot(0)"),
    ("enum", "enum Side\n    long\n    short\nplot(0)"),
    ("import", "import TradingView/ta/7 as t\nplot(0)"),
    ("export (libraries)", "export f(float x) => x\nplot(0)"),
];

const HEAD: &str = r#"# Pine Script compatibility

Every name below was compiled with Stork Market's Pine compiler (`crates/pine`), and
this is what it said. `cargo test -p rb-pine` fails while this file and the compiler disagree.

- **Supported**: the compiler knows the name (a call may still need its arguments).
- **Skipped**: the script runs; Stork warns and leaves that call out.
- **Not supported**: the script does not compile; the error names the call.

## Syntax

| Feature | Status |
|---|---|
"#;

const DIFFERENCES: &str = r#"
## Known differences from TradingView

- `request.security` on another market or a shorter interval loads those bars in
  the app and aligns them by close time: with `barmerge.lookahead_off` a chart bar
  sees only the bars closed by its own close, never a forming one; with
  `lookahead_on` it takes the bar holding its open; `gaps_on` shows a value only
  where a new bar arrives. Without a data source (`pinecheck`) such a call
  stops the script with an error instead of falling back to the chart's bars.
- Symbols follow Stork's names: `BINANCE:ETHUSDT` is `ETHUSDT`,
  `NASDAQ:AAPL` is `US:AAPL`, `OANDA:XAUUSD` is `Oanda:XAUUSD`;
  `TVC:DXY` and `US:SPY` are used as written.
- A Bar Replay gives `request.security` only the bars closed by the replay's bar.

## Every name the compiler registers

<details>
<summary>Functions (ending in <code>(</code>) and variables from the registry</summary>

"#;

const LABELS: [&str; 3] = ["Supported", "Skipped", "Not supported"];

/// What the compiler makes of a script, as a place in LABELS: unknown or
/// refused names are not supported; warnings that it skips something are
/// skipped.
fn probe(src: &str) -> usize {
    match crate::compile(src) {
        // Otherwise known, only its arguments wrong.
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("不认识") || msg.contains("不支持") { 2 } else { 0 }
        }
        Ok(s) => usize::from(s.warnings.iter().any(|w| w.msg.contains("跳过"))),
    }
}

fn probe_name(ns: &str, name: &str) -> usize {
    let kind = if ns == "strategy" { "strategy" } else { "indicator" };
    let head = format!("//@version=6\n{kind}(\"probe\")\n");
    let full = format!("{ns}.{name}");
    match full.strip_suffix('(') {
        Some(func) => probe(&format!("{head}x = {func}()\nplot(0)")),
        None => probe(&format!("{head}x = {full}\nplot(0)")),
    }
}

fn compatibility_doc() -> String {
    let mut b = HEAD.to_owned();
    for (name, body) in SYNTAX {
        let status = probe(&format!("//@version=6\nindicator(\"probe\")\n{body}"));
        let _ = writeln!(b, "| {name} | {} |", LABELS[status]);
    }
    b.push_str("\n## Namespaces\n\n| Namespace | Supported | Skipped | Not supported |\n|---|---|---|---|\n");
    for (ns, list) in REFERENCE {
        let mut by: [Vec<String>; 3] = Default::default();
        for name in list.split_whitespace() {
            by[probe_name(ns, name)].push(format!("`{name}`"));
        }
        let [yes, skipped, no] = by.map(|xs| if xs.is_empty() { "—".to_owned() } else { xs.join(" ") });
        let _ = writeln!(b, "| `{ns}.*` | {yes} | {skipped} | {no} |");
    }
    b.push_str(DIFFERENCES);
    let mut all: Vec<String> = names().iter().map(|n| n.to_string()).collect();
    all.sort();
    for n in all {
        let _ = write!(b, "`{n}` ");
    }
    b.push_str("\n\n</details>\n");
    b
}

#[test]
fn compatibility_doc_matches_the_compiler() {
    let _lang = rb_lang::scoped("zh");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/pine-compatibility.md");
    let want = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}")).replace("\r\n", "\n");
    let got = compatibility_doc();
    for (i, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        assert_eq!(g, w, "line {} differs", i + 1);
    }
    assert_eq!(got, want);
}
