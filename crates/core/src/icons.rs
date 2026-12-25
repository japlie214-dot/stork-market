//! icons.go: the coins' and stocks' icons: fetching and the cache. Owner:
//! feeds and caches.
//!
//! Binance's website lists the coins' icons, CoinMarketCap's those of the coins
//! Binance does not; the list and the icons are kept in the cache folder, so
//! each is fetched once. Gate's tokenized stocks and leveraged tokens wear the
//! logo of the stock or the picture of the coin they track, and its perpetuals
//! on a stock the stock's logo. Until an icon is in, or when it has none, or
//! neither site is reachable, its first letter on a disc stands in. The window
//! draws them (symicon.rs).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures_util::future::BoxFuture;
use rb_market as market;

use crate::{model::Model, style::Color};

/// The list is asked for again after a week.
pub const ICON_LIST_AGE_MS: i64 = 7 * 24 * 3_600_000;
/// What did not come is asked for again after this.
pub const ICON_RETRY_MS: i64 = 10 * 60_000;
/// Downloads at once: a search shows 50 coins.
pub const ICON_PARALLEL: usize = 4;
/// The most an icon keeps across.
pub const ICON_PIXELS: usize = 64;
pub const ICON_LIMIT: usize = 128;
pub const LOGO_WHITE: Color = Color::rgb(0xff, 0xff, 0xff);
pub const LOGO_DARK: Color = Color::rgb(0x1e, 0x22, 0x2d);
pub const LOGO_INK: f64 = 0.84;
pub const LOGO_SIDE: usize = 4 * ICON_PIXELS;
/// A stock with no logo is not asked for again this run.
const NEVER_MS: i64 = 100 * 365 * 24 * 3_600_000;

pub type IconList = Arc<dyn Fn(HashMap<String, String>) -> BoxFuture<'static, anyhow::Result<HashMap<String, String>>> + Send + Sync>;
pub type IconFetch = Arc<dyn Fn(String) -> BoxFuture<'static, anyhow::Result<Vec<u8>>> + Send + Sync>;
pub type GateList = Arc<dyn Fn() -> BoxFuture<'static, anyhow::Result<market::GateInfo>> + Send + Sync>;

/// A decoded icon, straight RGBA; the app makes a texture of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IconImage {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// What an icon shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IconKind {
    /// Its code's first letter.
    #[default]
    Letter,
    /// A future's or an index's mark.
    Badge,
    /// A coin's picture or a stock's logo.
    Logo,
    /// What a leveraged token tracks, with its leverage.
    Leveraged,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct IconSpec {
    pub kind: IconKind,
    /// The icon's key: a coin's code, or "US:AAPL" for a stock.
    pub key: String,
    /// The letter until the picture is in.
    pub fallback: String,
    /// A logo's ring.
    pub ring: bool,
    /// A badge's text and color.
    pub text: String,
    pub color: String,
    /// A leveraged token's leverage: "3L", "5S".
    pub tag: String,
}

/// Where the icons are at.
#[derive(Default)]
pub struct IconsState {
    /// The cache folder, `None` to keep nothing: also the lists' and the
    /// bars'.
    pub dir: Option<PathBuf>,
    /// Test replacements of the list, a download and Gate's codes; `None`, the
    /// real ones.
    pub list: Option<IconList>,
    pub fetch: Option<IconFetch>,
    pub gate: Option<GateList>,
    /// The icons' addresses by coin, once the list is in.
    pub urls: Option<HashMap<String, String>>,
    /// The list is on its way; Binance gave it this run; when it last did not
    /// come.
    pub listing: bool,
    pub asked: bool,
    pub list_fail: i64,
    /// Gate's codes and perpetual kinds, once read; on their way; when they
    /// last did not come.
    pub gate_info: Option<market::GateInfo>,
    pub gating: bool,
    pub gate_fail: i64,
    pub bitmaps: HashMap<String, Arc<IconImage>>,
    pub used: HashMap<String, u64>,
    pub clock: u64,
    /// Coming.
    pub busy: HashSet<String>,
    /// Did not come, and when.
    pub failed: HashMap<String, i64>,
    /// Bounds the downloads.
    pub slots: Option<Arc<tokio::sync::Semaphore>>,
}

