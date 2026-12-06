// AMD FidelityFX Super Resolution 1.0, ported to WGSL for PlayPort from
// ffx_fsr1.h (v1.20210629) in 32-bit float. `easu` enlarges the picture to
// its size in the window with Edge Adaptive Spatial Upsampling, and `rcas`
// draws it with Robust Contrast Adaptive Sharpening, noise removal on. Exact
// reciprocals and square roots replace the header's approximations.
//
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and / or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

// The picture as captured for `easu`, or as enlarged for `rcas`.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> settings: Settings;

// Keeps reciprocals finite where the header's approximations were.
const TINY = 1.0 / 65536.0;
// The limit of natural-looking sharpening.
const RCAS_LIMIT = 0.25 - 1.0 / 16.0;

// Luma times 2, the simplest approximation.
fn luma(c: vec3f) -> f32 {
    return c.b * 0.5 + (c.r * 0.5 + c.g);
}

// Accumulates direction and length from one bilinear quadrant:
//    a
//  b c d
//    e
fn easu_set(dir: ptr<function, vec2f>, len: ptr<function, f32>, w: f32, la: f32, lb: f32, lc: f32, ld: f32, le: f32) {
    let dc = ld - lc;
    let cb = lc - lb;
    var len_x = 1.0 / max(max(abs(dc), abs(cb)), TINY);
    let dir_x = ld - lb;
    (*dir).x += dir_x * w;
    len_x = clamp(abs(dir_x) * len_x, 0.0, 1.0);
    len_x *= len_x;
    *len += len_x * w;
    let ec = le - lc;
    let ca = lc - la;
    var len_y = 1.0 / max(max(abs(ec), abs(ca)), TINY);
    let dir_y = le - la;
    (*dir).y += dir_y * w;
    len_y = clamp(abs(dir_y) * len_y, 0.0, 1.0);
    len_y *= len_y;
    *len += len_y * w;
}

// One tap of the approximated, anisotropic Lanczos 2 kernel:
//  (25/16 * (2/5 * x^2 - 1)^2 - (25/16 - 1)) * (1/4 * x^2 - 1)^2
fn easu_tap(
    color: ptr<function, vec3f>,
    weight: ptr<function, f32>,
    off: vec2f,
    dir: vec2f,
    len: vec2f,
    lob: f32,
    clp: f32,
    c: vec3f,
) {
    var v = vec2f(off.x * dir.x + off.y * dir.y, off.x * -dir.y + off.y * dir.x);
    v *= len;
    let d2 = min(v.x * v.x + v.y * v.y, clp);
    var wb = 2.0 / 5.0 * d2 - 1.0;
    var wa = lob * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = 25.0 / 16.0 * wb - (25.0 / 16.0 - 1.0);
    let w = wb * wa;
    *color += c * w;
    *weight += w;
}

