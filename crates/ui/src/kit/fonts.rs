//! The machine's own fonts: Segoe UI on Windows, the system's on macOS,
//! Noto or DejaVu on Linux, each in four real weights, with a Chinese face
//! behind them and egui's built-in ones behind that.
//!
//! Prices must line up in columns, so digits are tabular in every weight:
//! egui shapes text with the default OpenType features only, so where a font's
//! digits are proportional (Segoe UI Semibold, the variable faces, SF) its
//! `tnum` feature is renamed in memory to one the shaper applies on its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use egui::epaint::text::{VariationCoords, FontTweak};
use egui::{FontData, FontDefinitions, FontFamily};

/// The weights text is set in.
pub const WEIGHTS: [u16; 4] = [400, 500, 600, 700];

/// The family text of `weight` is set in (the nearest of [`WEIGHTS`]).
pub fn family(weight: u16) -> FontFamily {
    match weight {
        ..=449 => FontFamily::Proportional,
        450..=549 => FontFamily::Name("w500".into()),
        550..=649 => FontFamily::Name("w600".into()),
        _ => FontFamily::Name("w700".into()),
    }
}

/// A face to load: a file, the face in it, and the weight to set on its
/// `wght` axis when it is a variable one.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub path: PathBuf,
    pub index: u32,
    pub wght: Option<f32>,
}

impl Face {
    fn fixed(path: PathBuf) -> Face {
        Face {
            path,
            index: 0,
            wght: None,
        }
    }
}

/// The files chosen on this machine.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Latin faces for 400, 500, 600 and 700.
    pub ui: [Option<Face>; 4],
    /// Chinese faces for the same weights.
    pub cjk: [Option<Face>; 4],
    pub symbols: Option<Face>,
    pub mono: Option<Face>,
}

fn first(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        dirs.iter()
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    })
}

#[cfg(windows)]
fn find() -> Found {
    let mut dirs = vec![
        std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("Fonts"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
    }
    let face = |names: &[&str]| first(&dirs, names).map(Face::fixed);
    let variable = first(&dirs, &["SegUIVar.ttf"]);
    let at = |wght: f32| {
        variable.clone().map(|path| Face {
            path,
            index: 0,
            wght: Some(wght),
        })
    };
    let regular = face(&["segoeui.ttf"]).or_else(|| at(400.0));
    let bold = face(&["segoeuib.ttf"]).or_else(|| at(700.0));
    // The Windows Regular and Bold faces have tabular default numerals.
    // Intermediate Segoe faces can retain proportional advances after shaping.
    let medium = regular.clone();
    let semibold = bold.clone().or_else(|| regular.clone());
    let han = face(&["msyh.ttc", "msyh.ttf", "Deng.ttf", "simsun.ttc"]);
    let han_bold = face(&["msyhbd.ttc", "msyhbd.ttf", "Dengb.ttf"]).or_else(|| han.clone());
    Found {
        ui: [regular, medium, semibold, bold],
        cjk: [han.clone(), han, han_bold.clone(), han_bold],
        symbols: face(&["seguisym.ttf"]),
        mono: face(&["consola.ttf", "CascadiaMono.ttf", "cour.ttf"]),
    }
}

#[cfg(target_os = "macos")]
fn find() -> Found {
    let mut dirs = vec![
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts/Supplemental"),
        PathBuf::from("/Library/Fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Library/Fonts"));
    }
    let system = first(&dirs, &["SFNS.ttf", "SFNSText.ttf"]);
    let fallback = first(&dirs, &["Helvetica.ttc", "Arial.ttf"]).map(Face::fixed);
    let ui = WEIGHTS.map(|w| {
        system
            .clone()
            .map(|path| Face {
                path,
                index: 0,
                wght: Some(f32::from(w)),
            })
            .or_else(|| fallback.clone())
    });
    let han = first(
        &dirs,
        &[
            "PingFang.ttc",
            "Hiragino Sans GB.ttc",
            "STHeiti Light.ttc",
            "Arial Unicode.ttf",
        ],
    )
    .map(Face::fixed);
    let han_bold = first(&dirs, &["STHeiti Medium.ttc"])
        .map(Face::fixed)
        .or_else(|| han.clone());
    Found {
        ui,
        cjk: [han.clone(), han, han_bold.clone(), han_bold],
        symbols: first(&dirs, &["Apple Symbols.ttf"]).map(Face::fixed),
        mono: first(&dirs, &["SFNSMono.ttf", "Menlo.ttc", "Monaco.ttf"]).map(Face::fixed),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn find() -> Found {
    let mut dirs = Vec::new();
    let mut roots = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(&home).join(".local/share/fonts"));
        roots.push(PathBuf::from(home).join(".fonts"));
    }
    for root in roots {
        walk(&root, 0, &mut dirs);
    }
    let face = |names: &[&str]| first(&dirs, names).map(Face::fixed);
    let variable = first(&dirs, &["NotoSans[wdth,wght].ttf", "NotoSans[wght].ttf"]);
    let weight = |w: u16, names: &[&str]| {
        face(names).or_else(|| {
            variable.clone().map(|path| Face {
                path,
                index: 0,
                wght: Some(f32::from(w)),
            })
        })
    };
    let regular = weight(400, &["NotoSans-Regular.ttf"])
        .or_else(|| face(&["DejaVuSans.ttf", "LiberationSans-Regular.ttf"]));
    let bold = weight(700, &["NotoSans-Bold.ttf"])
        .or_else(|| face(&["DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf"]));
    let medium = weight(500, &["NotoSans-Medium.ttf"]).or_else(|| regular.clone());
    let semibold = weight(600, &["NotoSans-SemiBold.ttf"]).or_else(|| bold.clone());
    let han = face(&[
        "NotoSansCJK-Regular.ttc",
        "NotoSansCJKsc-Regular.otf",
        "NotoSansSC-Regular.otf",
        "wqy-microhei.ttc",
        "wqy-zenhei.ttc",
        "DroidSansFallbackFull.ttf",
    ]);
    let han_bold = face(&["NotoSansCJK-Bold.ttc", "NotoSansCJKsc-Bold.otf"]).or_else(|| han.clone());
    Found {
        ui: [regular, medium, semibold, bold],
        cjk: [han.clone(), han, han_bold.clone(), han_bold],
        symbols: face(&["DejaVuSans.ttf", "NotoSansSymbols-Regular.ttf"]),
        mono: face(&[
            "DejaVuSansMono.ttf",
            "NotoSansMono-Regular.ttf",
            "LiberationMono-Regular.ttf",
        ]),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    out.push(dir.to_path_buf());
    for entry in entries.flatten() {
        let path = entry.path();
        if depth < 4 && path.is_dir() {
            walk(&path, depth + 1, out);
        }
    }
}

/// The fonts this machine offers.
pub fn found() -> &'static Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(find)
}