/// The stock perpetuals whose code is not the US stock's: SK hynix's Korean
/// shares by its US one, Berkshire's B shares with Yahoo's dash. One on no US
/// stock (TENCENT) finds no logo and keeps its letter.
fn perp_stock(base: &str) -> Option<&'static str> {
    match base {
        "SKHYNIX" => Some("US:SKHY"),
        "BRKB" => Some("US:BRK-B"),
        _ => None,
    }
}

/// The marks of the futures and indices, as TradingView has them: the index a
/// contract follows, or its metal, on a color of its own.
fn badge(sym: &str) -> Option<(&'static str, &'static str)> {
    Some(match sym {
        "CME:ES" | "CME:MES" => ("500", "#e03131"),
        "CME:NQ" | "CME:MNQ" => ("100", "#2962ff"),
        "CME:YM" | "CME:MYM" => ("30", "#1e3a8a"),
        "CME:RTY" | "CME:M2K" => ("2K", "#7c3aed"),
        "CME:GC" | "CME:MGC" => ("Au", "#c99a06"),
        "CME:SI" => ("Ag", "#64748b"),
        "CME:CL" | "CME:MCL" => ("OIL", "#374151"),
        "SSE:000001" => ("上证", "#1d4ed8"),
        "HKEX:HSI" => ("恒指", "#d92d20"),
        "CBOE:VIX" => ("VIX", "#d97706"),
        _ => return None,
    })
}

/// The commodity and index perpetuals' marks by what they trade: Binance's
/// metals and oils as their futures, and Gate's indices as the futures on them.
fn perp_badge(base: &str) -> Option<(&'static str, &'static str)> {
    match base {
        "XAU" => badge("CME:GC"),
        "XAG" => badge("CME:SI"),
        "XPT" => Some(("Pt", "#475569")),
        "XPD" => Some(("Pd", "#78716c")),
        "CL" | "BZ" => badge("CME:CL"),
        "NATGAS" | "NG" => Some(("GAS", "#0e7490")),
        "NAS100" => badge("CME:NQ"),
        "SPX500" => badge("CME:ES"),
        "US30" => badge("CME:YM"),
        "US2000" => badge("CME:RTY"),
        "HK50" => badge("HKEX:HSI"),
        "GER40" => Some(("DAX", "#d97706")),
        "UK100" => Some(("FTSE", "#1e3a8a")),
        "JPN225" => Some(("225", "#dc2626")),
        "KR200" => Some(("K200", "#0284c7")),
        "AUS200" => Some(("ASX", "#059669")),
        "TW88" => Some(("TW", "#7c3aed")),
        _ => None,
    }
}

/// The coin whose icon a market's goes by: a perpetual counted in thousands,
/// 1000PEPE, has PEPE's.
pub fn icon_coin(base: &str) -> &str {
    for p in ["1000000", "10000", "1000", "1M"] {
        if let Some(c) = base.strip_prefix(p)
            && c.starts_with(|c: char| c.is_ascii_uppercase())
        {
            return c;
        }
    }
    base
}

/// The first letter of `coin`, as 1000SATS's S; its first character when it has
/// no letter.
pub fn initial(coin: &str) -> String {
    match coin.chars().find(|c| c.is_alphabetic()).or_else(|| coin.chars().next()) {
        Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
        Some(c) => c.into(),
        None => "?".into(),
    }
}

/// The stand-ins' colors, one for each coin by its name.
pub fn disc_color(coin: &str) -> Color {
    const DISCS: [u32; 10] = [0xf7931a, 0x627eea, 0x26a17b, 0xe84142, 0x8247e5, 0x2775ca, 0xf0b90b, 0x14b8a6, 0xec4899, 0x64748b];
    // FNV-1a, as Go's.
    let h = coin.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    let c = DISCS[h as usize % DISCS.len()];
    Color::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The icon's key of a US stock: its logo from FMP, or the US stock another
/// market's code goes by.
fn stock_key(ticker: &str) -> String {
    perp_stock(ticker).map_or_else(|| format!("US:{ticker}"), str::to_string)
}

/// Where `coin`'s icon from `u` is kept: its name carries the address, so an
/// icon Binance changes is fetched again.
pub fn icon_file(dir: &Path, coin: &str, u: &str) -> PathBuf {
    let name = if coin.bytes().all(|b| b.is_ascii_alphanumeric()) {
        coin.to_string()
    } else {
        // nothing a file name could choke on
        format!("x{}", coin.bytes().map(|b| format!("{b:02x}")).collect::<String>())
    };
    let sum = u.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    dir.join("icons").join(format!("{name}-{sum:08x}"))
}

/// Where the icons' addresses are kept. Its name carries the list's sources:
/// the one of Binance's alone was icons.json.
pub fn icon_list_file(dir: &Path) -> PathBuf {
    dir.join("icons-v3.json")
}

pub fn gate_file(dir: &Path) -> PathBuf {
    dir.join("gate.json")
}

fn fresh(f: &Path) -> bool {
    let age = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|at| SystemTime::now().duration_since(at).ok());
    age.is_some_and(|a| a < Duration::from_millis(ICON_LIST_AGE_MS as u64))
}

