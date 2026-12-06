// ScaleFX: turns the edges of pixel art into slopes up to six pixels long,
// choosing for each third of a source pixel which nearby pixel it shows, so
// the picture keeps its own colors. Ported to WGSL for PlayPort from the
// ScaleFX shaders by Sp00kyFox, with the default settings (threshold 0.50,
// filter AA and filter corners on), and drawn at any scale from the three
// times larger picture it builds.
//
// Copyright (c) 2016 Sp00kyFox - ScaleFX@web.de
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.

// The picture at the game's resolution.
@group(0) @binding(0) var source: texture_2d<f32>;
// The `metric` pass: color distances to four neighbours.
@group(0) @binding(1) var metrics: texture_2d<f32>;
// The `strength` pass: how strongly each corner holds an edge.
@group(0) @binding(2) var strengths: texture_2d<f32>;
// The `corners` pass: per corner, bit 0 an edge, bit 1 a horizontal edge,
// bit 2 a vertical edge, bit 3 its orientation.
@group(0) @binding(3) var corner_codes: texture_2d<u32>;
// The `levels` pass: per corner and side, which subpixel source it shows,
// the corner in the low four bits and the side above them.
@group(0) @binding(4) var level_codes: texture_2d<u32>;
@group(0) @binding(5) var<uniform> settings: Settings;

// Corners whose colors differ more than this hold no edge.
const THRESHOLD = 0.5;

fn pixel_at(position: vec4f) -> vec2i {
    return vec2i(floor(position.xy));
}

// Color distance after www.compuphase.com/cmetric.htm.
fn metric_distance(a: vec3f, b: vec3f) -> f32 {
    let r = 0.5 * (a.r + b.r);
    let d = a - b;
    let c = vec3f(2.0 + r, 4.0, 3.0 - r);
    return sqrt(dot(c * d, d)) / 3.0;
}

// Pass 0: distances from each pixel to its top left, top, top right and
// right neighbours.
@fragment
fn metric(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = pixel_at(position);
    let a = texel(source, p + vec2i(-1, -1));
    let b = texel(source, p + vec2i(0, -1));
    let c = texel(source, p + vec2i(1, -1));
    let e = texel(source, p);
    let f = texel(source, p + vec2i(1, 0));
    return vec4f(metric_distance(e, a), metric_distance(e, b), metric_distance(e, c), metric_distance(e, f));
}

fn corner_strength(d: f32, a: vec2f, b: vec2f) -> f32 {
    let diff = a.x - a.y;
    let weight1 = max(THRESHOLD - d, 0.0) / THRESHOLD;
    let weight2 = clamp((1.0 - d) + select(-diff, diff, min(a.x, b.x) + a.x > min(a.y, b.y) + a.y), 0.0, 1.0);
    return weight1 * weight2 * a.x * a.y;
}

// Pass 1: the strength of each corner: top left, top right, bottom right,
// bottom left.
@fragment
fn strength(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = pixel_at(position);
    let a = load(metrics, p + vec2i(-1, -1));
    let b = load(metrics, p + vec2i(0, -1));
    let d = load(metrics, p + vec2i(-1, 0));
    let e = load(metrics, p);
    let f = load(metrics, p + vec2i(1, 0));
    let g = load(metrics, p + vec2i(-1, 1));
    let h = load(metrics, p + vec2i(0, 1));
    let i = load(metrics, p + vec2i(1, 1));
    return vec4f(
        corner_strength(d.z, vec2f(d.w, e.y), vec2f(a.w, d.y)),
        corner_strength(f.x, vec2f(e.w, e.y), vec2f(b.w, f.y)),
        corner_strength(h.z, vec2f(e.w, h.y), vec2f(h.w, i.y)),
        corner_strength(h.x, vec2f(d.w, h.y), vec2f(g.w, g.y)),
    );
}

fn greater(x: vec4f, y: vec4f) -> vec4f {
    return select(vec4f(0.0), vec4f(1.0), x > y);
}

fn less(x: vec4f, y: vec4f) -> vec4f {
    return select(vec4f(0.0), vec4f(1.0), x < y);
}

fn at_most(x: vec4f, y: vec4f) -> vec4f {
    return select(vec4f(0.0), vec4f(1.0), x <= y);
}

fn greater1(x: f32, y: f32) -> f32 {
    return select(0.0, 1.0, x > y);
}

