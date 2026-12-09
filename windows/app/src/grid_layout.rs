//! Best-fit placement for the live grid's tiles (the Android app's `GridLayout`, ported). Each tile keeps its own
//! picture shape (width / height): tiles go in rows (or columns) sized so each row fills its width exactly, PTZ
//! cameras get their own block (beside or above the fixed ones, maybe with a few fixed ones next to them), and plain
//! even grids are tried too. Of every arrangement, the one showing the most picture wins, less for fixed tiles of
//! uneven size, a PTZ tile smaller than the fixed ones, or fixed ones dwarfed by it.

use egui::{Pos2, Rect, Vec2};

enum Node {
    Leaf(usize, f64),
    /// Kids side by side (all the same height), or stacked (all the same width).
    Stack(bool, Vec<Node>),
}

impl Node {
    fn aspect(&self) -> f64 {
        match self {
            Node::Leaf(_, a) => *a,
            Node::Stack(true, k) => k.iter().map(Node::aspect).sum(),
            Node::Stack(false, k) => 1.0 / k.iter().map(|n| 1.0 / n.aspect()).sum::<f64>(),
        }
    }

    fn copy(&self) -> Node {
        match self {
            Node::Leaf(i, a) => Node::Leaf(*i, *a),
            Node::Stack(x, k) => Node::Stack(*x, k.iter().map(Node::copy).collect()),
        }
    }
}

/// Cells for tiles of `aspects[i]` in `area`, `gap` apart, centred. `ptz[i]`: a PTZ camera (kept with the other PTZ
/// ones). Order within each kind follows the input.
pub fn arrange(aspects: &[f32], ptz: &[bool], area: Rect, gap: f32) -> Vec<Rect> { arrange_keeping(aspects, ptz, area, gap, None).0 }

/// How much better another arrangement must be before the one in use is dropped (while the area changes, e.g. a
/// window being resized, near-equal arrangements would otherwise take turns and the tiles jump back and forth).
const KEEP: f64 = 0.9;

/// [`arrange`], also returning which arrangement won; `prev` (an earlier answer for the same tiles) is kept unless
/// another is clearly better here.
pub fn arrange_keeping(aspects: &[f32], ptz: &[bool], area: Rect, gap: f32, prev: Option<usize>) -> (Vec<Rect>, usize) {
    let n = aspects.len();
    if n == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return (Vec::new(), 0);
    }
    let shapes: Vec<f64> = aspects.iter().map(|a| (*a as f64).clamp(0.2, 5.0)).collect();
    let is_ptz: Vec<bool> = (0..n).map(|i| ptz.get(i).copied().unwrap_or(false)).collect();
    let fixed: Vec<Node> = (0..n).filter(|&i| !is_ptz[i]).map(|i| Node::Leaf(i, shapes[i])).collect();
    let moving: Vec<Node> = (0..n).filter(|&i| is_ptz[i]).map(|i| Node::Leaf(i, shapes[i])).collect();
    let mut tries: Vec<Node> = Vec::new();
    if moving.is_empty() || fixed.is_empty() {
        let all: Vec<Node> = moving.iter().chain(fixed.iter()).map(Node::copy).collect();
        tries.extend(splits(&all));
    } else {
        // With both kinds, the PTZ cameras always get their own block (never squeezed into a row of fixed ones).
        let mine = splits(&moving);
        for f in splits(&fixed) {
            for m in &mine {
                tries.push(Node::Stack(true, vec![m.copy(), f.copy()]));
                tries.push(Node::Stack(false, vec![m.copy(), f.copy()]));
            }
        }
        // The PTZ block with a few fixed cameras beside it (filling its row or column), the rest after.
        for k in 1..fixed.len() {
            let tail = splits(&fixed[k..]);
            for h in splits(&fixed[..k]) {
                for m in &mine {
                    for t in &tail {
                        tries.push(Node::Stack(false, vec![Node::Stack(true, vec![m.copy(), h.copy()]), t.copy()]));
                        tries.push(Node::Stack(true, vec![Node::Stack(false, vec![m.copy(), h.copy()]), t.copy()]));
                    }
                }
            }
        }
    }
    let order: Vec<usize> = (0..n).filter(|&i| is_ptz[i]).chain((0..n).filter(|&i| !is_ptz[i])).collect();
    let mut best: Option<(f64, Vec<Rect>, usize)> = None;
    let mut kept: Option<(f64, Vec<Rect>)> = None;
    let mut k = 0;
    let mut consider = |cells: Vec<Rect>| {
        let s = score(&cells, &shapes, &is_ptz);
        if prev == Some(k) {
            kept = Some((s, cells.clone()));
        }
        if best.as_ref().is_none_or(|(b, _, _)| s > *b) {
            best = Some((s, cells, k));
        }
        k += 1;
    };
    for t in &tries {
        consider(place(t, n, area, gap));
    }
    for cells in uniform(&order, n, area, gap) {
        consider(cells);
    }
    let Some((bs, bc, bi)) = best else { return (Vec::new(), 0) };
    match (kept, prev) {
        (Some((ks, kc)), Some(p)) if ks >= bs * KEEP => (kc, p),
        _ => (bc, bi),
    }
}