fn read_icon_list_file(f: &Path) -> Option<(HashMap<String, String>, bool)> {
    let urls: HashMap<String, String> = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
    (!urls.is_empty()).then(|| (urls, fresh(f)))
}

/// The list kept in `dir`, if any, and whether it is under a week old. The old
/// one stands in, never fresh, until the new one is in.
pub fn read_icon_list(dir: &Path) -> (Option<HashMap<String, String>>, bool) {
    if let Some((urls, fresh)) = read_icon_list_file(&icon_list_file(dir)) {
        return (Some(urls), fresh);
    }
    (read_icon_list_file(&dir.join("icons.json")).map(|x| x.0), false)
}

pub fn write_icon_list(dir: &Path, urls: &HashMap<String, String>) {
    if let Ok(data) = serde_json::to_vec(urls) {
        write_file(&icon_list_file(dir), &data);
    }
}

fn read_gate(dir: &Path) -> (Option<market::GateInfo>, bool) {
    let f = gate_file(dir);
    let info: Option<market::GateInfo> = std::fs::read(&f).ok().and_then(|d| serde_json::from_slice(&d).ok());
    match info {
        Some(i) if !i.coins.is_empty() && !i.perps.is_empty() => (Some(i), fresh(&f)),
        _ => (None, false),
    }
}

/// Writes beside `name` and renames over it, so a reader never sees half of it.
pub fn write_file(name: &Path, data: &[u8]) {
    if let Some(dir) = name.parent()
        && std::fs::create_dir_all(dir).is_err()
    {
        return;
    }
    let mut tmp = name.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, name).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// A picture as premultiplied RGBA, 0 to 255.
#[derive(Clone)]
struct Picture {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Picture {
    fn filled(w: usize, h: usize, c: [f32; 4]) -> Picture {
        Picture { w, h, px: vec![c; w * h] }
    }

    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        self.px[y * self.w + x]
    }