// Corner dominance at junctions.
fn dominance(x: vec3f, y: vec3f, z: vec3f, w: vec3f) -> vec4f {
    return 2.0 * vec4f(x.y, y.y, z.y, w.y) - (vec4f(x.x, y.x, z.x, w.x) + vec4f(x.z, y.z, z.z, w.z));
}

// Necessary but not sufficient junction condition for orthogonal edges.
fn clear(corner: vec2f, a: vec2f, b: vec2f) -> f32 {
    let first = corner.x >= max(min(a.x, a.y), min(b.x, b.y));
    let second = corner.y >= max(min(a.x, b.y), min(b.x, a.y));
    return select(0.0, 1.0, first && second);
}

fn junction(d: vec4f) -> vec4f {
    let zero = vec4f(0.0);
    return min(
        greater(d, zero) * (at_most(d.yzwx, zero) * at_most(d.wxyz, zero) + greater(d + d.zwxy, d.yzwx + d.wxyz)),
        vec4f(1.0),
    );
}

// Pass 2: resolves corners that compete at a junction and finds edges
// along the sides.
@fragment
fn corners(@builtin(position) position: vec4f) -> @location(0) vec4u {
    let p = pixel_at(position);
    let a = load(metrics, p + vec2i(-1, -1));
    let b = load(metrics, p + vec2i(0, -1));
    let d = load(metrics, p + vec2i(-1, 0));
    let e = load(metrics, p);
    let f = load(metrics, p + vec2i(1, 0));
    let g = load(metrics, p + vec2i(-1, 1));
    let h = load(metrics, p + vec2i(0, 1));
    let i = load(metrics, p + vec2i(1, 1));

    let as_ = load(strengths, p + vec2i(-1, -1));
    let bs = load(strengths, p + vec2i(0, -1));
    let cs = load(strengths, p + vec2i(1, -1));
    let ds = load(strengths, p + vec2i(-1, 0));
    let es = load(strengths, p);
    let fs = load(strengths, p + vec2i(1, 0));
    let gs = load(strengths, p + vec2i(-1, 1));
    let hs = load(strengths, p + vec2i(0, 1));
    let is_ = load(strengths, p + vec2i(1, 1));

    let jsx = vec4f(as_.z, bs.w, es.x, ds.y);
    let jsy = vec4f(bs.z, cs.w, fs.x, es.y);
    let jsz = vec4f(es.z, fs.w, is_.x, hs.y);
    let jsw = vec4f(ds.z, es.w, hs.x, gs.y);
    let jx = junction(dominance(as_.yzw, bs.zwx, es.wxy, ds.xyz));
    let jy = junction(dominance(bs.yzw, cs.zwx, fs.wxy, es.xyz));
    let jz = junction(dominance(es.yzw, fs.zwx, is_.wxy, hs.xyz));
    let jw = junction(dominance(ds.yzw, es.zwx, hs.wxy, gs.xyz));

    var res = vec4f(
        min(jx.z + (1.0 - jx.y) * (1.0 - jx.w) * greater1(jsx.z, 0.0) * (jx.x + greater1(jsx.x + jsx.z, jsx.y + jsx.w)), 1.0),
        min(jy.w + (1.0 - jy.z) * (1.0 - jy.x) * greater1(jsy.w, 0.0) * (jy.y + greater1(jsy.y + jsy.w, jsy.x + jsy.z)), 1.0),
        min(jz.x + (1.0 - jz.w) * (1.0 - jz.y) * greater1(jsz.x, 0.0) * (jz.z + greater1(jsz.x + jsz.z, jsz.y + jsz.w)), 1.0),
        min(jw.y + (1.0 - jw.x) * (1.0 - jw.z) * greater1(jsw.y, 0.0) * (jw.w + greater1(jsw.y + jsw.w, jsw.x + jsw.z)), 1.0),
    );
    res = min(res * (vec4f(jx.z, jy.w, jz.x, jw.y) + (1.0 - res.wxyz * res.yzwx)), vec4f(1.0));

    let clr = vec4f(
        clear(vec2f(d.z, e.x), vec2f(d.w, e.y), vec2f(a.w, d.y)),
        clear(vec2f(f.x, e.z), vec2f(e.w, e.y), vec2f(b.w, f.y)),
        clear(vec2f(h.z, i.x), vec2f(e.w, h.y), vec2f(h.w, i.y)),
        clear(vec2f(h.x, g.z), vec2f(d.w, h.y), vec2f(g.w, g.y)),
    );
    let horizontal = vec4f(min(d.w, a.w), min(e.w, b.w), min(e.w, h.w), min(d.w, g.w));
    let vertical = vec4f(min(e.y, d.y), min(e.y, f.y), min(h.y, i.y), min(h.y, g.y));
    let orientation = greater(horizontal + vec4f(d.w, e.w, e.w, d.w), vertical + vec4f(e.y, e.y, h.y, h.y));
    let hori = less(horizontal, vertical) * clr;
    let vert = greater(horizontal, vertical) * clr;
    return vec4u(round(res + 2.0 * hori + 4.0 * vert + 8.0 * orientation));
}

