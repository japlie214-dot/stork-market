//! Go's collections.go: maps and matrices, kept as arrays are, among the
//! machine's arrays, so that they roll back, are swept and are capped as arrays
//! are.
//!
//! A map's array is its keys and values in turn, [k0, v0, k1, v1, …], in the
//! order put, as Pine keeps them; a matrix's is its rows and columns, then its
//! elements row by row.

use rb_lang::tf;

use crate::array::{MAX_ARRAY, cmp_na_last, elem_in, elem_out, eq_na, stat};
use crate::builtins::{given, need, or};
use crate::compile::{CResult, COLL_MAP, COLL_MATRIX, Compiler, Cx, Ref, ScopeId, VKind, bool_f, is_na_x, num_x};
use crate::lex::err_at;
use crate::obj::OBJ_POINT;
use crate::parse::CallX;
use crate::run::Machine;

/// The place of key's pair in the map a.
fn map_at(a: &[f64], key: f64) -> Option<usize> {
    a.iter().step_by(2).position(|&k| eq_na(k, key)).map(|i| i * 2)
}

/// What a map function takes after the map.
fn map_params(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "put" => &["key", "value"],
        "get" | "contains" | "remove" => &["key"],
        "put_all" => &["id2"],
        "size" | "keys" | "values" | "clear" | "copy" => &[],
        _ => return None,
    })
}

/// What a matrix function takes after the matrix, and how many of them a call
/// must give.
fn mat_params(name: &str) -> Option<(&'static [&'static str], usize)> {
    Some(match name {
        "get" => (&["row", "column"], 2),
        "set" => (&["row", "column", "value"], 3),
        "rows" | "columns" | "elements_count" | "is_square" => (&[], 0),
        "row" => (&["row"], 1),
        "col" => (&["column"], 1),
        "add_row" => (&["row", "array_id"], 0),
        "add_col" => (&["column", "array_id"], 0),
        "remove_row" => (&["row"], 0),
        "remove_col" => (&["column"], 0),
        "fill" => (&["value", "from_row", "to_row", "from_column", "to_column"], 1),
        "copy" | "reverse" | "transpose" => (&[], 0),
        "submatrix" => (&["from_row", "to_row", "from_column", "to_column"], 0),
        "reshape" => (&["rows", "columns"], 2),
        "swap_rows" => (&["row1", "row2"], 2),
        "swap_columns" => (&["column1", "column2"], 2),
        "concat" | "sum" | "diff" | "mult" => (&["id2"], 1),
        "avg" | "min" | "max" | "median" | "det" | "inv" | "trace" => (&[], 0),
        "sort" => (&["column", "order"], 0),
        _ => return None,
    })
}

/// The matrix functions of numbers only.
fn mat_numeric(name: &str) -> bool {
    matches!(name, "sum" | "diff" | "mult" | "avg" | "min" | "max" | "median" | "det" | "inv" | "trace" | "sort")
}

/// A matrix's size.
#[derive(Clone, Copy)]
struct Dims {
    rows: usize,
    cols: usize,
}

impl Machine {
    /// Puts v at k in the map id, and gives the value it replaced.
    fn map_put(&mut self, id: f64, k: f64, v: f64) -> f64 {
        let a = self.array(id);
        let n = a.len();
        if let Some(i) = map_at(a, k) {
            let old = a[i + 1];
            self.arrs.changing(id as i64, Some(i + 1), false);
            self.array_mut(id)[i + 1] = v;
            return old;
        }
        self.arrs.changing(id as i64, None, false);
        self.check_size(n + 2);
        self.array_mut(id).extend([k, v]);
        f64::NAN
    }

    fn dims(&self, id: f64) -> Dims {
        let s = self.array(id);
        Dims { rows: s[0] as usize, cols: s[1] as usize }
    }

    /// The elements of the matrix id, row by row.
    fn data(&self, id: f64) -> Vec<f64> {
        self.array(id)[2..].to_vec()
    }

    /// Keeps a new matrix of rows and cols, its elements data.
    fn new_matrix(&mut self, rows: usize, cols: usize, data: &[f64]) -> f64 {
        let mut v = Vec::with_capacity(data.len() + 2);
        v.extend([rows as f64, cols as f64]);
        v.extend_from_slice(data);
        self.new_array(v, false)
    }

