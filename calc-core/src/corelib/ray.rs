//! `plisp.ray`, a native namespace: a first-person grid raycaster that returns a draw list
//! (DDT1, Deep dive trial; CADR proposed). One call, `(plisp.ray/cast cam cave opts)`, casts one
//! ray per screen column through a grid of cells, as Wolfenstein 3D did, and gives back plain
//! draw commands (`[:dither x y w h light]` and `[:fill ...]`), so the renderer and the draw list
//! contract do not change. The interpreter cannot do this inside a frame's 10,000 eval steps:
//! 128 rays of about 20 grid steps each is some 50,000 steps of plisp, but well under a
//! millisecond of Rust on the RP2350.
//!
//! **Light, not ink.** Every level is a *light*: 0 draws nothing, 1 to 15 is a dither of that
//! many ink pixels in 16, and 16 is a solid fill. Draw on a light screen and invert the frame
//! (`:g/invert true` in plisp.game) to get lit walls on black water.
//!
//! **Units.** Positions are in 1/256 of a cell (`:x 384` is the middle of column 1). Angles are
//! in 1/1024 of a turn, 0 toward +x (east), 256 toward +y (south: the grid's y grows downward),
//! so a bigger angle turns right.
//!
//! `(plisp.ray/sin a)` and `(plisp.ray/cos a)` give the sine and cosine of an angle times 256.
//!
//! ```text
//! (plisp.ray/cast {:x 384 :y 384 :angle 0}
//!                 {:w 8 :h 8 :cells [1 1 1 ... 0 0 ...]}   ; row by row, 0 is open water
//!                 {:view [0 0 128 64] :fov 192 :col 1 :light 14 :fade 3 :side 2 :seam 2
//!                  :floor 4 :shade [14 13 12 ...] :step 64 :planes 4
//!                  :things [[640 384 :gem 96] [900 500 :ball 64]] :boost 4})
//! ```
//!
//! - `:view [x y w h]` the screen rectangle (default `[0 0 128 64]`), the horizon in its middle.
//! - `:fov` the view's width, 64 to 384 (default 192, about 67 degrees). `:col` px per ray, 1 to 8.
//! - **Light by distance** is the caller's: `:shade [l0 l1 ...]` (1 to 128 lights) gives the
//!   light at distances from 0, `:step`, 2 `:step`, ... (`:step` in 1/256 cell, default 64, a
//!   quarter cell); past the end, the last one. A game builds it each frame for fog, a lamp, a
//!   sonar ring, a lightning flash. Without `:shade`: `:light - d * :fade` per cell (defaults 14
//!   and 3). On top of the shade, a wall seen from north or south is `:side` darker (default 2),
//!   the edge of a cell `:seam` darker (default 2), and a cell whose value is 2 or more is 2
//!   lighter (a second material).
//! - `:floor n`: dithered floor bands, n light at the bottom edge, fading to the horizon
//!   (default 0, none). `:planes n`: the floor and ceiling also take the shade at their distance,
//!   n darker (default: not shaded). With either, wall columns clear their own rectangle first.
//! - `:things [[x y shape size] ...]`: floating objects at the horizon, `shape` `:gem` (a
//!   diamond), `:ball` (a disc) or `:box`, `size` in 1/256 of a cell (default 96). Each is lit
//!   by the shade at its distance plus `:boost` (default 4), outlined in the dark, and hidden by the
//!   walls in front of it. Up to 16 things.
//!
//! The result never holds more than 400 commands (the draw list's limit is 512, which leaves
//! room for a HUD). Past that, walls are cut from the right (only a view far wider than the
//! screen gets there) and things are left out, the farthest first.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "plisp.ray/cast",
        f: cast,
    },
    CoreFn {
        name: "plisp.ray/sin",
        f: sin_fn,
    },
    CoreFn {
        name: "plisp.ray/cos",
        f: cos_fn,
    },
];

