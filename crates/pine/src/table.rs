//! Tables are grids of cells placed at one of the chart's nine places
//! (position.*), not at bars or prices. A variable holding one holds its id, na
//! once deleted. A script keeps its newest MAX_TABLES; one asking for more
//! than MAX_TABLE_CELLS cells stops it.

use rb_lang::tf;

use crate::builtins::given;
use crate::compile::{Compiler, Cx, truth, void_x};
use crate::decl::color;
use crate::obj::{ALIGN_CENTER, OBJ_TABLE, ObjArgs, ObjMethod, ObjMethods, obj_x};
use crate::run::{Machine, RunError, throw};

// Where a table sits on its pane.
pub const POS_TOP_LEFT: i64 = 0;
pub const POS_TOP_CENTER: i64 = 1;
pub const POS_TOP_RIGHT: i64 = 2;
pub const POS_MIDDLE_LEFT: i64 = 3;
pub const POS_MIDDLE_CENTER: i64 = 4;
pub const POS_MIDDLE_RIGHT: i64 = 5;
pub const POS_BOTTOM_LEFT: i64 = 6;
pub const POS_BOTTOM_CENTER: i64 = 7;
pub const POS_BOTTOM_RIGHT: i64 = 8;

pub const MAX_TABLES: usize = 40;
pub const MAX_TABLE_CELLS: usize = 10_000;

/// A table as it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub position: i64,
    pub cols: i64,
    pub rows: i64,
    /// packed colors, NaN for none
    pub bg: f64,
    pub frame: f64,
    pub border: f64,
    pub frame_width: f64,
    pub border_width: f64,
    /// row by row
    pub cells: Vec<TableCell>,
    pub merges: Vec<TableMerge>,
    pub overlay: bool,
}

/// One cell of a table. One never set takes no room.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableCell {
    pub set: bool,
    pub text: crate::lex::Text,
    /// percent of the pane, 0 to fit the text
    pub width: f64,
    pub height: f64,
    pub text_color: f64,
    pub bg: f64,
    pub h_align: i64,
    pub v_align: i64,
    /// as a label's size
    pub text_size: i64,
}

/// Cells merged into one, the first cell's, from column and row col0, row0 to
/// col1, row1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableMerge {
    pub col0: i64,
    pub row0: i64,
    pub col1: i64,
    pub row1: i64,
}

impl Table {
    /// The cell at col, row; None outside the table.
    pub fn cell(&self, col: i64, row: i64) -> Option<&TableCell> {
        if col < 0 || row < 0 || col >= self.cols || row >= self.rows {
            return None;
        }
        self.cells.get((row * self.cols + col) as usize)
    }
}

impl Machine {
    /// The tables the script left, the oldest first.
    pub fn tables(&self) -> Vec<Table> {
        self.obj.tables.list()
    }
}

impl Table {
    /// The cells from c0, r0 to c1, r1 that are in the table, in order; None
    /// for none.
    fn span(&self, c0: f64, r0: f64, c1: f64, r1: f64) -> Option<TableMerge> {
        if (c0 + r0).is_nan() {
            return None;
        }
        let c1 = if c1.is_nan() { c0 } else { c1 };
        let r1 = if r1.is_nan() { r0 } else { r1 };
        let g = TableMerge {
            col0: (c0.min(c1) as i64).max(0),
            row0: (r0.min(r1) as i64).max(0),
            col1: (c0.max(c1) as i64).min(self.cols - 1),
            row1: (r0.max(r1) as i64).min(self.rows - 1),
        };
        (g.col0 <= g.col1 && g.row0 <= g.row1).then_some(g)
    }

    /// The cell at the column and row a script gives, None for na or one
    /// outside the table.
    fn cell_at(&mut self, col: f64, row: f64) -> Option<&mut TableCell> {
        if (col + row).is_nan() {
            return None;
        }
        let (col, row) = (col as i64, row as i64);
        self.cell(col, row)?;
        self.cells.get_mut((row * self.cols + col) as usize)
    }
}

impl TableMerge {
    fn overlaps(&self, h: &TableMerge) -> bool {
        self.col0 <= h.col1 && h.col0 <= self.col1 && self.row0 <= h.row1 && h.row0 <= self.row1
    }
}

/// What a cell setter sets, of a number or a text.
type CellSet = fn(&mut TableCell, f64, crate::lex::Text);