    fn png(data: &[u8]) -> anyhow::Result<Picture> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info()?;
        let size = reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("image too large"))?;
        let header = reader.info();
        anyhow::ensure!(header.width <= 4096 && header.height <= 4096 && size > 0, "image too large");
        let mut buf = vec![0; size];
        let info = reader.next_frame(&mut buf)?;
        buf.truncate(info.buffer_size());
        let (w, h) = (info.width as usize, info.height as usize);
        let channels = info.color_type.samples();
        let px = buf
            .chunks_exact(channels)
            .map(|p| {
                let (r, g, b, a) = match info.color_type {
                    png::ColorType::Grayscale => (p[0], p[0], p[0], 255),
                    png::ColorType::GrayscaleAlpha => (p[0], p[0], p[0], p[1]),
                    png::ColorType::Rgb => (p[0], p[1], p[2], 255),
                    _ => (p[0], p[1], p[2], p[3]),
                };
                let m = |v: u8| (f32::from(v) * f32::from(a) / 255.0).round();
                [m(r), m(g), m(b), f32::from(a)]
            })
            .collect();
        Ok(Picture { w, h, px })
    }

    fn image(&self) -> IconImage {
        let rgba = self
            .px
            .iter()
            .flat_map(|p| {
                let a = p[3].round().clamp(0.0, 255.0);
                let s = |v: f32| if a > 0.0 { (v * 255.0 / a).round().clamp(0.0, 255.0) as u8 } else { 0 };
                [s(p[0]), s(p[1]), s(p[2]), a as u8]
            })
            .collect();
        IconImage { w: self.w, h: self.h, rgba }
    }

    /// The part at `x0, y0`, `sw` by `sh`, resampled to `w` by `h` with the
    /// Catmull-Rom filter.
    fn scaled(&self, x0: usize, y0: usize, sw: usize, sh: usize, w: usize, h: usize) -> Picture {
        // For each place of the output, the sources it takes and their weights.
        fn taps(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
            let scale = from as f32 / to as f32;
            let support = 2.0 * scale.max(1.0);
            (0..to)
                .map(|i| {
                    let mid = (i as f32 + 0.5) * scale - 0.5;
                    let lo = ((mid - support).ceil().max(0.0)) as usize;
                    let hi = ((mid + support).floor() as usize).min(from - 1);
                    let mut weights: Vec<f32> = (lo..=hi)
                        .map(|j| {
                            let t = ((j as f32 - mid) / scale.max(1.0)).abs();
                            if t < 1.0 {
                                (1.5 * t - 2.5) * t * t + 1.0
                            } else if t < 2.0 {
                                ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0
                            } else {
                                0.0
                            }
                        })
                        .collect();
                    let sum: f32 = weights.iter().sum();
                    weights.iter_mut().for_each(|w| *w /= sum);
                    (lo, weights)
                })
                .collect()
        }
        let mix = |at: &dyn Fn(usize) -> [f32; 4], lo: usize, weights: &[f32]| {
            let mut out = [0.0f32; 4];
            for (k, wt) in weights.iter().enumerate() {
                let p = at(lo + k);
                for c in 0..4 {
                    out[c] += p[c] * wt;
                }
            }
            out
        };
        let (across, down) = (taps(sw, w), taps(sh, h));
        let mut wide = Picture::filled(w, sh, [0.0; 4]);
        for y in 0..sh {
            for (x, (lo, wt)) in across.iter().enumerate() {
                wide.px[y * w + x] = mix(&|j| self.at(x0 + j, y0 + y), *lo, wt);
            }
        }
        let mut out = Picture::filled(w, h, [0.0; 4]);
        for (y, (lo, wt)) in down.iter().enumerate() {
            for x in 0..w {
                let mut p = mix(&|j| wide.at(x, j), *lo, wt);
                // the filter overshoots: stay a premultiplied color
                p[3] = p[3].round().clamp(0.0, 255.0);
                for c in 0..3 {
                    p[c] = p[c].round().clamp(0.0, p[3]);
                }
                out.px[y * w + x] = p;
            }
        }
        out
    }

    /// Made `n` across at most, its shape kept.
    fn shrunk(self, n: usize) -> Picture {
        let (w, h) = (self.w, self.h);
        if w <= n && h <= n {
            return self;
        }
        let (to_w, to_h) = if w > h { (n, (h * n / w).max(1)) } else { ((w * n / h).max(1), n) };
        self.scaled(0, 0, w, h, to_w, to_h)
    }
}

/// Decodes an icon, made [`ICON_PIXELS`] across at most.
pub fn decode_icon(data: &[u8]) -> anyhow::Result<IconImage> {
    Ok(Picture::png(data)?.shrunk(ICON_PIXELS).image())
}

/// Decodes a company's logo as the disc it shows on.
pub fn decode_logo(data: &[u8]) -> anyhow::Result<IconImage> {
    Ok(logo_disc(Picture::png(data)?).image())
}

/// Whether two opaque colors look the same: a tile's faint gradient (SpaceX's)
/// is one color.
fn same_ink(p: [f32; 4], q: [f32; 4]) -> bool {
    let d: f32 = (0..3).map(|c| (p[c] - q[c]).abs()).sum();
    p[3] >= 240.0 && q[3] >= 240.0 && d < 48.0
}

/// The color of the tile a logo is drawn on: what the middles of its four sides
/// agree on, opaque. A mark on nothing has none.
fn logo_tile(img: &Picture) -> Option<[f32; 4]> {
    let (w, h) = (img.w, img.h);
    let inset = (w.min(h) * 6 / 100).max(2).min(w.min(h) - 1);
    let c = img.at(w / 2, inset);
    if c[3] < 240.0 {
        return None;
    }
    let others = [(w / 2, h - 1 - inset), (inset, h / 2), (w - 1 - inset, h / 2)];
    others.iter().all(|&(x, y)| same_ink(img.at(x, y), c)).then_some(c)
}

