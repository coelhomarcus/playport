// xBRZ: rounds the edges of pixel art at any scale. Written for PlayPort
// from the algorithm of Zenju's xBRZ, without its code.
//
// The first pass, `classify`, finds which corners of each source pixel lie
// on an edge. Each corner is shared by four pixels. Around it, in a four by
// four kernel with f, g, j and k the pixels that meet there,
//      b c
//    e f g h
//    i j k l
//      n o
// the edge runs along the diagonal whose pixels differ least, weighted by
// the pixels that continue it. The two pixels off that diagonal that differ
// from both of their neighbours get blended at that corner: code 1
// normally, 2 when the edge clearly dominates. The output holds one code
// per corner of the pixel: top left, top right, bottom right, bottom left.
//
// The second pass, `draw`, cuts the blended corners along the edge. Where
// xBRZ fills fixed blocks of 2 to 6 pixels, it measures how much of each
// target pixel lies past the edge line, so it works at any scale. Each
// corner is handled in a frame turned so that it is the bottom right one,
// with the pixel's neighbours named
//    a b c
//    d e f
//    g h i
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var blend: texture_2d<u32>;
@group(0) @binding(2) var<uniform> settings: Settings;

// How much more one diagonal must win to dominate.
const DOMINANT = 3.6;
// Colors closer than this look equal when deciding on a long edge.
const EQUAL = 30.0;
// How much more one side must differ for the edge to be shallow or steep.
const STEEP = 2.2;
// Colors closer than this count as the same, which absorbs capture noise.
const SAME = 4.0;

// Distance in YCbCr on a 0..255 scale.
fn difference(a: vec3f, b: vec3f) -> f32 {
    let d = (a - b) * 255.0;
    let y = dot(d, vec3f(0.2126, 0.7152, 0.0722));
    let cb = (d.b - y) * (0.5 / (1.0 - 0.0722));
    let cr = (d.r - y) * (0.5 / (1.0 - 0.2126));
    return sqrt(y * y + cb * cb + cr * cr);
}

fn equal(a: vec3f, b: vec3f) -> bool {
    return difference(a, b) < EQUAL;
}

fn same(a: vec3f, b: vec3f) -> bool {
    return difference(a, b) < SAME;
}
// The five by five pixels around the one being classified.
var<private> around: array<vec3f, 25>;

fn at(x: i32, y: i32) -> vec3f {
    return around[(x + 2) + (y + 2) * 5];
}

// The codes for f, g, j and k of the kernel whose f is at (x, y).
fn corner(x: i32, y: i32) -> vec4u {
    let b = at(x, y - 1);
    let c = at(x + 1, y - 1);
    let e = at(x - 1, y);
    let f = at(x, y);
    let g = at(x + 1, y);
    let h = at(x + 2, y);
    let i = at(x - 1, y + 1);
    let j = at(x, y + 1);
    let k = at(x + 1, y + 1);
    let l = at(x + 2, y + 1);
    let n = at(x, y + 2);
    let o = at(x + 1, y + 2);
    var result = vec4u(0u);
    // Flat areas and straight edges need nothing.
    if (same(f, g) && same(j, k)) || (same(f, j) && same(g, k)) {
        return result;
    }
    let jg = difference(i, f) + difference(f, c) + difference(n, k) + difference(k, h) + 4.0 * difference(j, g);
    let fk = difference(e, j) + difference(j, o) + difference(b, g) + difference(g, l) + 4.0 * difference(f, k);
    if jg < fk {
        // The edge runs along j and g: f and k are the outer corners.
        let code = select(1u, 2u, DOMINANT * jg < fk);
        if !same(f, g) && !same(f, j) {
            result.x = code;
        }
        if !same(k, j) && !same(k, g) {
            result.w = code;
        }
    } else if fk < jg {
        let code = select(1u, 2u, DOMINANT * fk < jg);
        if !same(j, f) && !same(j, k) {
            result.z = code;
        }
        if !same(g, f) && !same(g, k) {
            result.y = code;
        }
    }
    return result;
}