/// Every way of splitting `xs` (in order) into rows, and into columns.
fn splits(xs: &[Node]) -> Vec<Node> {
    if xs.len() == 1 {
        return vec![xs[0].copy()];
    }
    let mut out = Vec::new();
    for mask in 0u32..(1 << (xs.len() - 1)) {
        let mut groups: Vec<Vec<&Node>> = vec![vec![&xs[0]]];
        for (k, x) in xs.iter().enumerate().skip(1) {
            if mask & (1 << (k - 1)) != 0 {
                groups.push(Vec::new());
            }
            groups.last_mut().unwrap().push(x);
        }
        let one = |g: Vec<Node>, across: bool| if g.len() == 1 { g.into_iter().next().unwrap() } else { Node::Stack(across, g) };
        // Rows (each group across, the groups stacked), then columns.
        out.push(one(groups.iter().map(|g| one(g.iter().map(|n| n.copy()).collect(), true)).collect(), false));
        out.push(one(groups.iter().map(|g| one(g.iter().map(|n| n.copy()).collect(), false)).collect(), true));
    }
    out
}

fn place(root: &Node, n: usize, area: Rect, gap: f32) -> Vec<Rect> {
    let a = root.aspect();
    let (w, h) = if a > (area.width() / area.height()) as f64 { (area.width() as f64, area.width() as f64 / a) } else { (area.height() as f64 * a, area.height() as f64) };
    let mut cells = vec![Rect::NOTHING; n];
    fn go(node: &Node, x: f64, y: f64, w: f64, h: f64, gap: f32, cells: &mut [Rect]) {
        match node {
            Node::Leaf(i, _) => {
                let g = gap as f64 / 2.0;
                cells[*i] = Rect::from_min_size(Pos2::new((x + g) as f32, (y + g) as f32), Vec2::new(((w - 2.0 * g) as f32).max(1.0), ((h - 2.0 * g) as f32).max(1.0)));
            }
            Node::Stack(true, kids) => {
                let sum: f64 = kids.iter().map(Node::aspect).sum();
                let mut cx = x;
                for k in kids {
                    let kw = w * k.aspect() / sum;
                    go(k, cx, y, kw, h, gap, cells);
                    cx += kw;
                }
            }
            Node::Stack(false, kids) => {
                let inv: f64 = kids.iter().map(|k| 1.0 / k.aspect()).sum();
                let mut cy = y;
                for k in kids {
                    let kh = h * (1.0 / k.aspect()) / inv;
                    go(k, x, cy, w, kh, gap, cells);
                    cy += kh;
                }
            }
        }
    }
    go(root, area.left() as f64 + (area.width() as f64 - w) / 2.0, area.top() as f64 + (area.height() as f64 - h) / 2.0, w, h, gap, &mut cells);
    cells
}