    /// Keeps rows, cols and data as the matrix id now is, after a bulk change.
    fn set_matrix(&mut self, id: f64, rows: usize, cols: usize, data: &[f64]) {
        self.arrs.changing(id as i64, None, true);
        self.check_size(data.len() + 2);
        let a = self.array_mut(id);
        a.clear();
        a.extend([rows as f64, cols as f64]);
        a.extend_from_slice(data);
    }

    /// The array id as a row or a column of n elements to add: of na when id is
    /// na; any length when the matrix is empty.
    fn line_of(&self, id: f64, n: usize, empty: bool) -> Vec<f64> {
        if id.is_nan() {
            return vec![f64::NAN; n];
        }
        let a = self.array(id).to_vec();
        if !empty && a.len() != n {
            self.run_err(tf!("要加进 matrix 的数组有 %d 个元素，应该是 %d 个", a.len(), n));
        }
        a
    }

    fn square(&self, d: Dims, func: &str) {
        if d.rows != d.cols {
            self.run_err(tf!("%s 要方阵，这个是 %d×%d", func, d.rows, d.cols));
        }
    }

    /// The rows or columns from v[i] up to v[i+1], all of n when not given.
    fn span(&self, v: &[f64], i: usize, n: usize) -> (usize, usize) {
        let (mut from, mut to) = (0, n);
        if !v[i].is_nan() {
            from = self.index(v[i], n, n + 1);
        }
        if !v[i + 1].is_nan() {
            to = self.index(v[i + 1], n, n + 1);
        }
        if to < from {
            self.run_err(tf!("matrix 的范围 %v 到 %v 不对", v[i], v[i + 1]));
        }
        (from, to)
    }