fn load(face: &Face) -> Option<FontData> {
    static FILES: OnceLock<std::sync::Mutex<Vec<(PathBuf, Arc<Vec<u8>>)>>> = OnceLock::new();
    let files = FILES.get_or_init(Default::default);
    let mut files = files.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = match files.iter().find(|(path, _)| *path == face.path) {
        Some((_, bytes)) => bytes.clone(),
        None => {
            let mut bytes = read(&face.path)?;
            tabular_digits(&mut bytes, face.index);
            let bytes = Arc::new(bytes);
            files.push((face.path.clone(), bytes.clone()));
            bytes
        }
    };
    let mut data = FontData::from_blob(bytes, face.index);
    if let Some(wght) = face.wght {
        data = data.tweak(FontTweak {
            coords: VariationCoords::new([(b"wght", wght)]),
            ..Default::default()
        });
    }
    Some(data)
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    // A damaged or unsupported file must not take the window down: egui
    // panics on one.
    looks_like_a_font(&bytes).then_some(bytes)
}

/// Whether the bytes start as a TrueType, OpenType or collection file does.
fn looks_like_a_font(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some([0, 1, 0, 0] | b"OTTO" | b"ttcf" | b"true")
    )
}

/// The definitions egui is given: the families of [`family`] and the
/// monospace one.
pub fn definitions() -> FontDefinitions {
    static DEFINITIONS: OnceLock<FontDefinitions> = OnceLock::new();
    DEFINITIONS.get_or_init(build).clone()
}