/// `(plisp.ray/sin a)` -> sin(a / 1024 turn) times 256, rounded.
fn sin_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a] => Ok(Value::Int((sin(as_int(a, "an angle")?) + 128) >> 8)),
        _ => Err(arity_err("plisp.ray/sin", args.len())),
    }
}

/// `(plisp.ray/cos a)` -> cos(a / 1024 turn) times 256, rounded.
fn cos_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a] => Ok(Value::Int((cos(as_int(a, "an angle")?) + 128) >> 8)),
        _ => Err(arity_err("plisp.ray/cos", args.len())),
    }
}

/// The most commands one call returns.
pub const MAX_OUT: usize = 400;
/// The most things one call draws.
pub const MAX_THINGS: usize = 16;
/// The most grid cells a cave may have, and the most grid steps one ray takes.
pub const MAX_CELLS: usize = 4096;
const MAX_STEPS: i32 = 96;

const FX: i64 = 1 << 16; // 16.16 fixed point

fn err<T>(msg: String) -> Result<T> {
    Err(Error::Eval(msg))
}

// ---- sine, from a table built at compile time ---------------------------------------------------

const fn sin_turn(i: usize) -> i64 {
    // sin(2 pi i / 1024) by its Taylor series about 0, in f64, rounded to 16.16 (i <= 256 only).
    let x = (i as f64) * core::f64::consts::PI / 512.0;
    let mut term = x;
    let mut sum = x;
    let mut k = 1;
    while k < 12 {
        term = -term * x * x / (((2 * k) * (2 * k + 1)) as f64);
        sum += term;
        k += 1;
    }
    let v = sum * 65536.0;
    if v < 0.0 {
        (v - 0.5) as i64
    } else {
        (v + 0.5) as i64
    }
}

const fn sin_table() -> [i32; 257] {
    let mut t = [0i32; 257];
    let mut i = 0;
    while i <= 256 {
        t[i] = sin_turn(i) as i32;
        i += 1;
    }
    t
}

/// sin over the first quarter turn, 16.16; `SIN[256]` is 1.0.
static SIN: [i32; 257] = sin_table();

/// sin(a / 1024 turn), 16.16.
pub fn sin(a: i64) -> i64 {
    let a = a.rem_euclid(1024) as usize;
    let v = match a {
        0..=256 => SIN[a],
        257..=512 => SIN[512 - a],
        513..=768 => -SIN[a - 512],
        _ => -SIN[1024 - a],
    };
    v as i64
}

/// cos(a / 1024 turn), 16.16.
pub fn cos(a: i64) -> i64 {
    sin(a + 256)
}

// ---- reading the arguments ----------------------------------------------------------------------

fn get(m: &Value, key: &str) -> Option<Value> {
    match m {
        Value::Map(d) => d
            .entries()
            .iter()
            .find(|(k, _)| matches!(k, Value::Keyword(n) if &**n == key))
            .map(|(_, v)| v.clone()),
        _ => None,
    }
}

fn int_or(m: &Value, key: &str, default: i64, lo: i64, hi: i64) -> Result<i64> {
    match get(m, key) {
        None | Some(Value::Nil) => Ok(default),
        Some(Value::Int(n)) if (lo..=hi).contains(&n) => Ok(n),
        Some(_) => err(format!("plisp.ray/cast: :{key} is an integer {lo} to {hi}")),
    }
}

fn items(v: &Value) -> Option<&[Value]> {
    match v {
        Value::Vector(s) | Value::List(s) => Some(s.items()),
        _ => None,
    }
}

fn as_int(v: &Value, what: &str) -> Result<i64> {
    match v {
        Value::Int(n) if (-(1 << 24)..=(1 << 24)).contains(n) => Ok(*n),
        _ => err(format!("plisp.ray/cast: {what} is an integer")),
    }
}

struct Cave {
    w: i64,
    h: i64,
    cells: Vec<u8>,
}