    /// What the matrix function name does to the matrix id with its other
    /// arguments v; other is what its id2 refers to.
    fn mat_run(&mut self, name: &str, other: &Ref, id: f64, v: &[f64]) -> f64 {
        let d = self.dims(id);
        let Dims { rows, cols } = d;
        match name {
            "get" => {
                let i = self.index(v[0], rows, rows) * cols + self.index(v[1], cols, cols);
                self.array(id)[2 + i]
            }
            "set" => {
                let i = self.index(v[0], rows, rows) * cols + self.index(v[1], cols, cols);
                self.arrs.changing(id as i64, Some(2 + i), false);
                self.array_mut(id)[2 + i] = v[2];
                f64::NAN
            }
            "rows" => rows as f64,
            "columns" => cols as f64,
            "elements_count" => (self.array(id).len() - 2) as f64,
            "is_square" => bool_f(rows == cols),
            "row" | "remove_row" => {
                let r = if !v[0].is_nan() || name == "row" {
                    self.index(v[0], rows, rows)
                } else {
                    self.index(rows as f64 - 1.0, rows, rows)
                };
                let got = self.array(id)[2 + r * cols..2 + (r + 1) * cols].to_vec();
                if name == "remove_row" {
                    let mut data = self.data(id);
                    data.drain(r * cols..(r + 1) * cols);
                    self.set_matrix(id, rows - 1, if rows == 1 { 0 } else { cols }, &data);
                }
                self.new_array(got, false)
            }
            "col" | "remove_col" => {
                let c = if !v[0].is_nan() || name == "col" {
                    self.index(v[0], cols, cols)
                } else {
                    self.index(cols as f64 - 1.0, cols, cols)
                };
                let data = self.data(id);
                let got: Vec<f64> = (0..rows).map(|r| data[r * cols + c]).collect();
                if name == "remove_col" {
                    let kept: Vec<f64> =
                        data.iter().enumerate().filter(|(i, _)| i % cols != c).map(|(_, &x)| x).collect();
                    self.set_matrix(id, if cols == 1 { 0 } else { rows }, cols - 1, &kept);
                }
                self.new_array(got, false)
            }
            "add_row" => {
                let r = if v[0].is_nan() { rows } else { self.index(v[0], rows, rows + 1) };
                let add = self.line_of(v[1], cols, rows == 0);
                let cols = if rows == 0 { add.len() } else { cols };
                let mut data = self.data(id);
                data.splice(r * cols..r * cols, add);
                self.set_matrix(id, rows + 1, cols, &data);
                f64::NAN
            }
            "add_col" => {
                let c = if v[0].is_nan() { cols } else { self.index(v[0], cols, cols + 1) };
                let add = self.line_of(v[1], rows, cols == 0);
                let rows = if cols == 0 { add.len() } else { rows };
                self.check_size(rows * (cols + 1) + 2);
                let old = self.data(id);
                let mut data = Vec::with_capacity(old.len() + rows);
                for (r, &x) in add.iter().enumerate().take(rows) {
                    if cols > 0 {
                        data.extend_from_slice(&old[r * cols..r * cols + c]);
                    }
                    data.push(x);
                    if cols > 0 {
                        data.extend_from_slice(&old[r * cols + c..(r + 1) * cols]);
                    }
                }
                self.set_matrix(id, rows, cols + 1, &data);
                f64::NAN
            }
            "fill" => {
                let (r0, r1) = self.span(v, 1, rows);
                let (c0, c1) = self.span(v, 3, cols);
                self.arrs.changing(id as i64, None, true);
                let a = self.array_mut(id);
                for r in r0..r1 {
                    a[2 + r * cols + c0..2 + r * cols + c1].fill(v[0]);
                }
                f64::NAN
            }
            "copy" => {
                let data = self.data(id);
                self.new_matrix(rows, cols, &data)
            }
            "submatrix" => {
                let (r0, r1) = self.span(v, 0, rows);
                let (c0, c1) = self.span(v, 2, cols);
                let a = self.array(id);
                let mut data = Vec::new();
                for r in r0..r1 {
                    data.extend_from_slice(&a[2 + r * cols + c0..2 + r * cols + c1]);
                }
                self.new_matrix(r1 - r0, c1 - c0, &data)
            }
            "reshape" => {
                let data = self.data(id);
                if v[0] * v[1] != data.len() as f64 {
                    self.run_err(tf!("matrix 有 %d 个元素，排不成 %v×%v", data.len(), v[0], v[1]));
                }
                self.set_matrix(id, v[0] as usize, v[1] as usize, &data);
                f64::NAN
            }
            "reverse" => {
                self.arrs.changing(id as i64, None, true);
                self.array_mut(id)[2..].reverse();
                f64::NAN
            }
            "transpose" => {
                let a = self.data(id);
                let mut data = vec![0.0; a.len()];
                for r in 0..rows {
                    for c in 0..cols {
                        data[c * rows + r] = a[r * cols + c];
                    }
                }
                self.new_matrix(cols, rows, &data)
            }
            "swap_rows" => {
                let (r1, r2) = (self.index(v[0], rows, rows), self.index(v[1], rows, rows));
                self.arrs.changing(id as i64, None, true);
                let a = self.array_mut(id);
                for c in 0..cols {
                    a.swap(2 + r1 * cols + c, 2 + r2 * cols + c);
                }
                f64::NAN
            }
            "swap_columns" => {
                let (c1, c2) = (self.index(v[0], cols, cols), self.index(v[1], cols, cols));
                self.arrs.changing(id as i64, None, true);
                let a = self.array_mut(id);
                for r in 0..rows {
                    a.swap(2 + r * cols + c1, 2 + r * cols + c2);
                }
                f64::NAN
            }
            "concat" => {
                // id2's rows below id's, in id
                let b = self.dims(v[0]);
                if cols != b.cols && rows > 0 {
                    self.run_err(tf!("两个 matrix 的列数不一样：%d 和 %d", cols, b.cols));
                }
                let mut data = self.data(id);
                data.extend(self.data(v[0]));
                self.set_matrix(id, rows + b.rows, b.cols, &data);
                id
            }
            "sum" | "diff" | "mult" if !(name == "mult" && other.arr) => {
                // a new matrix of its size, of its elements and id2's (a
                // matrix's of the same size, or a number for every one)
                let mut data = self.data(id);
                let b = other.arr.then(|| {
                    let b = self.dims(v[0]);
                    if b.rows != rows || b.cols != cols {
                        self.run_err(tf!("两个 matrix 的大小不一样：%d×%d 和 %d×%d", rows, cols, b.rows, b.cols));
                    }
                    self.data(v[0])
                });
                for (i, x) in data.iter_mut().enumerate() {
                    let y = b.as_ref().map_or(v[0], |b| b[i]);
                    match name {
                        "sum" => *x += y,
                        "diff" => *x -= y,
                        _ => *x *= y,
                    }
                }
                self.new_matrix(rows, cols, &data)
            }
            "mult" => {
                let a = self.data(id);
                let column = other.coll.is_empty();
                let (b, b_rows, b_cols) = if column {
                    let b = self.array(v[0]).to_vec();
                    let n = b.len();
                    (b, n, 1)
                } else {
                    let d = self.dims(v[0]);
                    (self.data(v[0]), d.rows, d.cols)
                };
                if cols != b_rows {
                    self.run_err(tf!("matrix.mult：左边的列数 %d 要等于右边的行数 %d", cols, b_rows));
                }
                self.check_size(rows * b_cols + 2);
                let mut data = vec![0.0; rows * b_cols];
                for r in 0..rows {
                    for c in 0..b_cols {
                        data[r * b_cols + c] = (0..cols).fold(0.0, |t, k| t + a[r * cols + k] * b[k * b_cols + c]);
                    }
                }
                if column { self.new_array(data, false) } else { self.new_matrix(rows, b_cols, &data) }
            }
            "avg" | "min" | "max" | "median" => stat(name, &self.array(id)[2..], 0.0),
            "trace" => {
                self.square(d, "matrix.trace");
                let a = self.array(id);
                (0..rows).fold(0.0, |t, i| t + a[2 + i * cols + i])
            }
            "det" => {
                self.square(d, "matrix.det");
                invert(&self.data(id), rows).1
            }
            "inv" => {
                self.square(d, "matrix.inv");
                let (mut inv, det) = invert(&self.data(id), rows);
                if det == 0.0 || det.is_nan() {
                    inv.fill(f64::NAN);
                }
                self.new_matrix(rows, cols, &inv)
            }
            "sort" => {
                // the rows, by the elements of column
                let c = if v[0].is_nan() { 0 } else { self.index(v[0], cols, cols) };
                let desc = v[1] < 0.0;
                let data = self.data(id);
                let mut lines: Vec<&[f64]> = data.chunks(cols.max(1)).collect();
                lines.sort_by(|x, y| {
                    let at = |r: &[f64]| r.get(c).copied().unwrap_or(f64::NAN);
                    cmp_na_last(at(x), at(y), desc)
                });
                let data = lines.concat();
                self.set_matrix(id, rows, cols, &data);
                f64::NAN
            }
            _ => unreachable!("matrix.{name}"),
        }
    }
}