@fragment
fn classify(@builtin(position) position: vec4f) -> @location(0) vec4u {
    let center = vec2i(floor(position.xy));
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            around[(x + 2) + (y + 2) * 5] = texel(source, center + vec2i(x, y));
        }
    }
    // This pixel is k of the kernel at its top left corner, j of the one at
    // its top right, f at its bottom right and g at its bottom left.
    return vec4u(corner(-1, -1).w, corner(0, -1).z, corner(0, 0).x, corner(-1, 0).y);
}

// The code index of the corner in direction `d`: top left, top right,
// bottom right, bottom left.
fn corner_index(d: vec2i) -> u32 {
    if d.x > 0 {
        return select(1u, 2u, d.y > 0);
    }
    return select(0u, 3u, d.y > 0);
}

// How much of a target pixel at `o` lies past the line dot(o, n) = c, for a
// target pixel `size` source pixels wide.
fn coverage(o: vec2f, n: vec2f, c: f32, size: f32) -> f32 {
    let d = (dot(o, n) - c) / length(n);
    return clamp(d / size + 0.5, 0.0, 1.0);
}

@fragment
fn draw(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if outside(position.xy, settings.rect) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let size = vec2f(textureDimensions(source));
    let s = source_position(position.xy, settings.rect, size);
    let pixel = clamp(vec2i(floor(s)), vec2i(0), vec2i(size) - 1);
    // Offset from the pixel's center, and the target pixel's width, both
    // in source pixels.
    let local = s - vec2f(pixel) - 0.5;
    let footprint = max(size.x / settings.rect.z, size.y / settings.rect.w);
    let codes = code(blend, pixel);
    let e = texel(source, pixel);
    var color = e;
    // Right and down, then each turned a quarter clockwise.
    let axes = array(vec2i(1, 0), vec2i(0, 1), vec2i(-1, 0), vec2i(0, -1));
    for (var turn = 0; turn < 4; turn++) {
        let u = axes[turn];
        let v = axes[(turn + 1) % 4];
        let kind = codes[corner_index(u + v)];
        if kind == 0u {
            continue;
        }
        let b = texel(source, pixel - v);
        let c = texel(source, pixel + u - v);
        let d = texel(source, pixel - u);
        let f = texel(source, pixel + u);
        let g = texel(source, pixel - u + v);
        let h = texel(source, pixel + v);
        let i = texel(source, pixel + u + v);
        // A long edge, unless the corners beside this one blend as well and
        // this pixel is alone, or it is the inner corner of an L shape.
        var long_edge = kind >= 2u;
        if !long_edge {
            let beside = codes[corner_index(u - v)] != 0u && !equal(e, g);
            let other = codes[corner_index(v - u)] != 0u && !equal(e, c);
            let inner = !equal(e, i) && equal(g, h) && equal(h, i) && equal(i, f) && equal(f, c);
            long_edge = !beside && !other && !inner;
        }
        // The blend color is the closer of the two neighbours at the corner.
        let blended = select(h, f, difference(e, f) <= difference(e, h));
        let o = vec2f(dot(local, vec2f(u)), dot(local, vec2f(v)));
        var alpha: f32;
        if long_edge {
            let fg = difference(f, g);
            let hc = difference(h, c);
            let shallow = STEEP * fg <= hc && !same(e, g) && !same(d, g);
            let steep = STEEP * hc <= fg && !same(e, c) && !same(b, c);
            if shallow && steep {
                alpha = max(coverage(o, vec2f(1.0, 2.0), 0.5, footprint), coverage(o, vec2f(2.0, 1.0), 0.5, footprint));
            } else if shallow {
                // From this pixel's far bottom corner to the middle of its
                // right side.
                alpha = coverage(o, vec2f(1.0, 2.0), 0.5, footprint);
            } else if steep {
                alpha = coverage(o, vec2f(2.0, 1.0), 0.5, footprint);
            } else {
                // From the middle of the right side to the middle of the
                // bottom.
                alpha = coverage(o, vec2f(1.0, 1.0), 0.5, footprint);
            }
        } else {
            // Only the tip of the corner is cut off.
            alpha = coverage(o, vec2f(1.0, 1.0), 0.7, footprint);
        }
        color = mix(color, blended, alpha);
    }
    return finish(color, settings);
}