@fragment
fn easu(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let input = vec2f(textureDimensions(source));
    let scale = input / settings.rect.zw;
    // Position of 'f'.
    var pp = floor(position.xy) * scale + (0.5 * scale - 0.5);
    let fp = floor(pp);
    pp -= fp;
    let o = vec2i(fp);
    // 12-tap kernel.
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    let b = texel(source, o + vec2i(0, -1));
    let c = texel(source, o + vec2i(1, -1));
    let e = texel(source, o + vec2i(-1, 0));
    let f = texel(source, o);
    let g = texel(source, o + vec2i(1, 0));
    let h = texel(source, o + vec2i(2, 0));
    let i = texel(source, o + vec2i(-1, 1));
    let j = texel(source, o + vec2i(0, 1));
    let k = texel(source, o + vec2i(1, 1));
    let l = texel(source, o + vec2i(2, 1));
    let n = texel(source, o + vec2i(0, 2));
    let oo = texel(source, o + vec2i(1, 2));
    let bl = luma(b);
    let cl = luma(c);
    let el = luma(e);
    let fl = luma(f);
    let gl = luma(g);
    let hl = luma(h);
    let il = luma(i);
    let jl = luma(j);
    let kl = luma(k);
    let ll = luma(l);
    let nl = luma(n);
    let ol = luma(oo);
    // Direction and length, bilinearly weighted over the four quadrants.
    var dir = vec2f(0.0);
    var len = 0.0;
    easu_set(&dir, &len, (1.0 - pp.x) * (1.0 - pp.y), bl, el, fl, gl, jl);
    easu_set(&dir, &len, pp.x * (1.0 - pp.y), cl, fl, gl, hl, kl);
    easu_set(&dir, &len, (1.0 - pp.x) * pp.y, fl, il, jl, kl, nl);
    easu_set(&dir, &len, pp.x * pp.y, gl, jl, kl, ll, ol);
    // Normalize, and clean up close to zero.
    let dir2 = dir * dir;
    var dir_r = dir2.x + dir2.y;
    let zero = dir_r < 1.0 / 32768.0;
    dir_r = select(inverseSqrt(max(dir_r, TINY * TINY)), 1.0, zero);
    dir.x = select(dir.x, 1.0, zero);
    dir *= dir_r;
    // Transform from {0 to 2} to {0 to 1} and shape with a square.
    len = len * 0.5;
    len *= len;
    // Stretch the kernel from 1 along the axes to sqrt(2) on diagonals.
    let stretch = (dir.x * dir.x + dir.y * dir.y) / max(abs(dir.x), abs(dir.y));
    let len2 = vec2f(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    // The window moves from about sqrt(2) to slightly beyond 2 with the edge.
    let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    let clp = 1.0 / lob;
    // Deringing limits from the four nearest taps.
    let min4 = min(min(f, g), min(j, k));
    let max4 = max(max(f, g), max(j, k));
    var color = vec3f(0.0);
    var weight = 0.0;
    easu_tap(&color, &weight, vec2f(0.0, -1.0) - pp, dir, len2, lob, clp, b);
    easu_tap(&color, &weight, vec2f(1.0, -1.0) - pp, dir, len2, lob, clp, c);
    easu_tap(&color, &weight, vec2f(-1.0, 1.0) - pp, dir, len2, lob, clp, i);
    easu_tap(&color, &weight, vec2f(0.0, 1.0) - pp, dir, len2, lob, clp, j);
    easu_tap(&color, &weight, vec2f(0.0, 0.0) - pp, dir, len2, lob, clp, f);
    easu_tap(&color, &weight, vec2f(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
    easu_tap(&color, &weight, vec2f(1.0, 1.0) - pp, dir, len2, lob, clp, k);
    easu_tap(&color, &weight, vec2f(2.0, 1.0) - pp, dir, len2, lob, clp, l);
    easu_tap(&color, &weight, vec2f(2.0, 0.0) - pp, dir, len2, lob, clp, h);
    easu_tap(&color, &weight, vec2f(1.0, 0.0) - pp, dir, len2, lob, clp, g);
    easu_tap(&color, &weight, vec2f(1.0, 2.0) - pp, dir, len2, lob, clp, oo);
    easu_tap(&color, &weight, vec2f(0.0, 2.0) - pp, dir, len2, lob, clp, n);
    return vec4f(min(max4, max(min4, color / weight)), 1.0);
}

@fragment
fn rcas(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if outside(position.xy, settings.rect) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    // A cross of five taps:
    //    b
    //  d e f
    //    h
    let sp = vec2i(floor(position.xy - settings.rect.xy));
    let b = texel(source, sp + vec2i(0, -1));
    let d = texel(source, sp + vec2i(-1, 0));
    let e = texel(source, sp);
    let f = texel(source, sp + vec2i(1, 0));
    let h = texel(source, sp + vec2i(0, 1));
    let bl = luma(b);
    let dl = luma(d);
    let el = luma(e);
    let fl = luma(f);
    let hl = luma(h);
    // Noise detection.
    var nz = 0.25 * bl + 0.25 * dl + 0.25 * fl + 0.25 * hl - el;
    let range = max(max(max(bl, dl), max(el, fl)), hl) - min(min(min(bl, dl), min(el, fl)), hl);
    nz = clamp(abs(nz) / max(range, TINY), 0.0, 1.0);
    nz = -0.5 * nz + 1.0;
    // Min and max of the ring.
    let mn4 = min(min(b, d), min(f, h));
    let mx4 = max(max(b, d), max(f, h));
    // Limiters.
    let hit_min = min(mn4, e) / max(4.0 * mx4, vec3f(TINY));
    let hit_max = (1.0 - max(mx4, e)) / min(4.0 * mn4 - 4.0, vec3f(-TINY));
    let lobe_rgb = max(-hit_min, hit_max);
    var lobe = max(-RCAS_LIMIT, min(max(max(lobe_rgb.r, lobe_rgb.g), lobe_rgb.b), 0.0)) * settings.options.z;
    // Noise removal.
    lobe *= nz;
    let pix = (lobe * (b + d + h + f) + e) / (4.0 * lobe + 1.0);
    return finish(clamp(pix, vec3f(0.0), vec3f(1.0)), settings);
}