fn method(
    methods: &mut ObjMethods,
    name: &'static str,
    params: Vec<&'static str>,
    build: impl Fn(&mut Compiler, &ObjArgs, bool) -> Cx + Send + Sync + 'static,
) {
    let m = ObjMethod { params, by_point: None, build: Box::new(build) };
    methods.entry(OBJ_TABLE).or_default().insert(name, m);
}

fn new_table(c: &mut Compiler, o: &ObjArgs, _: bool) -> Cx {
    let pos = o.num("position", POS_TOP_RIGHT as f64);
    let cols = o.num("columns", f64::NAN);
    let rows = o.num("rows", f64::NAN);
    let bg = o.num("bgcolor", f64::NAN);
    let frame = o.num("frame_color", f64::NAN);
    let fw = o.num("frame_width", 0.0);
    let border = o.num("border_color", f64::NAN);
    let bw = o.num("border_width", 0.0);
    let ov = given(&o.get("force_overlay")).then(|| {
        c.s.force_overlay = true;
        o.num("force_overlay", 0.0)
    });
    obj_x(OBJ_TABLE, move |m| {
        let (nc, nr) = (cols(m), rows(m));
        if !(nc >= 1.0 && nr >= 1.0 && nc * nr <= MAX_TABLE_CELLS as f64) {
            throw(RunError::new(
                m.i,
                tf!("table.new 的表格要有 1 到 %d 个格子，这里是 %v 列 %v 行", MAX_TABLE_CELLS, nc, nr),
            ));
        }
        let mut t = Table {
            position: pos(m) as i64,
            cols: nc as i64,
            rows: nr as i64,
            bg: bg(m),
            frame: frame(m),
            frame_width: fw(m),
            border: border(m),
            border_width: bw(m),
            overlay: ov.as_ref().is_some_and(|f| truth(f(m))),
            ..Table::default()
        };
        t.cells = vec![TableCell::default(); (t.cols * t.rows) as usize];
        let id = m.new_id();
        m.obj.tables.add(id, t, MAX_TABLES);
        id as f64
    })
}