impl Cave {
    /// The cell at (x, y); outside the grid is rock.
    fn at(&self, x: i64, y: i64) -> u8 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            1
        } else {
            self.cells[(y * self.w + x) as usize]
        }
    }
}

fn read_cave(v: &Value) -> Result<Cave> {
    let w = int_or(v, "w", 0, 1, 256)?;
    let h = int_or(v, "h", 0, 1, 256)?;
    let n = (w * h) as usize;
    if n > MAX_CELLS {
        return err(format!("plisp.ray/cast: a cave has at most {MAX_CELLS} cells"));
    }
    let cells = get(v, "cells").ok_or_else(|| Error::Eval("plisp.ray/cast: no :cells".into()))?;
    let cells = items(&cells)
        .ok_or_else(|| Error::Eval("plisp.ray/cast: :cells is a vector".into()))?;
    if cells.len() != n {
        return err(format!("plisp.ray/cast: :cells needs {n} values (:w times :h)"));
    }
    mem::check(n)?;
    let mut out = Vec::with_capacity(n);
    for c in cells {
        out.push(match c {
            Value::Int(k) => (*k).clamp(0, 255) as u8,
            Value::Nil => 0,
            _ => return err("plisp.ray/cast: a cell is an integer".into()),
        });
    }
    Ok(Cave { w, h, cells: out })
}

// ---- light --------------------------------------------------------------------------------------

/// Light by distance: `table[i]` is the light at distances from `i * step` (1/256 cell); past
/// the end, the last entry.
struct Light {
    table: Vec<i64>,
    step: i64,
}

impl Light {
    /// The light at a distance of `d` 1/256 cells, before material, side and boost.
    fn at(&self, d: i64) -> i64 {
        let i = (d.max(0) / self.step) as usize;
        match self.table.get(i).or(self.table.last()) {
            Some(l) => *l,
            None => 0,
        }
    }
}

/// The most entries a `:shade` table may have.
pub const MAX_SHADE: usize = 128;

fn read_light(opts: &Value) -> Result<Light> {
    let step = int_or(opts, "step", 64, 8, 4096)?;
    match get(opts, "shade") {
        None | Some(Value::Nil) => {
            // the default: `:light` near, `:fade` darker each cell
            let near = int_or(opts, "light", 14, -16, 32)?;
            let fade = int_or(opts, "fade", 3, 0, 64)?;
            let n = 32;
            let table = (0..n).map(|i| near - i * step * fade / 256).collect();
            Ok(Light { table, step })
        }
        Some(v) => {
            let all = items(&v)
                .ok_or_else(|| Error::Eval("plisp.ray/cast: :shade is a vector".into()))?;
            if all.is_empty() || all.len() > MAX_SHADE {
                return err(format!("plisp.ray/cast: :shade has 1 to {MAX_SHADE} lights"));
            }
            let mut table = Vec::with_capacity(all.len());
            for l in all {
                table.push(as_int(l, "a :shade light")?.clamp(-16, 32));
            }
            Ok(Light { table, step })
        }
    }
}

// ---- output -------------------------------------------------------------------------------------

/// One command: `fill` true is a solid fill (light 16), else a dither; `white` a clear.
#[derive(Clone, Copy, PartialEq)]
struct Cmd {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    light: i32,
    white: bool,
}

fn push_lit(out: &mut Vec<Cmd>, x: i32, y: i32, w: i32, h: i32, light: i64) {
    if h <= 0 || w <= 0 || light <= 0 || out.len() >= MAX_OUT {
        return;
    }
    out.push(Cmd {
        x,
        y,
        w,
        h,
        light: light.min(16) as i32,
        white: false,
    });
}

/// A clear (white fill), skipped when empty or when the list is full.
fn push_clear(out: &mut Vec<Cmd>, x: i32, y: i32, w: i32, h: i32) {
    if h <= 0 || w <= 0 || out.len() >= MAX_OUT {
        return;
    }
    out.push(Cmd {
        x,
        y,
        w,
        h,
        light: 0,
        white: true,
    });
}