fn has(codes: vec4u, flag: u32) -> vec4<bool> {
    return (codes & vec4u(flag)) != vec4u(0u);
}

// The first source that applies, in ScaleFX's order of preference.
fn corner_source(
    first: bool, first_value: u32,
    second: bool, second_value: u32,
    l3: vec2<bool>, v3: vec2u,
    l4: vec2<bool>, v4: vec2u,
    l6: vec2<bool>, v6: vec2u,
) -> u32 {
    if first { return first_value; }
    if second { return second_value; }
    if l3.x { return v3.x; }
    if l3.y { return v3.y; }
    if l4.x { return v4.x; }
    if l4.y { return v4.y; }
    if l6.x { return v6.x; }
    if l6.y { return v6.y; }
    return 0u;
}

fn side_source(
    first: bool, first_value: u32,
    l2: vec2<bool>, v2: vec2u,
    l5: vec2<bool>, v5: vec2u,
    meet: bool, meet_value: u32,
) -> u32 {
    if first { return first_value; }
    if l2.x { return v2.x; }
    if l2.y { return v2.y; }
    if l5.x { return v5.x; }
    if l5.y { return v5.y; }
    if meet { return meet_value; }
    return 0u;
}

// Pass 3: how far each edge runs, and so which neighbour each corner and
// side third of the pixel shows: 0 itself, 1 and 2 one and two to the left,
// 3 and 4 to the right, 5 and 6 above, 7 and 8 below.
@fragment
fn levels(@builtin(position) position: vec4f) -> @location(0) vec4u {
    let p = pixel_at(position);
    let e = code(corner_codes, p);
    let d = code(corner_codes, p + vec2i(-1, 0));
    let d0 = code(corner_codes, p + vec2i(-2, 0));
    let d1 = code(corner_codes, p + vec2i(-3, 0));
    let f = code(corner_codes, p + vec2i(1, 0));
    let f0 = code(corner_codes, p + vec2i(2, 0));
    let f1 = code(corner_codes, p + vec2i(3, 0));
    let b = code(corner_codes, p + vec2i(0, -1));
    let b0 = code(corner_codes, p + vec2i(0, -2));
    let b1 = code(corner_codes, p + vec2i(0, -3));
    let h = code(corner_codes, p + vec2i(0, 1));
    let h0 = code(corner_codes, p + vec2i(0, 2));
    let h1 = code(corner_codes, p + vec2i(0, 3));

    let ec = has(e, 1u);
    let eh = has(e, 2u);
    let ev = has(e, 4u);
    let eo = has(e, 8u);
    let dc = has(d, 1u);
    let dh = has(d, 2u);
    let dor = has(d, 8u);
    let d0c = has(d0, 1u);
    let d0h = has(d0, 2u);
    let d1h = has(d1, 2u);
    let fc = has(f, 1u);
    let fh = has(f, 2u);
    let fo = has(f, 8u);
    let f0c = has(f0, 1u);
    let f0h = has(f0, 2u);
    let f1h = has(f1, 2u);
    let bc = has(b, 1u);
    let bv = has(b, 4u);
    let bo = has(b, 8u);
    let b0c = has(b0, 1u);
    let b0v = has(b0, 4u);
    let b1v = has(b1, 4u);
    let hc = has(h, 1u);
    let hv = has(h, 4u);
    let ho = has(h, 8u);
    let h0c = has(h0, 1u);
    let h0v = has(h0, 4u);
    let h1v = has(h1, 4u);

    // With filter corners on, every corner edge starts at level 1.
    let lvl1 = ec;

    let lvl2x = vec2<bool>(ec.x && eh.y && dc.z, ec.y && eh.x && fc.w);
    let lvl2y = vec2<bool>(ec.y && ev.z && bc.w, ec.z && ev.y && hc.x);
    let lvl2z = vec2<bool>(ec.w && eh.z && dc.y, ec.z && eh.w && fc.x);
    let lvl2w = vec2<bool>(ec.x && ev.w && bc.z, ec.w && ev.x && hc.y);

    let lvl3x = vec2<bool>(lvl2x.y && dh.y && dh.x && fh.z, lvl2w.y && bv.w && bv.x && hv.z);
    let lvl3y = vec2<bool>(lvl2x.x && fh.x && fh.y && dh.w, lvl2y.y && bv.z && bv.y && hv.w);
    let lvl3z = vec2<bool>(lvl2z.x && fh.w && fh.z && dh.x, lvl2y.x && hv.y && hv.z && bv.x);
    let lvl3w = vec2<bool>(lvl2z.y && dh.z && dh.w && fh.y, lvl2w.x && hv.x && hv.w && bv.y);

    let lvl4x = vec2<bool>(
        dc.x && dh.y && eh.x && eh.y && fh.x && fh.y && d0c.z && d0h.w,
        bc.x && bv.w && ev.x && ev.w && hv.x && hv.w && b0c.z && b0v.y,
    );
    let lvl4y = vec2<bool>(
        fc.y && fh.x && eh.y && eh.x && dh.y && dh.x && f0c.w && f0h.z,
        bc.y && bv.z && ev.y && ev.z && hv.y && hv.z && b0c.w && b0v.x,
    );
    let lvl4z = vec2<bool>(
        fc.z && fh.w && eh.z && eh.w && dh.z && dh.w && f0c.x && f0h.y,
        hc.z && hv.y && ev.z && ev.y && bv.z && bv.y && h0c.x && h0v.w,
    );
    let lvl4w = vec2<bool>(
        dc.w && dh.z && eh.w && eh.z && fh.w && fh.z && d0c.y && d0h.x,
        hc.w && hv.x && ev.w && ev.x && bv.w && bv.x && h0c.y && h0v.z,
    );

    let lvl5x = vec2<bool>(lvl4x.x && f0h.x && f0h.y && d1h.z && d1h.w, lvl4y.x && d0h.y && d0h.x && f1h.w && f1h.z);
    let lvl5y = vec2<bool>(lvl4y.y && h0v.y && h0v.z && b1v.w && b1v.x, lvl4z.y && b0v.z && b0v.y && h1v.x && h1v.w);
    let lvl5z = vec2<bool>(lvl4w.x && f0h.w && f0h.z && d1h.y && d1h.x, lvl4z.x && d0h.z && d0h.w && f1h.x && f1h.y);
    let lvl5w = vec2<bool>(lvl4x.y && h0v.x && h0v.w && b1v.z && b1v.y, lvl4w.y && b0v.w && b0v.x && h1v.y && h1v.z);

    let lvl6x = vec2<bool>(lvl5x.y && d1h.y && d1h.x, lvl5w.y && b1v.w && b1v.x);
    let lvl6y = vec2<bool>(lvl5x.x && f1h.x && f1h.y, lvl5y.y && b1v.z && b1v.y);
    let lvl6z = vec2<bool>(lvl5z.x && f1h.w && f1h.z, lvl5y.x && h1v.y && h1v.z);
    let lvl6w = vec2<bool>(lvl5z.y && d1h.z && d1h.w, lvl5w.x && h1v.x && h1v.w);

    let crn = vec4u(
        corner_source(
            (lvl1.x && eo.x) || (lvl3x.x && eo.y) || (lvl4x.x && dor.x) || (lvl6x.x && fo.y), 5u,
            lvl1.x || (lvl3x.y && !eo.w) || (lvl4x.y && !bo.x) || (lvl6x.y && !ho.w), 1u,
            lvl3x, vec2u(3u, 7u), lvl4x, vec2u(2u, 6u), lvl6x, vec2u(4u, 8u),
        ),
        corner_source(
            (lvl1.y && eo.y) || (lvl3y.x && eo.x) || (lvl4y.x && fo.y) || (lvl6y.x && dor.x), 5u,
            lvl1.y || (lvl3y.y && !eo.z) || (lvl4y.y && !bo.y) || (lvl6y.y && !ho.z), 3u,
            lvl3y, vec2u(1u, 7u), lvl4y, vec2u(4u, 6u), lvl6y, vec2u(2u, 8u),
        ),
        corner_source(
            (lvl1.z && eo.z) || (lvl3z.x && eo.w) || (lvl4z.x && fo.z) || (lvl6z.x && dor.w), 7u,
            lvl1.z || (lvl3z.y && !eo.y) || (lvl4z.y && !ho.z) || (lvl6z.y && !bo.y), 3u,
            lvl3z, vec2u(1u, 5u), lvl4z, vec2u(4u, 8u), lvl6z, vec2u(2u, 6u),
        ),
        corner_source(
            (lvl1.w && eo.w) || (lvl3w.x && eo.z) || (lvl4w.x && dor.w) || (lvl6w.x && fo.z), 7u,
            lvl1.w || (lvl3w.y && !eo.x) || (lvl4w.y && !ho.w) || (lvl6w.y && !bo.x), 1u,
            lvl3w, vec2u(3u, 5u), lvl4w, vec2u(2u, 8u), lvl6w, vec2u(4u, 6u),
        ),
    );
    let mid = vec4u(
        side_source(
            (lvl2x.x && eo.x) || (lvl2x.y && eo.y) || (lvl5x.x && dor.x) || (lvl5x.y && fo.y), 5u,
            lvl2x, vec2u(1u, 3u), lvl5x, vec2u(2u, 4u),
            ec.x && dc.z && ec.y && fc.w, select(1u, select(3u, 5u, eo.y), eo.x),
        ),
        side_source(
            (lvl2y.x && !eo.y) || (lvl2y.y && !eo.z) || (lvl5y.x && !bo.y) || (lvl5y.y && !ho.z), 3u,
            lvl2y, vec2u(5u, 7u), lvl5y, vec2u(6u, 8u),
            ec.y && bc.w && ec.z && hc.x, select(5u, select(7u, 3u, !eo.z), !eo.y),
        ),
        side_source(
            (lvl2z.x && eo.w) || (lvl2z.y && eo.z) || (lvl5z.x && dor.w) || (lvl5z.y && fo.z), 7u,
            lvl2z, vec2u(1u, 3u), lvl5z, vec2u(2u, 4u),
            ec.z && fc.x && ec.w && dc.y, select(3u, select(1u, 7u, eo.w), eo.z),
        ),
        side_source(
            (lvl2w.x && !eo.x) || (lvl2w.y && !eo.w) || (lvl5w.x && !bo.x) || (lvl5w.y && !ho.w), 1u,
            lvl2w, vec2u(5u, 7u), lvl5w, vec2u(6u, 8u),
            ec.w && hc.y && ec.x && bc.z, select(7u, select(5u, 1u, !eo.x), !eo.w),
        ),
    );
    return crn | (mid << vec4u(4u));
}