/// Plain grids (c columns, equal cells, PTZ cameras first), each picture fitted inside its cell.
fn uniform(order: &[usize], n: usize, area: Rect, gap: f32) -> Vec<Vec<Rect>> {
    (1..=n)
        .map(|cols| {
            let rows = n.div_ceil(cols);
            let (cw, ch) = (area.width() / cols as f32, area.height() / rows as f32);
            let mut cells = vec![Rect::NOTHING; n];
            for (k, &i) in order.iter().enumerate() {
                let r = k / cols;
                // A short last row is centred.
                let in_row = if r == rows - 1 { n - r * cols } else { cols };
                let x0 = area.left() + (area.width() - in_row as f32 * cw) / 2.0;
                cells[i] = Rect::from_min_size(Pos2::new(x0 + (k % cols) as f32 * cw + gap / 2.0, area.top() + r as f32 * ch + gap / 2.0), Vec2::new(cw - gap, ch - gap));
            }
            cells
        })
        .collect()
}

fn score(cells: &[Rect], shapes: &[f64], ptz: &[bool]) -> f64 {
    let areas: Vec<f64> = cells
        .iter()
        .zip(shapes)
        .map(|(c, &a)| {
            let (w, h) = (c.width() as f64, c.height() as f64);
            if w / h > a { h * h * a } else { w * w / a }
        })
        .collect();
    let pick = |want: bool| -> Vec<f64> { areas.iter().zip(ptz).filter(|(_, p)| **p == want).map(|(a, _)| *a).collect() };
    let (fixed, moving) = (pick(false), pick(true));
    let min = |v: &[f64]| v.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max);
    let even = if fixed.len() > 1 { min(&fixed) / max(&fixed) } else { 1.0 };
    let both = !moving.is_empty() && !fixed.is_empty();
    let avg = if fixed.is_empty() { 1.0 } else { fixed.iter().sum::<f64>() / fixed.len() as f64 };
    let ptz_ok = if both { (min(&moving) / avg).min(1.0) } else { 1.0 };
    // The PTZ camera may be up to about three times a fixed one.
    let not_dwarfed = if both { (3.0 * min(&fixed) / max(&moving)).min(1.0) } else { 1.0 };
    areas.iter().sum::<f64>() * even.powf(0.15) * ptz_ok.powf(0.6) * not_dwarfed.powf(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(cells: &[Rect], area: Rect) {
        for c in cells {
            assert!(area.expand(0.01).contains_rect(*c), "inside: {c:?}");
        }
        for i in 0..cells.len() {
            for j in i + 1..cells.len() {
                assert!(!cells[i].shrink(0.01).intersects(cells[j].shrink(0.01)), "overlap {:?} {:?}", cells[i], cells[j]);
            }
        }
    }

    #[test]
    fn keeps_the_arrangement_while_resizing() {
        let a = [16.0 / 9.0; 3];
        let p = [false; 3];
        let mut prev = None;
        let mut changes = 0;
        // Widening a window step by step: the layout may change once (or so), not back and forth.
        for w in (600..2400).step_by(7) {
            let (cells, i) = arrange_keeping(&a, &p, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, 900.0)), 6.0, prev);
            check(&cells, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, 900.0)));
            if prev.is_some_and(|x| x != i) {
                changes += 1;
            }
            prev = Some(i);
        }
        assert!(changes <= 3, "{changes} changes");
    }

    #[test]
    fn layouts_fit_without_overlap() {
        let s4 = 1280.0 / 1440.0;
        let wide = 16.0 / 9.0;
        for area in [Rect::from_min_size(Pos2::ZERO, Vec2::new(1080.0, 2100.0)), Rect::from_min_size(Pos2::new(10.0, 60.0), Vec2::new(2400.0, 1000.0))] {
            for n in 1..=8 {
                let aspects: Vec<f32> = (0..n).map(|i| if i == 0 { s4 } else { wide }).collect();
                let ptz: Vec<bool> = (0..n).map(|i| i == 0).collect();
                let cells = arrange(&aspects, &ptz, area, 6.0);
                assert_eq!(cells.len(), n);
                check(&cells, area);
            }
        }
    }
}