/// Adds table.* to the "table" kind.
pub(crate) fn register_methods(methods: &mut ObjMethods) {
    let params = vec![
        "position", "columns", "rows", "bgcolor", "frame_color", "frame_width", "border_color", "border_width",
        "force_overlay",
    ];
    method(methods, "new", params, new_table);
    method(methods, "delete", vec!["table_id"], |_, o, _| {
        let id = o.num(o.params[0], f64::NAN);
        void_x(move |m| {
            let h = id(m);
            m.obj.tables.del(h);
        })
    });
    let params = vec![
        "table_id", "column", "row", "text", "width", "height", "text_color", "text_halign", "text_valign",
        "text_size", "bgcolor", "tooltip", "text_font_family", "text_formatting",
    ];
    method(methods, "cell", params, |_, o, _| {
        let id = o.num(o.params[0], f64::NAN);
        let col = o.num("column", f64::NAN);
        let row = o.num("row", f64::NAN);
        let text = o.text("text");
        let w = o.num("width", 0.0);
        let h = o.num("height", 0.0);
        let tc = o.num("text_color", f64::from(color("black")));
        let bg = o.num("bgcolor", f64::NAN);
        let ha = o.num("text_halign", ALIGN_CENTER as f64);
        let va = o.num("text_valign", ALIGN_CENTER as f64);
        let ts = o.num("text_size", 3.0);
        void_x(move |m| {
            let table = id(m);
            if m.obj.tables.get(table).is_none() {
                return;
            }
            let (col, row) = (col(m), row(m));
            let cell = TableCell {
                set: true,
                text: text(m),
                width: w(m),
                height: h(m),
                text_color: tc(m),
                bg: bg(m),
                h_align: ha(m) as i64,
                v_align: va(m) as i64,
                text_size: ts(m) as i64,
            };
            if let Some(c) = m.obj.tables.editable(table).and_then(|t| t.cell_at(col, row)) {
                *c = cell;
            }
        })
    });
    // The cell setters, by the parameter each takes: cell_set_text sets text.
    let cells: [(&str, &str, CellSet); 8] = [
        ("cell_set_text", "text", |c, _, s| c.text = s),
        ("cell_set_bgcolor", "bgcolor", |c, v, _| c.bg = v),
        ("cell_set_text_color", "text_color", |c, v, _| c.text_color = v),
        ("cell_set_text_size", "text_size", |c, v, _| c.text_size = v as i64),
        ("cell_set_text_halign", "text_halign", |c, v, _| c.h_align = v as i64),
        ("cell_set_text_valign", "text_valign", |c, v, _| c.v_align = v as i64),
        ("cell_set_width", "width", |c, v, _| c.width = v),
        ("cell_set_height", "height", |c, v, _| c.height = v),
    ];
    for (name, param, set) in cells {
        method(methods, name, vec!["table_id", "column", "row", param], move |_, o, _| {
            let id = o.num(o.params[0], f64::NAN);
            let col = o.num("column", f64::NAN);
            let row = o.num("row", f64::NAN);
            let v = o.num(param, f64::NAN);
            let s = o.text(param);
            void_x(move |m| {
                let table = id(m);
                if m.obj.tables.get(table).is_none() {
                    return;
                }
                let (col, row) = (col(m), row(m));
                if m.obj.tables.editable(table).and_then(|t| t.cell_at(col, row)).is_none() {
                    return;
                }
                let (v, s) = (v(m), s(m));
                if let Some(c) = m.obj.tables.editable(table).and_then(|t| t.cell_at(col, row)) {
                    if !c.set {
                        *c = TableCell {
                            set: true,
                            text_color: f64::from(color("black")),
                            bg: f64::NAN,
                            h_align: ALIGN_CENTER,
                            v_align: ALIGN_CENTER,
                            text_size: 3,
                            ..TableCell::default()
                        };
                    }
                    set(c, v, s);
                }
            })
        });
    }
    // The table's setters, likewise: set_bgcolor sets bgcolor.
    let tables: [(&str, &str, fn(&mut Table, f64)); 6] = [
        ("set_position", "position", |t, v| t.position = v as i64),
        ("set_bgcolor", "bgcolor", |t, v| t.bg = v),
        ("set_frame_color", "frame_color", |t, v| t.frame = v),
        ("set_frame_width", "frame_width", |t, v| t.frame_width = v),
        ("set_border_color", "border_color", |t, v| t.border = v),
        ("set_border_width", "border_width", |t, v| t.border_width = v),
    ];
    for (name, param, set) in tables {
        method(methods, name, vec!["table_id", param], move |_, o, _| {
            let id = o.num(o.params[0], f64::NAN);
            let v = o.num(param, f64::NAN);
            void_x(move |m| {
                let table = id(m);
                if m.obj.tables.get(table).is_none() {
                    return;
                }
                let v = v(m);
                if let Some(t) = m.obj.tables.editable(table) {
                    set(t, v);
                }
            })
        });
    }
    spanned(methods, "clear", |t, g| {
        for r in g.row0..=g.row1 {
            for c in g.col0..=g.col1 {
                let at = (r * t.cols + c) as usize;
                t.cells[at] = TableCell::default();
            }
        }
        t.merges.retain(|h| !g.overlaps(h));
    });
    spanned(methods, "merge_cells", |t, g| {
        if g.col0 == g.col1 && g.row0 == g.row1 || t.merges.iter().any(|h| g.overlaps(h)) {
            return;
        }
        t.merges.push(g);
    });
}

fn spanned(methods: &mut ObjMethods, name: &'static str, apply: fn(&mut Table, TableMerge)) {
    let params = vec!["table_id", "start_column", "start_row", "end_column", "end_row"];
    method(methods, name, params, move |_, o, _| {
        let id = o.num(o.params[0], f64::NAN);
        let c0 = o.num("start_column", f64::NAN);
        let r0 = o.num("start_row", f64::NAN);
        let c1 = o.num("end_column", f64::NAN);
        let r1 = o.num("end_row", f64::NAN);
        void_x(move |m| {
            let table = id(m);
            if m.obj.tables.get(table).is_none() {
                return;
            }
            let (c0, r0, c1, r1) = (c0(m), r0(m), c1(m), r1(m));
            if let Some(t) = m.obj.tables.editable(table)
                && let Some(g) = t.span(c0, r0, c1, r1)
            {
                apply(t, g);
            }
        })
    });
}

#[cfg(test)]
#[path = "table_tests.rs"]
pub(crate) mod table_tests;