/// Where a logo's mark is, apart from its tile or the nothing around it (x0, y0,
/// width, height), and whether it is mostly light.
fn logo_mark(img: &Picture, tile: Option<[f32; 4]>) -> ((usize, usize, usize, usize), bool) {
    let (mut x0, mut y0, mut x1, mut y1) = (img.w, img.h, 0, 0);
    let (mut ink, mut light) = (0.0f32, 0.0f32);
    for y in 0..img.h {
        for x in 0..img.w {
            let c = img.at(x, y);
            if c[3] < 32.0 || tile.is_some_and(|bg| same_ink(c, bg)) {
                continue;
            }
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            ink += c[3];
            // premultiplied: light against its own alpha
            if 299.0 * c[0] + 587.0 * c[1] + 114.0 * c[2] > 820.0 * c[3] {
                light += c[3];
            }
        }
    }
    if x1 <= x0 {
        return ((0, 0, img.w, img.h), false);
    }
    ((x0, y0, x1 - x0, y1 - y0), light * 4.0 > ink * 3.0)
}

/// Paints what of `img` lies past the disc inscribed in it with `out`, its edge
/// smoothed.
fn clip_to_disc(img: &mut Picture, out: [f32; 4]) {
    let (cx, cy) = (img.w as f32 / 2.0, img.h as f32 / 2.0);
    let r = img.w.min(img.h) as f32 / 2.0;
    for y in 0..img.h {
        for x in 0..img.w {
            let inside = (r - (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) + 0.5).clamp(0.0, 1.0);
            if inside == 1.0 {
                continue;
            }
            let p = &mut img.px[y * img.w + x];
            for c in 0..4 {
                p[c] = (p[c] * inside + out[c] * (1.0 - inside)).round();
            }
        }
    }
}

/// A company's logo made a disc [`ICON_PIXELS`] across. FMP's logos are a mark
/// on nothing (Tesla's) or on a square tile of a color (Equinix's white,
/// iShares' blue), its corners rounded at times (PDD's): put as it is in a disc,
/// the tile shows as a square in it. The disc is the tile's color, else white,
/// or dark for a mark mostly light; the mark, the room around it cut off, fills
/// it, its diagonal [`LOGO_INK`] of the disc's width.
fn logo_disc(img: Picture) -> Picture {
    let mut src = img.shrunk(LOGO_SIDE);
    let tile = logo_tile(&src);
    if let Some(bg) = tile {
        clip_to_disc(&mut src, bg); // what of a rounded tile's corners shows past the disc
    }
    let ((mx, my, mw, mh), light) = logo_mark(&src, tile);
    let solid = |c: Color| [f32::from(c.r), f32::from(c.g), f32::from(c.b), 255.0];
    let fill = tile.unwrap_or_else(|| solid(if light { LOGO_DARK } else { LOGO_WHITE }));
    let n = ICON_PIXELS;
    let mut out = Picture::filled(n, n, fill);
    let s = LOGO_INK * n as f64 / (mw as f64).hypot(mh as f64);
    let size = |v: usize| ((v as f64 * s).round() as usize).clamp(1, n);
    let (dw, dh) = (size(mw), size(mh));
    let mark = src.scaled(mx, my, mw, mh, dw, dh);
    for y in 0..dh {
        for x in 0..dw {
            let p = mark.at(x, y);
            let q = &mut out.px[(y + (n - dh) / 2) * n + x + (n - dw) / 2];
            for c in 0..4 {
                q[c] = p[c] + q[c] * (1.0 - p[3] / 255.0);
            }
        }
    }
    clip_to_disc(&mut out, [0.0; 4]);
    out
}