/// `white` is `{:ink :white}`, one map that all the clears share.
fn to_value(c: &Cmd, white: &Value) -> Result<Value> {
    let n = |v: i32| Value::Int(v as i64);
    let items = if c.white {
        alloc::vec![
            Value::keyword_static("fill"),
            n(c.x),
            n(c.y),
            n(c.w),
            n(c.h),
            white.clone(),
        ]
    } else if c.light >= 16 {
        alloc::vec![Value::keyword_static("fill"), n(c.x), n(c.y), n(c.w), n(c.h)]
    } else {
        alloc::vec![
            Value::keyword_static("dither"),
            n(c.x),
            n(c.y),
            n(c.w),
            n(c.h),
            n(c.light),
        ]
    };
    Value::vector(items)
}

// ---- the cast -----------------------------------------------------------------------------------

/// What one column's ray found.
#[derive(Clone, Copy)]
struct Hit {
    /// Perpendicular distance, 1/256 cell (never below 16).
    dist: i64,
    light: i64,
}

#[derive(Clone, Copy)]
enum Shape {
    Gem,
    Ball,
    Box,
}

struct Thing {
    x: i64,
    y: i64,
    shape: Shape,
    size: i64,
}

fn read_things(v: Option<Value>) -> Result<Vec<Thing>> {
    let Some(v) = v else { return Ok(Vec::new()) };
    if matches!(v, Value::Nil) {
        return Ok(Vec::new());
    }
    let all = items(&v).ok_or_else(|| Error::Eval("plisp.ray/cast: :things is a vector".into()))?;
    if all.len() > MAX_THINGS {
        return err(format!("plisp.ray/cast: at most {MAX_THINGS} things"));
    }
    let mut out = Vec::with_capacity(all.len());
    for t in all {
        let p = items(t).ok_or_else(|| Error::Eval("plisp.ray/cast: a thing is [x y shape size]".into()))?;
        if p.len() < 3 {
            return err("plisp.ray/cast: a thing is [x y shape size]".into());
        }
        let shape = match &p[2] {
            Value::Keyword(k) if &**k == "gem" => Shape::Gem,
            Value::Keyword(k) if &**k == "ball" => Shape::Ball,
            Value::Keyword(k) if &**k == "box" => Shape::Box,
            _ => return err("plisp.ray/cast: a thing's shape is :gem, :ball or :box".into()),
        };
        let size = match p.get(3) {
            None | Some(Value::Nil) => 96,
            Some(v) => as_int(v, "a thing's size")?.clamp(8, 512),
        };
        out.push(Thing {
            x: as_int(&p[0], "a thing's x")?,
            y: as_int(&p[1], "a thing's y")?,
            shape,
            size,
        });
    }
    Ok(out)
}