// Pass 4: each target pixel shows the source pixel its third of the source
// pixel points to.
@fragment
fn draw(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if outside(position.xy, settings.rect) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let size = vec2f(textureDimensions(source));
    let s = source_position(position.xy, settings.rect, size);
    let pixel = clamp(vec2i(floor(s)), vec2i(0), vec2i(size) - 1);
    let packed = code(level_codes, pixel);
    let crn = packed & vec4u(15u);
    let mid = packed >> vec4u(4u);
    let third = vec2u(clamp(floor(3.0 * (s - vec2f(pixel))), vec2f(0.0), vec2f(2.0)));
    var index = 0u;
    if third.y == 0u {
        index = select(select(crn.y, mid.x, third.x == 1u), crn.x, third.x == 0u);
    } else if third.y == 1u {
        index = select(select(mid.y, 0u, third.x == 1u), mid.w, third.x == 0u);
    } else {
        index = select(select(crn.z, mid.z, third.x == 1u), crn.w, third.x == 0u);
    }
    let offsets = array(
        vec2i(0, 0), vec2i(-1, 0), vec2i(-2, 0), vec2i(1, 0), vec2i(2, 0),
        vec2i(0, -1), vec2i(0, -2), vec2i(0, 1), vec2i(0, 2),
    );
    return finish(texel(source, pixel + offsets[min(index, 8u)]), settings);
}