impl Model {
    /// Reads the list of icons from the cache folder or, a week old or missing,
    /// from Binance, keeping the old one if Binance does not answer. `remote`
    /// asks Binance whatever the folder holds: for a coin the list kept lacks,
    /// listed since.
    pub fn load_icons(&mut self, remote: bool) {
        let now = self.now();
        let ic = &mut self.icons;
        if ic.listing || now - ic.list_fail < ICON_RETRY_MS || ic.urls.is_some() && !remote {
            return;
        }
        ic.listing = true;
        let (dir, list, kept) = (ic.dir.clone(), ic.list.clone(), ic.urls.clone().unwrap_or_default());
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let (mut urls, mut up_to_date, mut asked) = (None, false, false);
            let mut kept = kept;
            if !remote && let Some(dir) = &dir {
                (urls, up_to_date) = read_icon_list(dir);
                kept = urls.clone().unwrap_or_default();
            }
            if !up_to_date {
                let got = tokio::time::timeout(Duration::from_secs(60), async {
                    match list {
                        Some(list) => list(kept).await,
                        None => market::coin_icons(&http, &kept).await,
                    }
                })
                .await;
                if let Ok(Ok(got)) = got {
                    if let Some(dir) = &dir {
                        write_icon_list(dir, &got);
                    }
                    (urls, asked) = (Some(got), true);
                }
            }
            post.post(move |m| {
                m.icons.listing = false;
                m.icons.asked |= asked;
                match urls {
                    Some(urls) => m.icons.urls = Some(urls),
                    None => m.icons.list_fail = m.now(),
                }
            });
        })
        .detach();
    }

    /// Reads what Gate's codes stand for from the cache folder or, a week old or
    /// missing, from Gate, keeping the old one if Gate does not answer.
    pub fn load_gate(&mut self) {
        let now = self.now();
        let ic = &mut self.icons;
        if ic.gating || ic.gate_info.is_some() || now - ic.gate_fail < ICON_RETRY_MS {
            return;
        }
        ic.gating = true;
        let (dir, list) = (ic.dir.clone(), ic.gate.clone());
        let (http, post) = (self.http.clone(), self.post());
        self.spawn(async move {
            let (mut got, up_to_date) = dir.as_deref().map_or((None, false), read_gate);
            if !up_to_date {
                let info = tokio::time::timeout(Duration::from_secs(60), async {
                    match list {
                        Some(list) => list().await,
                        None => market::gate::Gate { http, perp: false, ws: String::new() }.info().await,
                    }
                })
                .await;
                if let Ok(Ok(info)) = info {
                    if let (Some(dir), Ok(data)) = (&dir, serde_json::to_vec(&info)) {
                        write_file(&gate_file(dir), &data);
                    }
                    got = Some(info);
                }
            }
            post.post(move |m| {
                m.icons.gating = false;
                match got {
                    Some(info) => m.icons.gate_info = Some(info),
                    None => m.icons.gate_fail = m.now(),
                }
            });
        })
        .detach();
    }

    /// `coin`'s icon, `None` until it is in or when there is none. Asked for the
    /// first time, it is read from the cache folder or downloaded.
    pub fn icon(&mut self, coin: &str) -> Option<Arc<IconImage>> {
        if let Some(b) = self.icons.bitmaps.get(coin).cloned() {
            self.icons.clock += 1;
            self.icons.used.insert(coin.into(), self.icons.clock);
            return Some(b);
        }
        // a stock's logo: no list to ask
        let logo = coin.strip_prefix("US:");
        let u = match logo {
            Some(code) => market::stock_logo(code),
            None => {
                let Some(urls) = &self.icons.urls else {
                    self.load_icons(false);
                    return None;
                };
                let u = urls.get(coin).cloned().unwrap_or_default();
                if u.is_empty() && !self.icons.asked {
                    self.load_icons(true); // a coin listed since the list was kept
                }
                u
            }
        };
        let now = self.now();
        if u.is_empty() || self.icons.busy.contains(coin) || self.icons.failed.get(coin).is_some_and(|&at| now - at < ICON_RETRY_MS) {
            return None;
        }
        self.icons.busy.insert(coin.into());
        let file = self.icons.dir.as_deref().map(|d| icon_file(d, coin, &u));
        let fetch = self.icons.fetch.clone();
        let slots = self.icons.slots.get_or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(ICON_PARALLEL))).clone();
        let (http, post, coin, stock) = (self.http.clone(), self.post(), coin.to_string(), logo.is_some());
        self.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let decode = if stock { decode_logo } else { decode_icon };
            let kept = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|d| decode(&d).ok());
            let got = match kept {
                Some(b) => Ok(b),
                None => {
                    // not kept yet, or damaged
                    let data = tokio::time::timeout(Duration::from_secs(30), async {
                        match fetch {
                            Some(fetch) => fetch(u).await,
                            None => market::Binance { http, ..Default::default() }.icon(&u).await,
                        }
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
                    data.and_then(|data| {
                        let b = decode(&data)?;
                        if let Some(f) = &file {
                            write_file(f, &data);
                        }
                        Ok(b)
                    })
                }
            };
            // none there: not asked again this run
            let got = got.map_err(|e| e.chain().any(|e| e.is::<market::NoIcon>()));
            post.post(move |m| {
                m.icons.busy.remove(&coin);
                match got {
                    Err(none) => {
                        let at = m.now() + if none { NEVER_MS } else { 0 };
                        m.icons.failed.insert(coin, at);
                    }
                    Ok(b) => {
                        m.icons.failed.remove(&coin);
                        if m.icons.bitmaps.len() >= ICON_LIMIT
                            && let Some(oldest) = m.icons.bitmaps.keys().min_by_key(|k| m.icons.used.get(*k).copied().unwrap_or(0)).cloned()
                        {
                            m.icons.used.remove(&oldest);
                            m.icons.bitmaps.remove(&oldest);
                        }
                        m.icons.clock += 1;
                        m.icons.used.insert(coin.clone(), m.icons.clock);
                        m.icons.bitmaps.insert(coin, Arc::new(b));
                    }
                }
            });
        })
        .detach();
        None
    }

    /// How `sym`'s icon is drawn now: the logo of the stock a stock perpetual or
    /// a Gate tokenized stock is, a future's badge, a Gate leveraged token's
    /// tracked coin or stock with its leverage, or the coin's own icon.
    pub fn icon_spec(&mut self, sym: &str) -> IconSpec {
        let base = self.names(sym).0;
        let logo = |key: String, fallback: String| IconSpec { kind: IconKind::Logo, key, fallback, ring: true, ..Default::default() };
        let letter = |key: String| IconSpec { kind: IconKind::Letter, key, ..Default::default() };
        if let Some(stock) = self.logo_of(sym) {
            return logo(stock, base);
        }
        if let Some((text, color)) = self.badge_of(sym) {
            return IconSpec { kind: IconKind::Badge, text: text.into(), color: color.into(), ..Default::default() };
        }
        if market::is_listed(sym) {
            return letter(base);
        }
        let coin = icon_coin(&base).to_string();
        if market::exchange_of(sym).is_some_and(|ex| ex.name == "Gate") {
            if self.icons.gate_info.is_none() {
                self.load_gate();
            } else if market::is_perp(sym) {
                // A search row has no symbol info yet: Gate's perpetual kinds say
                // which are on a stock, as its stock tokens do on spot.
                if self.icons.gate_info.as_ref().and_then(|g| g.perps.get(&coin)).is_some_and(|k| k == "stocks") {
                    return logo(stock_key(&coin), base);
                }
            } else if let Some(g) = self.icons.gate_info.as_ref().and_then(|g| g.coins.get(&coin)).cloned() {
                if g.leveraged.is_empty() {
                    return logo(stock_key(&g.underlying), base);
                }
                return match self.tracked_key(&g.underlying) {
                    Some(key) => IconSpec { kind: IconKind::Leveraged, key, fallback: initial(&g.underlying), tag: g.leveraged, ..Default::default() },
                    None => letter(initial(&g.underlying)),
                };
            }
        }
        IconSpec { kind: IconKind::Logo, key: coin.clone(), fallback: coin, ..Default::default() }
    }

    /// The icon's key of the coin or stock a leveraged token tracks: a coin's
    /// code ("ETH"), or a stock's logo ("US:AAPL"). `None` while the list it
    /// needs is not in yet.
    fn tracked_key(&mut self, under: &str) -> Option<String> {
        if let Some(g) = self.icons.gate_info.as_ref().and_then(|g| g.coins.get(under))
            && g.leveraged.is_empty()
        {
            return Some(stock_key(&g.underlying));
        }
        if let Some(k) = perp_stock(under) {
            return Some(k.into());
        }
        let Some(urls) = &self.icons.urls else {
            self.load_icons(false);
            return None;
        };
        Some(if urls.get(under).is_some_and(|u| !u.is_empty()) { under.into() } else { format!("US:{under}") })
    }

    /// The stock whose logo `sym` wears, "US:NVDA": its own, or a perpetual's on
    /// it.
    fn logo_of(&self, sym: &str) -> Option<String> {
        if sym.starts_with("US:") {
            return Some(sym.into());
        }
        if !market::is_perp(sym) {
            return None;
        }
        let base = self.names(sym).0;
        // A perpetual of another exchange's, as Gate's SKHYNIX: only the ones
        // listed here are known to be stocks.
        let stock = self.infos.get(sym).is_some_and(|i| i.desc == "股票永续");
        perp_stock(&base).map(str::to_string).or_else(|| stock.then(|| format!("US:{base}")))
    }

    /// `sym`'s badge: a future's or an index's, or the metal, oil or index a
    /// perpetual trades, as the future on it.
    pub fn badge_of(&self, sym: &str) -> Option<(&'static str, &'static str)> {
        badge(sym).or_else(|| if market::is_perp(sym) { perp_badge(&self.names(sym).0) } else { None })
    }
}