/// The inverse of the n×n matrix a and its determinant, by Gauss–Jordan
/// elimination with partial pivoting.
fn invert(a: &[f64], n: usize) -> (Vec<f64>, f64) {
    let mut w = a.to_vec();
    let mut inv = vec![0.0; n * n];
    for i in 0..n {
        inv[i * n + i] = 1.0;
    }
    let mut det = 1.0;
    for c in 0..n {
        let mut p = c;
        for r in c + 1..n {
            if w[r * n + c].abs() > w[p * n + c].abs() {
                p = r;
            }
        }
        if w[p * n + c] == 0.0 {
            return (inv, 0.0);
        }
        if p != c {
            for k in 0..n {
                w.swap(p * n + k, c * n + k);
                inv.swap(p * n + k, c * n + k);
            }
            det = -det;
        }
        let d = w[c * n + c];
        det *= d;
        for k in 0..n {
            w[c * n + k] /= d;
            inv[c * n + k] /= d;
        }
        for r in 0..n {
            if r == c {
                continue;
            }
            let f = w[r * n + c];
            for k in 0..n {
                w[r * n + k] -= f * w[c * n + k];
                inv[r * n + k] -= f * inv[c * n + k];
            }
        }
    }
    (inv, det)
}

fn void(mut v: Cx) -> Cx {
    v.k = VKind::Void;
    v
}