fn build() -> FontDefinitions {
    let found = found();
    let mut defs = FontDefinitions::default();
    let builtin = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mono_builtin = defs
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let mut add = |name: String, face: &Option<Face>| -> Option<String> {
        let data = load(face.as_ref()?)?;
        defs.font_data.insert(name.clone(), Arc::new(data));
        Some(name)
    };
    let symbols = add("symbols".into(), &found.symbols);
    let mono = add("mono".into(), &found.mono);
    let mut families = Vec::new();
    let mut cjk_regular = None;
    for (i, weight) in WEIGHTS.into_iter().enumerate() {
        let ui = add(format!("ui{weight}"), &found.ui[i]);
        // One face often serves two weights: it is kept once.
        let cjk = (0..i)
            .find(|&j| found.cjk[j] == found.cjk[i])
            .map(|j| format!("cjk{}", WEIGHTS[j]))
            .or_else(|| add(format!("cjk{weight}"), &found.cjk[i]));
        if i == 0 {
            cjk_regular.clone_from(&cjk);
        }
        let list: Vec<String> = [ui, cjk, symbols.clone()]
            .into_iter()
            .flatten()
            .chain(builtin.iter().cloned())
            .collect();
        families.push((family(weight), list));
    }
    families.push((
        FontFamily::Monospace,
        [mono, cjk_regular, symbols]
            .into_iter()
            .flatten()
            .chain(mono_builtin)
            .collect(),
    ));
    defs.families.extend(families);
    defs
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Features HarfBuzz shapers apply to all text unasked, rare in Latin fonts.
const ALWAYS_ON: [&[u8; 4]; 8] = [
    b"rclt", b"rlig", b"clig", b"dist", b"abvm", b"blwm", b"mark", b"mkmk",
];

/// Renames the face's `tnum` feature to an always-applied one that none of the
/// scripts listing it already has, so digits come out tabular. Returns whether
/// anything was renamed. Shapers do not check table checksums.
fn tabular_digits(bytes: &mut [u8], index: u32) -> bool {
    let Some(patches) = tnum_patches(bytes, index) else {
        return false;
    };
    for (at, tag) in &patches {
        if let Some(slot) = bytes.get_mut(*at..*at + 4) {
            slot.copy_from_slice(*tag);
        }
    }
    !patches.is_empty()
}

/// Where a table of the face starts.
fn table(b: &[u8], index: u32, name: &[u8; 4]) -> Option<usize> {
    let face = if b.get(..4)? == b"ttcf" {
        if index >= u32_at(b, 8)? {
            return None;
        }
        u32_at(b, 12 + 4 * index as usize)? as usize
    } else {
        0
    };
    let tables = u16_at(b, face + 4)? as usize;
    (0..tables).find_map(|i| {
        let record = face + 12 + 16 * i;
        (b.get(record..record + 4)? == name).then(|| u32_at(b, record + 8))?
    })
    .map(|at| at as usize)
}

fn tnum_patches(b: &[u8], index: u32) -> Option<Vec<(usize, &'static [u8; 4])>> {
    let gsub = table(b, index, b"GSUB")?;
    let scripts = gsub + u16_at(b, gsub + 4)? as usize;
    let features = gsub + u16_at(b, gsub + 6)? as usize;

    let count = u16_at(b, features)? as usize;
    let record = |i: usize| features + 2 + 6 * i;
    let tag = |i: usize| b.get(record(i)..record(i) + 4);
    let tnum: Vec<usize> = (0..count).filter(|&i| tag(i) == Some(b"tnum")).collect();
    if tnum.is_empty() {
        return Some(Vec::new());
    }

    // The tags of every script and language that has tnum: the new name must
    // not be one of them, or the shaper would find that one first.
    let mut taken: Vec<&[u8]> = Vec::new();
    let mut language = |at: usize| -> Option<()> {
        let n = u16_at(b, at + 4)? as usize;
        let indices: Vec<usize> = (0..n)
            .map(|i| u16_at(b, at + 6 + 2 * i).map(usize::from))
            .collect::<Option<_>>()?;
        if indices.iter().any(|i| tnum.contains(i)) {
            taken.extend(indices.iter().filter_map(|&i| tag(i)));
        }
        Some(())
    };
    for s in 0..u16_at(b, scripts)? as usize {
        let script = scripts + u16_at(b, scripts + 2 + 6 * s + 4)? as usize;
        let default = u16_at(b, script)? as usize;
        if default != 0 {
            language(script + default)?;
        }
        for l in 0..u16_at(b, script + 2)? as usize {
            language(script + u16_at(b, script + 4 + 6 * l + 4)? as usize)?;
        }
    }
    let new = ALWAYS_ON
        .into_iter()
        .find(|t| !taken.iter().any(|x| *x == t.as_slice()))?;
    Some(tnum.into_iter().map(|i| (record(i), new)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_is_left_alone() {
        let mut junk = vec![0, 1, 0, 0, 0xff, 0xff, 1, 2, 3];
        assert!(!tabular_digits(&mut junk, 0));
        assert!(!tabular_digits(&mut [], 0));
        assert!(!tabular_digits(&mut *b"ttcf\0\0\0\0\0\0\0\x01".to_vec(), 4));
    }

    #[test]
    fn every_weight_has_a_family_even_with_no_system_fonts() {
        let defs = definitions();
        for weight in WEIGHTS {
            let faces = defs.families.get(&family(weight)).expect("a family");
            assert!(!faces.is_empty());
            for name in faces {
                assert!(defs.font_data.contains_key(name), "{name}");
            }
        }
        assert!(defs.families.contains_key(&FontFamily::Monospace));
    }

    /// Prices stand in columns: "1111" is as wide as "0000" in every weight.
    #[test]
    fn digits_are_tabular_in_every_weight() {
        if found().ui.iter().all(Option::is_none) {
            return;
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let mut widths = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for weight in WEIGHTS {
                let width = |text: &str| {
                    ui.painter()
                        .layout_no_wrap(
                            text.into(),
                            egui::FontId::new(40.0, family(weight)),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                };
                widths.push((weight, "0123456789".chars().map(|c| {
                    width(&c.to_string().repeat(8))
                })
                .collect::<Vec<_>>()));
            }
        });
        out.textures_delta.clear();
        for (weight, w) in widths {
            let (min, max) = w
                .iter()
                .fold((f32::MAX, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
            assert!(max - min < 0.6, "weight {weight}: {w:?}");
        }
    }
}
