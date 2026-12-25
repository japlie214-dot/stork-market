# Pine Script compatibility

Every name below was compiled with Stork Market's Pine compiler (`crates/pine`), and
this is what it said. `cargo test -p rb-pine` fails while this file and the compiler disagree.

- **Supported**: the compiler knows the name (a call may still need its arguments).
- **Skipped**: the script runs; Stork warns and leaves that call out.
- **Not supported**: the script does not compile; the error names the call.

## Syntax

| Feature | Status |
|---|---|
| var / varip | Supported |
| if / else | Supported |
| switch | Supported |
| for / for…in / while | Supported |
| functions and tuples | Supported |
| methods | Supported |
| types (UDT) | Supported |
| array<float> generics | Supported |
| array<string> | Supported |
| matrix<float> | Supported |
| map<string, float> | Supported |
| enum | Supported |
| import | Not supported |
| export (libraries) | Not supported |

## Namespaces

| Namespace | Supported | Skipped | Not supported |
|---|---|---|---|
| `ta.*` | `accdist` `alma(` `atr(` `barssince(` `bb(` `bbw(` `cci(` `change(` `cmo(` `correlation(` `cross(` `crossover(` `crossunder(` `cum(` `dev(` `dmi(` `ema(` `falling(` `highest(` `highestbars(` `hma(` `kc(` `kcw(` `linreg(` `lowest(` `lowestbars(` `macd(` `max(` `median(` `mfi(` `min(` `mom(` `nvi` `obv` `percentile_nearest_rank(` `percentrank(` `pivothigh(` `pivotlow(` `pvi` `range(` `rising(` `rma(` `roc(` `rsi(` `sar(` `sma(` `stdev(` `stoch(` `supertrend(` `swma(` `tr` `tr(` `tsi(` `valuewhen(` `variance(` `vwap` `vwap(` `vwma(` `wma(` `wpr(` | — | `cog(` `iii` `mode(` `percentile_linear_interpolation(` `pivot_point_levels(` `pvt` `wad` `wvad` |
| `math.*` | `abs(` `acos(` `asin(` `atan(` `avg(` `ceil(` `cos(` `e` `exp(` `floor(` `log(` `log10(` `max(` `min(` `phi` `pi` `pow(` `round(` `round_to_mintick(` `rphi` `sign(` `sin(` `sqrt(` `sum(` `tan(` `todegrees(` `toradians(` | — | `random(` |
| `str.*` | `contains(` `format(` `format_time(` `length(` `lower(` `split(` `tostring(` `upper(` | — | `endswith(` `match(` `pos(` `repeat(` `replace(` `replace_all(` `startswith(` `substring(` `tonumber(` `trim(` |
| `array.*` | `avg(` `binary_search(` `clear(` `concat(` `copy(` `fill(` `first(` `from(` `get(` `includes(` `indexof(` `insert(` `join(` `last(` `lastindexof(` `max(` `median(` `min(` `new_bool(` `new_box(` `new_color(` `new_float(` `new_int(` `new_label(` `new_line(` `new_string(` `percentile_linear_interpolation(` `pop(` `push(` `range(` `remove(` `reverse(` `set(` `shift(` `size(` `slice(` `sort(` `stdev(` `sum(` `unshift(` `variance(` | — | `abs(` `covariance(` `every(` `mode(` `percentrank(` `some(` `sort_indices(` `standardize(` |
| `matrix.*` | `add_row(` `columns(` `det(` `get(` `inv(` `mult(` `new(` `rows(` `set(` `transpose(` | — | — |
| `map.*` | `clear(` `contains(` `get(` `keys(` `new(` `put(` `remove(` `size(` `values(` | — | — |
| `request.*` | `security(` | — | `currency_rate(` `dividends(` `earnings(` `economic(` `financial(` `quandl(` `security_lower_tf(` `seed(` `splits(` |
| `strategy.*` | `cancel(` `cancel_all(` `close(` `close_all(` `closedtrades` `closedtrades.entry_price(` `entry(` `equity` `exit(` `grossloss` `grossprofit` `initial_capital` `losstrades` `max_drawdown` `netprofit` `openprofit` `opentrades` `position_avg_price` `position_size` `wintrades` | — | `opentrades.entry_price(` `order(` `risk.allow_entry_in(` |
| `line.*` | `all` `copy(` `delete(` `get_price(` `get_x1(` `get_x2(` `get_y1(` `get_y2(` `new(` `set_color(` `set_extend(` `set_style(` `set_width(` `set_xy1(` `set_xy2(` | — | — |
| `box.*` | `all` `copy(` `delete(` `get_bottom(` `get_left(` `get_right(` `get_top(` `new(` `set_bgcolor(` `set_border_color(` `set_lefttop(` `set_rightbottom(` `set_text(` | — | — |
| `label.*` | `all` `copy(` `delete(` `get_text(` `get_x(` `get_y(` `new(` `set_color(` `set_size(` `set_style(` `set_text(` `set_textcolor(` `set_tooltip(` `set_xy(` | — | — |
| `table.*` | `all` `cell(` `cell_set_bgcolor(` `cell_set_text(` `clear(` `delete(` `merge_cells(` `new(` `set_position(` | — | — |
| `polyline.*` | `all` `delete(` `new(` | — | — |
| `linefill.*` | `all` `delete(` `get_line1(` `new(` `set_color(` | — | — |
| `chart.point.*` | `copy(` `from_index(` `from_time(` `new(` `now(` | — | — |
| `input.*` | `bool(` `color(` `enum(` `float(` `int(` `price(` `session(` `source(` `string(` `symbol(` `text_area(` `time(` `timeframe(` | — | — |
| `timeframe.*` | `change(` `from_seconds(` `in_seconds(` `isdaily` `isintraday` `isminutes` `ismonthly` `isseconds` `isticks` `isweekly` `main_period` `multiplier` `period` | — | — |
| `ticker.*` | `heikinashi(` `modify(` `new(` `standard(` | — | `inherit(` `kagi(` `linebreak(` `pointfigure(` `renko(` |
| `syminfo.*` | `basecurrency` `currency` `description` `mintick` `pointvalue` `session` `ticker` `tickerid` `timezone` `type` | — | `prefix` `root` |
| `barstate.*` | `isconfirmed` `isfirst` `ishistory` `islast` `islastconfirmedhistory` `isnew` `isrealtime` | — | — |
| `color.*` | `b(` `from_gradient(` `g(` `new(` `r(` `rgb(` `t(` | — | — |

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