impl Compiler {
    /// map.name(…), or recv.name(…) for a map recv; map.new<string,float>()
    /// comes as name new<string,float>.
    pub(crate) fn map_call(&mut self, name: &str, recv: Option<Cx>, x: &CallX, sc: ScopeId) -> CResult {
        self.s.arrays = true;
        let func = format!("map.{name}");
        if recv.is_none()
            && let Some(types) = name.strip_prefix("new")
            && (types.is_empty() || types.starts_with('<'))
        {
            if types.is_empty() {
                return Err(err_at(&x.t, rb_lang::t("map.new 要写明键和值的类型，如 map.new<string, float>()")));
            }
            let (r, _) = self.type_ref(&format!("map{types}"), &x.t)?;
            self.args(x, &[], sc)?;
            let refs = &*r.elem == OBJ_POINT || self.types.contains_key(&r.elem);
            let mut out = num_x(move |m| m.new_array(Vec::new(), refs));
            out.r = r;
            return Ok(out);
        }
        let unknown = || err_at(&x.t, tf!("OpenBar 不认识函数 %s", func));
        let Some(params) = map_params(name) else { return Err(unknown()) };
        let mut all = params.to_vec();
        if recv.is_none() {
            all.insert(0, "id");
        }
        let mut a = self.args(x, &all, sc)?;
        if let Some(recv) = recv {
            a.insert(0, recv);
        }
        let mut rest = a.split_off(1);
        let id = a.remove(0);
        if !given(&id) || (!id.r.arr || id.r.coll != COLL_MAP) && !is_na_x(&id) {
            return Err(err_at(&x.t, tf!("%s 的第一个参数要是 map", func)));
        }
        for (i, &p) in params.iter().enumerate() {
            let v = std::mem::take(&mut rest[i]);
            rest[i] = match p {
                "key" => elem_in(&id.r.key, v, &func)?,
                "value" => elem_in(&id.r.elem, v, &func)?,
                _ => {
                    if given(&v) && (!v.r.arr || v.r.coll != COLL_MAP) {
                        return Err(err_at(&v.tok, tf!("%s 的参数 %s 不对", func, p)));
                    }
                    v
                }
            };
        }
        need(x, &rest, params, params)?;
        let key = rest.first().filter(|_| !rest.is_empty()).map(Cx::num);
        let val = (rest.len() > 1 || name == "put_all").then(|| rest[rest.len() - 1].num());
        let h = id.num();
        let value = Ref { elem: id.r.elem.clone(), ..Ref::default() };
        let key = key.unwrap_or_else(|| crate::compile::na_x().num());
        let val = val.unwrap_or_else(|| crate::compile::na_x().num());
        Ok(match name {
            "size" => num_x(move |m| {
                let id = h(m);
                (m.array(id).len() / 2) as f64
            }),
            "contains" => num_x(move |m| {
                let id = h(m);
                let k = key(m);
                bool_f(map_at(m.array(id), k).is_some())
            }),
            "get" => elem_out(&value, move |m| {
                let id = h(m);
                let k = key(m);
                let a = m.array(id);
                map_at(a, k).map_or(f64::NAN, |i| a[i + 1])
            }),
            // the value it replaced, na for none
            "put" => elem_out(&value, move |m| {
                let id = h(m);
                let (k, v) = (key(m), val(m));
                m.map_put(id, k, v)
            }),
            // the value it held, na for none
            "remove" => elem_out(&value, move |m| {
                let id = h(m);
                let k = key(m);
                let Some(i) = map_at(m.array(id), k) else { return f64::NAN };
                m.arrs.changing(id as i64, None, true);
                let a = m.array_mut(id);
                let old = a[i + 1];
                a.drain(i..i + 2);
                old
            }),
            "clear" => void(num_x(move |m| {
                let id = h(m);
                m.array(id);
                m.arrs.changing(id as i64, None, true);
                m.array_mut(id).clear();
                f64::NAN
            })),
            "put_all" => void(num_x(move |m| {
                let id = h(m);
                let from = val(m);
                let from = m.array(from).to_vec();
                for pair in from.chunks_exact(2) {
                    m.map_put(id, pair[0], pair[1]);
                }
                f64::NAN
            })),
            "copy" => {
                let mut out = num_x(move |m| {
                    let id = h(m);
                    let a = m.array(id).to_vec();
                    let refs = m.arrs.refs.contains(&(id as i64));
                    m.new_array(a, refs)
                });
                out.r = id.r.clone();
                out
            }
            // keys and values: arrays of them, in the order put.
            _ => {
                let (at, elem) = if name == "values" { (1, id.r.elem.clone()) } else { (0, id.r.key.clone()) };
                let refs = &*elem == OBJ_POINT || self.types.contains_key(&elem);
                let mut out = num_x(move |m| {
                    let id = h(m);
                    let v = m.array(id).iter().skip(at).step_by(2).copied().collect();
                    m.new_array(v, refs)
                });
                out.r = Ref::array(elem);
                out
            }
        })
    }