/// `(plisp.ray/cast cam cave opts)` -> a draw list. See the module doc.
fn cast(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 && args.len() != 3 {
        return Err(arity_err("plisp.ray/cast", args.len()));
    }
    let none = Value::Nil;
    let (cam, cave, opts) = (&args[0], &args[1], args.get(2).unwrap_or(&none));
    let px = as_int(&get(cam, "x").unwrap_or(Value::Int(0)), ":x")?;
    let py = as_int(&get(cam, "y").unwrap_or(Value::Int(0)), ":y")?;
    let angle = as_int(&get(cam, "angle").unwrap_or(Value::Int(0)), ":angle")?;
    let cave = read_cave(cave)?;

    let (vx, vy, vw, vh) = match get(opts, "view") {
        None | Some(Value::Nil) => (0, 0, 128, 64),
        Some(v) => match items(&v) {
            Some([a, b, c, d]) => (
                as_int(a, ":view")?,
                as_int(b, ":view")?,
                as_int(c, ":view")?.clamp(1, 512),
                as_int(d, ":view")?.clamp(1, 512),
            ),
            _ => return err("plisp.ray/cast: :view is [x y w h]".into()),
        },
    };
    let fov = int_or(opts, "fov", 192, 64, 384)?;
    let col = int_or(opts, "col", 1, 1, 8)?;
    let side_dim = int_or(opts, "side", 2, -16, 16)?;
    let seam = int_or(opts, "seam", 2, -16, 16)?;
    let floor = int_or(opts, "floor", 0, 0, 16)?;
    let boost = int_or(opts, "boost", 4, -16, 16)?;
    let planes = match get(opts, "planes") {
        None | Some(Value::Nil) => None,
        Some(_) => Some(int_or(opts, "planes", 0, -16, 32)?),
    };
    let light = read_light(opts)?;
    let things = read_things(get(opts, "things"))?;

    // The camera: dir (cos, sin), the plane at right angles to it, p = tan(fov / 2) long.
    let (dx, dy) = (cos(angle), sin(angle));
    let half = fov / 2;
    let p = sin(half) * FX / cos(half).max(1); // 16.16
    let (plx, ply) = (-dy * p / FX, dx * p / FX);
    // The focal length in px: half the view's width over p.
    let f = (vw / 2) * FX / p.max(1);
    let cy = vy + vh / 2;
    let pos_x = px * 256; // 16.16 cells
    let pos_y = py * 256;
    let (mx0, my0) = (px.div_euclid(256), py.div_euclid(256));

    let ncols = ((vw + col - 1) / col) as usize;
    mem::check(ncols * core::mem::size_of::<Hit>())?;
    let mut hits: Vec<Hit> = Vec::with_capacity(ncols);
    for c in 0..ncols as i64 {
        cx.step()?;
        // camera x from -1 to +1 at the column's middle, 16.16
        let sx = c * col + col / 2;
        let cam_x = (2 * sx - vw) * FX / vw;
        let rdx = dx + plx * cam_x / FX;
        let rdy = dy + ply * cam_x / FX;
        let ddx = if rdx == 0 { 1 << 40 } else { (FX * FX / rdx).abs() };
        let ddy = if rdy == 0 { 1 << 40 } else { (FX * FX / rdy).abs() };
        let (mut mx, mut my) = (mx0, my0);
        let (stx, mut sdx) = if rdx < 0 {
            (-1, (pos_x - mx * FX) * ddx / FX)
        } else {
            (1, ((mx + 1) * FX - pos_x) * ddx / FX)
        };
        let (sty, mut sdy) = if rdy < 0 {
            (-1, (pos_y - my * FX) * ddy / FX)
        } else {
            (1, ((my + 1) * FX - pos_y) * ddy / FX)
        };
        let mut ns = false; // the wall faces north or south
        let mut cell = 1u8;
        let mut steps = 0;
        let mut found = false;
        while steps < MAX_STEPS {
            if sdx < sdy {
                sdx += ddx;
                mx += stx;
                ns = false;
            } else {
                sdy += ddy;
                my += sty;
                ns = true;
            }
            cell = cave.at(mx, my);
            if cell != 0 {
                found = true;
                break;
            }
            steps += 1;
        }
        let perp = if ns { sdy - ddy } else { sdx - ddx }; // 16.16 cells
        let dist = (perp / 256).max(16); // 1/256 cells
        let mut l = if found { light.at(dist) } else { 0 };
        if found {
            // where on the wall the ray hit, 0..FX
            let along = if ns {
                pos_x + perp * rdx / FX
            } else {
                pos_y + perp * rdy / FX
            };
            let frac = along.rem_euclid(FX);
            if ns {
                l -= side_dim;
            }
            if frac < FX / 16 || frac > FX - FX / 16 {
                l -= seam;
            }
            if cell >= 2 {
                l += 2;
            }
        }
        hits.push(Hit { dist, light: l });
    }

    // Every list is capped at MAX_OUT as it grows, so its memory is known up front.
    mem::check(2 * MAX_OUT * core::mem::size_of::<Cmd>())?;
    let mut out: Vec<Cmd> = Vec::with_capacity(MAX_OUT);

    // The floor and the ceiling, in bands of one light: the floor's own light grows from the
    // horizon down, and with `:planes n` both also take the shade at their distance, n dimmer.
    // A row y px from the horizon shows the floor (or ceiling) half a cell below (above) the
    // eye, at distance f * 128 / y.
    let row_light = |dy: i64, floor_side: bool| -> i64 {
        let own = if floor_side {
            (floor * dy / (vh / 2).max(1)).clamp(0, 16)
        } else {
            0
        };
        let shaded = match planes {
            Some(n) => light.at(f * 128 / dy.max(1)) - n,
            None => 0,
        };
        own.max(shaded).clamp(0, 16)
    };
    let backdrop = floor > 0 || planes.is_some();
    if backdrop {
        for (from, to, floor_side) in [(cy + 1, vy + vh, true), (vy, cy, false)] {
            let mut y = from;
            while y < to {
                let dy = |y: i64| if floor_side { y - cy } else { cy - y };
                let l = row_light(dy(y), floor_side);
                let mut n = 1;
                while y + n < to && row_light(dy(y + n), floor_side) == l {
                    n += 1;
                }
                push_lit(&mut out, vx as i32, y as i32, vw as i32, n as i32, l);
                y += n;
            }
        }
    }

    // The walls, adjacent columns of one height and light merged.
    let mut c = 0usize;
    while c < ncols {
        let hit = hits[c];
        let lh = (f * 256 / hit.dist).min(4 * vh); // wall height in px
        let top = cy - lh / 2;
        let mut n = 1usize;
        while c + n < ncols {
            let h2 = hits[c + n];
            let lh2 = (f * 256 / h2.dist).min(4 * vh);
            if lh2 != lh || h2.light.clamp(0, 16) != hit.light.clamp(0, 16) {
                break;
            }
            n += 1;
        }
        let x = vx + c as i64 * col;
        let w = (n as i64 * col).min(vx + vw - x);
        let (t, h) = (top.max(vy), (top + lh).min(vy + vh) - top.max(vy));
        if backdrop {
            push_clear(&mut out, x as i32, t as i32, w as i32, h as i32);
        }
        push_lit(&mut out, x as i32, t as i32, w as i32, h as i32, hit.light);
        c += n;
    }

    // The things, each column hidden where a wall is nearer. The room left in the list goes to
    // the nearest things first; they are then drawn far to near, so a near thing covers a far one.
    let mut seen: Vec<(i64, i64, i64, &Thing)> = Vec::new(); // depth, screen x, size px
    for t in &things {
        let (rx, ry) = (t.x - px, t.y - py); // 1/256 cells
        let depth = (dx * rx + dy * ry) / FX; // 1/256 cells
        if depth < 32 {
            continue;
        }
        let side = (dx * ry - dy * rx) / FX;
        let sx = vx + vw / 2 + f * side / depth;
        let size = (f * t.size / depth).min(2 * vh);
        if size < 1 || sx + size < vx || sx - size > vx + vw {
            continue;
        }
        seen.push((depth, sx, size, t));
    }
    seen.sort_by(|a, b| a.0.cmp(&b.0)); // near first
    let mut room = MAX_OUT - out.len();
    let mut parts: Vec<Vec<Cmd>> = Vec::new();
    for (depth, sx, size, t) in seen {
        let lit = light.at(depth) + boost;
        let r = (size / 2).max(1);
        let mut part: Vec<Cmd> = Vec::new();
        let mut fits = true;
        for x in (sx - r)..=(sx + r) {
            if x < vx || x >= vx + vw {
                continue;
            }
            let ci = ((x - vx) / col) as usize;
            if ci < hits.len() && hits[ci].dist <= depth {
                continue;
            }
            let ax = (x - sx).abs();
            let hh = match t.shape {
                Shape::Gem => r - ax,
                Shape::Box => r * 3 / 4,
                Shape::Ball => isqrt(r * r - ax * ax),
            };
            if hh < 0 {
                continue;
            }
            if part.len() + 2 > room {
                fits = false;
                break;
            }
            let (y0, y1) = ((cy - hh).max(vy), (cy + hh).min(vy + vh - 1));
            // a dark outline a pixel round it, inside the view
            let (o0, o1) = ((y0 - 1).max(vy), (y1 + 1).min(vy + vh - 1));
            push_clear(&mut part, x as i32, o0 as i32, 1, (o1 - o0 + 1) as i32);
            push_lit(&mut part, x as i32, y0 as i32, 1, (y1 - y0 + 1) as i32, lit.max(1));
        }
        if fits {
            room -= part.len();
            parts.push(part);
        }
    }
    for part in parts.into_iter().rev() {
        out.extend(part);
    }

    out.truncate(MAX_OUT);
    mem::check(out.len() * 64)?;
    let mut vals = Vec::with_capacity(out.len());
    let white = Value::map(alloc::vec![(Value::keyword_static("ink"), Value::keyword_static("white"))])?;
    for c in &out {
        vals.push(to_value(c, &white)?);
    }
    Value::vector(vals)
}

fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_table_is_right_at_the_quarters() {
        assert_eq!(sin(0), 0);
        assert_eq!(sin(256), 65536);
        assert_eq!(sin(512), 0);
        assert_eq!(sin(768), -65536);
        assert_eq!(cos(0), 65536);
        // sin 45 degrees = 0.70711
        assert!((sin(128) - 46341).abs() <= 1, "{}", sin(128));
        assert!((cos(128 + 512) + 46341).abs() <= 1);
    }

    #[test]
    fn isqrt_is_floor() {
        for n in 0..2000 {
            let r = isqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "{n}");
        }
    }

    fn run(text: &str) -> crate::Result<Value> {
        let env = crate::Env::with_prelude();
        crate::eval(&crate::read(text).unwrap(), &env)
    }

    fn count(v: &Value) -> usize {
        items(v).map_or(0, |s| s.len())
    }

    #[test]
    fn a_plain_cast_draws_walls() {
        let v = run("(plisp.ray/cast {:x 384 :y 384 :angle 0} {:w 3 :h 3 :cells [1 1 1 1 0 1 1 1 1]} {})")
            .unwrap();
        assert!(count(&v) >= 1 && count(&v) <= 128, "{}", count(&v));
    }

    /// Hostile input never panics and never passes MAX_OUT: a huge view, a shade that flickers
    /// every step (no runs merge), sixteen things at the eye and around it, the camera far
    /// outside the grid.
    #[test]
    fn hostile_input_stays_inside_the_limits() {
        let shade: alloc::string::String = (0..128).map(|i| if i % 2 == 0 { "16 " } else { "1 " }).collect();
        let things: alloc::string::String = (0..16)
            .map(|i| alloc::format!("[{} {} :ball 512] ", 384 + i * 40, 384 + (i % 3) * 30))
            .collect();
        for cam in ["{:x 384 :y 384 :angle 3}", "{:x -9999999 :y 16000000 :angle -77777}"] {
            let text = alloc::format!(
                "(plisp.ray/cast {cam} {{:w 4 :h 4 :cells [1 1 1 1 1 0 0 1 1 0 0 1 1 1 1 1]}}
                  {{:view [0 0 512 512] :col 1 :floor 16 :planes -16 :step 8 :shade [{shade}]
                    :things [{things}] :boost 16 :fov 384}})"
            );
            let v = run(&text).unwrap();
            assert!(count(&v) <= MAX_OUT, "{}", count(&v));
        }
        assert!(run("(plisp.ray/cast {:x 0 :y 0 :angle 0} {:w 2 :h 2 :cells [0 0 0]} {})").is_err());
        assert!(run("(plisp.ray/cast {:x 0 :y 0 :angle 0} {:w 2 :h 2 :cells [0 0 0 0]} {:things [[1 2 :cat]]})").is_err());
    }
}