`alert(` `alert.freq_all` `alert.freq_once_per_bar` `alert.freq_once_per_bar_close` `alertcondition(` `bar_index` `barcolor(` `barmerge.gaps_off` `barmerge.gaps_on` `barmerge.lookahead_off` `barmerge.lookahead_on` `barstate.isconfirmed` `barstate.isfirst` `barstate.ishistory` `barstate.islast` `barstate.islastconfirmedhistory` `barstate.isnew` `barstate.isrealtime` `bgcolor(` `bool(` `box.all` `chart.bg_color` `chart.fg_color` `close` `color(` `color.aqua` `color.b(` `color.black` `color.blue` `color.from_gradient(` `color.fuchsia` `color.g(` `color.gray` `color.green` `color.lime` `color.maroon` `color.navy` `color.new(` `color.olive` `color.orange` `color.purple` `color.r(` `color.red` `color.rgb(` `color.silver` `color.t(` `color.teal` `color.white` `color.yellow` `dayofmonth` `dayofmonth(` `dayofweek` `dayofweek(` `dayofweek.friday` `dayofweek.monday` `dayofweek.saturday` `dayofweek.sunday` `dayofweek.thursday` `dayofweek.tuesday` `dayofweek.wednesday` `display.all` `display.data_window` `display.none` `display.pane` `display.price_scale` `display.status_line` `extend.both` `extend.left` `extend.none` `extend.right` `fixnan(` `float(` `format.inherit` `format.mintick` `format.percent` `format.price` `format.volume` `high` `hl2` `hlc3` `hlcc4` `hline(` `hline.style_dashed` `hline.style_dotted` `hline.style_solid` `hour` `hour(` `iff(` `indicator(` `input(` `input.bool` `input.bool(` `input.color` `input.color(` `input.enum(` `input.float` `input.float(` `input.int(` `input.integer` `input.price(` `input.resolution` `input.session` `input.session(` `input.source` `input.source(` `input.string` `input.string(` `input.symbol(` `input.text_area(` `input.time(` `input.timeframe(` `int(` `label.all` `label.style_arrowdown` `label.style_arrowup` `label.style_circle` `label.style_cross` `label.style_diamond` `label.style_flag` `label.style_label_center` `label.style_label_down` `label.style_label_left` `label.style_label_lower_left` `label.style_label_lower_right` `label.style_label_right` `label.style_label_up` `label.style_label_upper_left` `label.style_label_upper_right` `label.style_none` `label.style_square` `label.style_triangledown` `label.style_triangleup` `label.style_xcross` `last_bar_index` `last_bar_time` `line.all` `line.style_arrow_both` `line.style_arrow_left` `line.style_arrow_right` `line.style_dashed` `line.style_dotted` `line.style_solid` `linefill.all` `location.abovebar` `location.absolute` `location.belowbar` `location.bottom` `location.top` `log.error(` `log.info(` `log.warning(` `low` `math.abs(` `math.acos(` `math.asin(` `math.atan(` `math.avg(` `math.ceil(` `math.cos(` `math.e` `math.exp(` `math.floor(` `math.log(` `math.log10(` `math.max(` `math.min(` `math.phi` `math.pi` `math.pow(` `math.round(` `math.round_to_mintick(` `math.rphi` `math.sign(` `math.sin(` `math.sqrt(` `math.sum(` `math.tan(` `math.todegrees(` `math.toradians(` `minute` `minute(` `month` `month(` `na(` `nz(` `ohlc4` `open` `order.ascending` `order.descending` `plot(` `plot.style_area` `plot.style_areabr` `plot.style_circles` `plot.style_columns` `plot.style_cross` `plot.style_histogram` `plot.style_line` `plot.style_linebr` `plot.style_stepline` `plot.style_stepline_diamond` `plot.style_steplinebr` `plotarrow(` `plotbar(` `plotcandle(` `plotchar(` `plotshape(` `polyline.all` `position.bottom_center` `position.bottom_left` `position.bottom_right` `position.middle_center` `position.middle_left` `position.middle_right` `position.top_center` `position.top_left` `position.top_right` `runtime.error(` `second` `second(` `session.isfirstbar` `session.isfirstbar_regular` `session.islastbar` `session.ismarket` `shape.arrowdown` `shape.arrowup` `shape.circle` `shape.cross` `shape.diamond` `shape.flag` `shape.labeldown` `shape.labelup` `shape.square` `shape.triangledown` `shape.triangleup` `shape.xcross` `size.auto` `size.huge` `size.large` `size.normal` `size.small` `size.tiny` `str.contains(` `str.format(` `str.format_time(` `str.length(` `str.lower(` `str.split(` `str.tostring(` `str.upper(` `strategy(` `strategy.cancel(` `strategy.cancel_all(` `strategy.cash` `strategy.close(` `strategy.close_all(` `strategy.closedtrades` `strategy.commission.cash_per_contract` `strategy.commission.cash_per_order` `strategy.commission.percent` `strategy.direction.all` `strategy.direction.long` `strategy.direction.short` `strategy.entry(` `strategy.equity` `strategy.exit(` `strategy.fixed` `strategy.grossloss` `strategy.grossprofit` `strategy.initial_capital` `strategy.long` `strategy.losstrades` `strategy.netprofit` `strategy.oca.cancel` `strategy.oca.none` `strategy.oca.reduce` `strategy.openprofit` `strategy.percent_of_equity` `strategy.position_avg_price` `strategy.position_size` `strategy.short` `strategy.wintrades` `syminfo.basecurrency` `syminfo.currency` `syminfo.description` `syminfo.mintick` `syminfo.pointvalue` `syminfo.session` `syminfo.ticker` `syminfo.tickerid` `syminfo.timezone` `syminfo.type` `ta.accdist` `ta.alma(` `ta.atr(` `ta.barssince(` `ta.bb(` `ta.bbw(` `ta.cci(` `ta.change(` `ta.cmo(` `ta.correlation(` `ta.cross(` `ta.crossover(` `ta.crossunder(` `ta.cum(` `ta.dev(` `ta.dmi(` `ta.ema(` `ta.falling(` `ta.highest(` `ta.highestbars(` `ta.hma(` `ta.kc(` `ta.kcw(` `ta.linreg(` `ta.lowest(` `ta.lowestbars(` `ta.macd(` `ta.max(` `ta.median(` `ta.mfi(` `ta.min(` `ta.mom(` `ta.nvi` `ta.obv` `ta.percentile_nearest_rank(` `ta.percentrank(` `ta.pivothigh(` `ta.pivotlow(` `ta.pvi` `ta.range(` `ta.rising(` `ta.rma(` `ta.roc(` `ta.rsi(` `ta.sar(` `ta.sma(` `ta.stdev(` `ta.stoch(` `ta.supertrend(` `ta.swma(` `ta.tr` `ta.tr(` `ta.tsi(` `ta.valuewhen(` `ta.variance(` `ta.vwap` `ta.vwap(` `ta.vwma(` `ta.wma(` `ta.wpr(` `table.all` `text.align_bottom` `text.align_center` `text.align_left` `text.align_right` `text.align_top` `ticker.heikinashi(` `ticker.modify(` `ticker.new(` `ticker.standard(` `time` `time(` `time_close` `time_close(` `timeframe.change(` `timeframe.from_seconds(` `timeframe.in_seconds(` `timeframe.isdaily` `timeframe.isdwm` `timeframe.isintraday` `timeframe.isminutes` `timeframe.ismonthly` `timeframe.isseconds` `timeframe.isticks` `timeframe.isweekly` `timeframe.main_period` `timeframe.multiplier` `timeframe.period` `timenow` `timestamp(` `volume` `weekofyear` `weekofyear(` `xloc.bar_index` `xloc.bar_time` `year` `year(` `yloc.abovebar` `yloc.belowbar` `yloc.price` 

</details>