    /// matrix.name(…), or recv.name(…) for a matrix recv; matrix.new<float>(…)
    /// comes as name new<float>.
    pub(crate) fn matrix_call(&mut self, name: &str, recv: Option<Cx>, x: &CallX, sc: ScopeId) -> CResult {
        self.s.arrays = true;
        let func = format!("matrix.{name}");
        if recv.is_none()
            && let Some(typ) = name.strip_prefix("new")
            && (typ.is_empty() || typ.starts_with('<'))
        {
            let elem = typ.strip_prefix('<').unwrap_or(typ);
            let elem = elem.strip_suffix('>').unwrap_or(elem);
            let elem = if elem.is_empty() { "float" } else { elem };
            let (r, _) = self.type_ref(&format!("matrix<{elem}>"), &x.t)?;
            let mut a = self.args(x, &["rows", "columns", "initial_value"], sc)?;
            a[2] = elem_in(&r.elem, std::mem::take(&mut a[2]), &func)?;
            for (i, p) in ["rows", "columns"].into_iter().enumerate() {
                if given(&a[i]) && a[i].k != VKind::Float {
                    return Err(err_at(&a[i].tok, tf!("%s 的参数 %s 要是数值", func, p)));
                }
            }
            let (rows, cols, init) = (or(&a[0], 0.0).num(), or(&a[1], 0.0).num(), or(&a[2], f64::NAN).num());
            let mut out = num_x(move |m| {
                let (r, c, v) = (rows(m), cols(m), init(m));
                if r.is_nan() || c.is_nan() || r < 0.0 || c < 0.0 || r * c > (MAX_ARRAY - 2) as f64 {
                    m.run_err(tf!("matrix 的大小 %v×%v 不对", r, c));
                }
                let (r, c) = (r as usize, c as usize);
                m.new_matrix(r, c, &vec![v; r * c])
            });
            out.r = r;
            return Ok(out);
        }
        let Some((params, required)) = mat_params(name) else {
            return Err(err_at(&x.t, tf!("OpenBar 不认识函数 %s", func)));
        };
        let mut all = params.to_vec();
        if recv.is_none() {
            all.insert(0, "id");
        }
        let mut a = self.args(x, &all, sc)?;
        if let Some(recv) = recv {
            a.insert(0, recv);
        }
        let mut rest = a.split_off(1);
        let id = a.remove(0);
        if !given(&id) || (!id.r.arr || id.r.coll != COLL_MATRIX) && !is_na_x(&id) {
            return Err(err_at(&x.t, tf!("%s 的第一个参数要是 matrix", func)));
        }
        if mat_numeric(name) && &*id.r.elem == "string" {
            return Err(err_at(&x.t, tf!("%s 只算数值的 matrix", func)));
        }
        let mut other = Ref::default(); // what id2 or array_id is
        for (i, &p) in params.iter().enumerate() {
            let v = &rest[i];
            let wrong = || err_at(&v.tok, tf!("%s 的参数 %s 不对", func, p));
            match p {
                "value" => rest[i] = elem_in(&id.r.elem, v.clone(), &func)?,
                "array_id" => {
                    if given(v) && !is_na_x(v) && (!v.r.arr || !v.r.coll.is_empty()) {
                        return Err(err_at(&v.tok, tf!("%s 的参数 %s 要是数组", func, p)));
                    }
                }
                // a matrix; a number too to add, take or multiply; an array
                // too to multiply
                "id2" => {
                    other = v.r.clone();
                    let fits = v.r.arr && v.r.coll == COLL_MATRIX
                        || name != "concat" && !v.r.arr && v.k == VKind::Float
                        || name == "mult" && v.r.arr && v.r.coll.is_empty();
                    if !fits {
                        return Err(wrong());
                    }
                }
                _ => {
                    if given(v) && v.k != VKind::Float {
                        return Err(err_at(&v.tok, tf!("%s 的参数 %s 要是数值", func, p)));
                    }
                }
            }
        }
        need(x, &rest, params, &params[..required])?;
        let args: Vec<_> = rest.iter().map(|e| given(e).then(|| e.num())).collect();
        let h = id.num();
        let op: String = name.into();
        let column = other.arr && other.coll.is_empty();
        let f = move |m: &mut Machine| {
            let v: Vec<f64> = args.iter().map(|f| f.as_ref().map_or(f64::NAN, |f| f(m))).collect();
            let id = h(m);
            m.mat_run(&op, &other, id, &v)
        };
        Ok(match name {
            "set" | "add_row" | "add_col" | "fill" | "reverse" | "reshape" | "swap_rows" | "swap_columns" | "sort" => {
                void(num_x(f))
            }
            "get" => elem_out(&id.r, f),
            _ => {
                let mut out = num_x(f);
                match name {
                    "row" | "col" | "remove_row" | "remove_col" => out.r = Ref::array(id.r.elem.clone()),
                    "copy" | "submatrix" | "transpose" | "concat" | "sum" | "diff" | "inv" => out.r = id.r.clone(),
                    // a matrix times a column: an array
                    "mult" => out.r = if column { Ref::array(id.r.elem.clone()) } else { id.r.clone() },
                    _ => {}
                }
                out
            }
        })
    }
}

#[cfg(test)]
#[path = "collections_tests.rs"]
pub(crate) mod collections_tests;
