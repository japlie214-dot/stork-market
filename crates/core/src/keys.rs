//! keys.go: the commands the user can bind keys to, and the fixed keys, as
//! data. Owner: settings.

use std::collections::BTreeMap;

/// The keys the user bound in place of commands' defaults, by command id:
/// only those changed, "" for none. Kept as the file has them, accelerators
/// like "Alt+J"; one that does not read is as if not there.
pub type KeyBinds = BTreeMap<String, String>;

/// A command the user can bind a key to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdId {
    Search,
    NewTab,
    Alerts,
    Strategy,
    OrderBook,
    Goto,
    Notes,
    MarketMap,
    Tree,
    Screener,
    Watch,
}

/// A command's row: `id` keys it in the settings file, `name` says it (a lang
/// key), `def` is its key until the user binds another ("Cmd" is Ctrl but on
/// macOS).
#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub cmd: CmdId,
    pub id: &'static str,
    pub name: &'static str,
    pub def: &'static str,
}

pub const COMMANDS: [Command; 11] = [
    Command { cmd: CmdId::Search, id: "search", name: "搜索品种", def: "Cmd+K" },
    Command { cmd: CmdId::NewTab, id: "new-tab", name: "新建标签", def: "Cmd+T" },
    Command { cmd: CmdId::Alerts, id: "alerts", name: "价格警报", def: "Alt+A" },
    Command { cmd: CmdId::Strategy, id: "strategy", name: "策略回测", def: "Alt+B" },
    Command { cmd: CmdId::OrderBook, id: "order-book", name: "盘口深度", def: "Alt+D" },
    Command { cmd: CmdId::Goto, id: "goto", name: "转到日期", def: "Alt+G" },
    Command { cmd: CmdId::Notes, id: "notes", name: "交易笔记", def: "Alt+N" },
    Command { cmd: CmdId::MarketMap, id: "market-map", name: "市场热力图", def: "Alt+H" },
    Command { cmd: CmdId::Tree, id: "tree", name: "对象树", def: "Alt+O" },
    Command { cmd: CmdId::Screener, id: "screener", name: "技术扫描器", def: "Alt+S" },
    Command { cmd: CmdId::Watch, id: "watch", name: "加入或移出自选", def: "Alt+W" },
];

/// A key that goes with what is being done: `name` says it (a lang key),
/// `keys` are those that do it, the first the one menus show; `span` writes
/// them as a range, first to last.
#[derive(Debug, Clone, Copy)]
pub struct FixedKey {
    pub name: &'static str,
    pub keys: &'static [&'static str],
    pub span: bool,
}

const fn fixed(name: &'static str, keys: &'static [&'static str]) -> FixedKey {
    FixedKey { name, keys, span: false }
}

const fn range(name: &'static str, keys: &'static [&'static str]) -> FixedKey {
    FixedKey { name, keys, span: true }
}

/// The fixed keys by what they go with.
pub const FIXED_KEYS: [(&str, &[FixedKey]); 5] = [
    (
        "窗口",
        &[
            fixed("放大", &["Cmd+=", "Cmd+Shift+="]),
            fixed("缩小", &["Cmd+-"]),
            fixed("实际大小", &["Cmd+0"]),
            range("切换到第 1–8 个标签，9 为最后一个", &["Cmd+1", "Cmd+2", "Cmd+3", "Cmd+4", "Cmd+5", "Cmd+6", "Cmd+7", "Cmd+8", "Cmd+9"]),
        ],
    ),
    (
        "自选列表",
        &[
            fixed("下一个品种", &["Space", "Down"]),
            fixed("上一个品种", &["Shift+Space", "Up"]),
            range("输入代码打开品种搜索", &["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"]),
            range("输入数字切换周期", &["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
            fixed("将当前品种移出自选", &["Delete", "Backspace"]),
        ],
    ),
    (
        "画线",
        &[
            fixed("放下工具、取消选中", &["Escape"]),
            fixed("结束路径", &["Enter"]),
            fixed("删除画线", &["Delete", "Backspace"]),
            fixed("撤销画线", &["Cmd+Z"]),
            fixed("重做画线", &["Cmd+Y", "Cmd+Shift+Z"]),
            fixed("复制选中的画线", &["Cmd+C"]),
            fixed("粘贴画线", &["Cmd+V"]),
        ],
    ),
    ("回放", &[fixed("步进", &["Shift+Right"]), fixed("取消选择起点", &["Escape"])]),
    ("分时图", &[fixed("前一天", &["Left", "PageUp"]), fixed("后一天", &["Right", "PageDown"])]),
];

/// A key as this machine writes it: the file's "Cmd" is Ctrl but on macOS.
pub fn key_text(accelerator: &str) -> String {
    if cfg!(target_os = "macos") { accelerator.into() } else { accelerator.replace("Cmd+", "Ctrl+") }
}

impl FixedKey {
    /// Its keys, as the 快捷键 page shows them.
    pub fn text(&self) -> String {
        match self.keys {
            [first, .., last] if self.span => format!("{} – {}", key_text(first), key_text(last)),
            keys => keys.iter().map(|k| key_text(k)).collect::<Vec<_>>().join(" / "),
        }
    }
}

/// The key that runs `c` now, "" for none.
pub fn key_of<'a>(binds: &'a KeyBinds, c: &Command) -> &'a str {
    binds.get(c.id).map_or(c.def, String::as_str)
}

/// Binds `key` to `c`, keeping only what differs from the default.
pub fn bind_key(binds: &mut KeyBinds, c: &Command, key: &str) {
    if key == c.def {
        binds.remove(c.id);
    } else {
        binds.insert(c.id.into(), key.into());
    }
}

/// The name of what `key` already does other than `c`.
pub fn key_taken(binds: &KeyBinds, c: &Command, key: &str) -> Option<&'static str> {
    let command = COMMANDS.iter().find(|o| o.cmd != c.cmd && key_of(binds, o).eq_ignore_ascii_case(key));
    command.map(|o| o.name).or_else(|| {
        FIXED_KEYS.iter().flat_map(|g| g.1).find(|f| f.keys.iter().any(|k| k.eq_ignore_ascii_case(key))).map(|f| f.name)
    })
}
