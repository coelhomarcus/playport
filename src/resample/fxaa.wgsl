// Fast approximate anti-aliasing over the decoded picture, before the
// resampling method enlarges it. It follows the idea of Timothy Lottes'
// FXAA 3.11: find edges by their contrast in luma, decide whether each runs
// across or along, walk along it both ways to where it ends, and blend the
// pixel across the edge by how close it lies to the nearer end, which turns
// a stair step into a slope. Like PCSX2's setting it is edge-only: pixels
// that are not on an edge stay untouched, so textures and text keep their
// detail.
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

fn luma(rgb: vec3f) -> f32 {
    return dot(rgb, vec3f(0.299, 0.587, 0.114));
}

fn luma_at(pixel: vec2i) -> f32 {
    return luma(texel(picture, pixel));
}

// Luma between pixels, read with linear filtering.
fn luma_between(uv: vec2f) -> f32 {
    return luma(textureSampleLevel(picture, smooth_sampler, uv, 0.0).rgb);
}

@fragment
fn antialias(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(position.xy);
    let size = vec2f(textureDimensions(picture));
    let step_size = 1.0 / size;
    let uv = position.xy * step_size;
    let center = texel(picture, pixel);
    let m = luma(center);
    let n = luma_at(pixel + vec2i(0, -1));
    let s = luma_at(pixel + vec2i(0, 1));
    let w = luma_at(pixel + vec2i(-1, 0));
    let e = luma_at(pixel + vec2i(1, 0));
    let low = min(m, min(min(n, s), min(w, e)));
    let high = max(m, max(max(n, s), max(w, e)));
    let range = high - low;
    // Too little contrast for an edge, relative to the brightness around.
    if range < max(0.0312, high * 0.125) {
        return vec4f(center, 1.0);
    }
    let nw = luma_at(pixel + vec2i(-1, -1));
    let ne = luma_at(pixel + vec2i(1, -1));
    let sw = luma_at(pixel + vec2i(-1, 1));
    let se = luma_at(pixel + vec2i(1, 1));
    // A horizontal edge changes from line to line; a vertical one from
    // column to column.
    let horizontal = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let vertical = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let is_horizontal = horizontal >= vertical;
    // Across the edge, towards the neighbour that differs most.
    let before = select(w, n, is_horizontal);
    let after = select(e, s, is_horizontal);
    let towards_before = abs(before - m) >= abs(after - m);
    let side = select(after, before, towards_before);
    let gradient = max(abs(before - m), abs(after - m));
    var across = select(step_size.x, step_size.y, is_horizontal);
    if towards_before {
        across = -across;
    }
    let across_axis = select(vec2f(1.0, 0.0), vec2f(0.0, 1.0), is_horizontal);
    let along = select(vec2f(0.0, step_size.y), vec2f(step_size.x, 0.0), is_horizontal);
    // Walk along the edge, halfway between the pixel and its side, until
    // the luma leaves the edge's average by a quarter of its contrast.
    let average = 0.5 * (side + m);
    let threshold = 0.25 * gradient;
    let start = uv + across_axis * across * 0.5;
    var p1 = start - along;
    var p2 = start + along;
    var end1 = luma_between(p1) - average;
    var end2 = luma_between(p2) - average;
    var done1 = abs(end1) >= threshold;
    var done2 = abs(end2) >= threshold;
    let steps = array(1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0, 8.0, 8.0, 8.0);
    for (var i = 0; i < 10; i++) {
        if done1 && done2 {
            break;
        }
        if !done1 {
            p1 -= along * steps[i];
            end1 = luma_between(p1) - average;
            done1 = abs(end1) >= threshold;
        }
        if !done2 {
            p2 += along * steps[i];
            end2 = luma_between(p2) - average;
            done2 = abs(end2) >= threshold;
        }
    }
    let to1 = dot(uv - p1, along) / dot(along, along);
    let to2 = dot(p2 - uv, along) / dot(along, along);
    let nearer1 = to1 < to2;
    let shortest = min(to1, to2);
    // Only an end where the luma crosses the average the other way from
    // this pixel bounds the step this pixel belongs to.
    let end = select(end2, end1, nearer1);
    let crosses = (end < 0.0) != (m - average < 0.0);
    let offset = select(0.0, 0.5 - shortest / (to1 + to2), crosses);
    let blended = textureSampleLevel(
        picture,
        smooth_sampler,
        uv + across_axis * across * offset,
        0.0,
    ).rgb;
    return vec4f(blended, 1.0);
}
