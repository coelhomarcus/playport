// CRT simulation over the picture reduced to the simulated grid, in linear
// light, plus a blurred copy of it for halation. Written from the
// ideas in Timothy Lottes' public domain CRT shader: Gaussian beam profiles
// across and along each line, a phosphor mask in screen pixels, and barrel
// curvature.
struct Crt {
    // Picture rectangle in physical pixels: left, top, width, height.
    rect: vec4f,
    // Simulated columns and lines, how deep the scanline gaps are (0 to 1),
    // then unused.
    grid: vec4f,
    // Scanline hardness, pixel hardness, horizontal and vertical curvature.
    beam: vec4f,
    // Mask kind (0 none, 1 aperture grille, 2 slot mask), dark and light
    // levels, and the width of one phosphor stripe in pixels.
    mask: vec4f,
    // Brightness gain, glow, corner radius, and 1 to encode sRGB on output.
    finish: vec4f,
    // Vignette strength, then unused.
    look: vec4f,
    // Refreshes per frame for the rolling scan (1 when off), this refresh's
    // place in the cycle, then unused.
    scan: vec4f,
};
// One texel per simulated pixel, for this frame and the one before it.
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var previous: texture_2d<f32>;
@group(0) @binding(2) var halation: texture_2d<f32>;
@group(0) @binding(3) var smooth_sampler: sampler;
@group(0) @binding(4) var<uniform> crt: Crt;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

fn encode_srgb(linear: vec3f) -> vec3f {
    return select(
        linear * 12.92,
        1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055,
        linear > vec3f(0.0031308),
    );
}

// Rolls highlights off toward white instead of clipping, so bright phosphor
// stripes keep their scanline shape.
fn shoulder(color: vec3f) -> vec3f {
    let knee = 0.7;
    let over = max(color - knee, vec3f(0.0)) / (1.0 - knee);
    return select(color, knee + (1.0 - knee) * (1.0 - exp(-over)), color > vec3f(knee));
}

fn gauss(distance: f32, hardness: f32) -> f32 {
    return exp2(hardness * distance * distance);
}

// Barrel distortion of picture coordinates in 0..1.
fn warp(uv: vec2f) -> vec2f {
    let p = uv * 2.0 - 1.0;
    let bent = p * vec2f(1.0 + p.y * p.y * crt.beam.z, 1.0 + p.x * p.x * crt.beam.w);
    return bent * 0.5 + 0.5;
}

// One simulated pixel, `offset` cells away from the one under `uv`.
fn fetch(uv: vec2f, offset: vec2f, before: bool) -> vec3f {
    let cell = floor(uv * crt.grid.xy) + offset;
    if any(cell < vec2f(0.0)) || any(cell >= crt.grid.xy) {
        return vec3f(0.0);
    }
    if before {
        return textureLoad(previous, vec2i(cell), 0).rgb;
    }
    return textureLoad(picture, vec2i(cell), 0).rgb;
}

// Brighter lines are wider, as the beam spreads with more current.
fn scanline(distance: f32, color: vec3f) -> f32 {
    let peak = sqrt(clamp(max(color.r, max(color.g, color.b)), 0.0, 1.0));
    return gauss(distance, crt.beam.x * mix(1.25, 0.8, peak));
}

fn phosphors(position: vec2f) -> vec3f {
    let kind = u32(crt.mask.x);
    if kind == 0u {
        return vec3f(1.0);
    }
    let cell = vec2u(position / crt.mask.w);
    // The lit stripe of the triad. A select instead of writing mask[index],
    // which Direct3D's shader compiler rejects for a dynamic index.
    let lit = vec3u(cell.x % 3u) == vec3u(0u, 1u, 2u);
    var mask = select(vec3f(crt.mask.y), vec3f(crt.mask.z), lit);
    if kind == 2u {
        // Slot mask: each triad breaks every fourth row, staggered by half
        // a slot between neighbouring triads.
        let row = (cell.y + ((cell.x / 3u) % 2u) * 2u) % 4u;
        if row == 0u {
            mask = vec3f(crt.mask.y);
        }
    }
    return mask;
}

// The tube's light at a point, in linear light up to 1.
fn tube(uv: vec2f, position: vec2f, before: bool) -> vec3f {
    // Three by three simulated pixels around this point.
    let along = 0.5 - fract(uv * crt.grid.xy);
    let hardness = crt.beam.y;
    let wl = gauss(along.x - 1.0, hardness);
    let wc = gauss(along.x, hardness);
    let wr = gauss(along.x + 1.0, hardness);
    let total = wl + wc + wr;
    var beam = vec3f(0.0);
    for (var row = -1; row <= 1; row++) {
        let line = f32(row);
        let color = (fetch(uv, vec2f(-1.0, line), before) * wl
            + fetch(uv, vec2f(0.0, line), before) * wc
            + fetch(uv, vec2f(1.0, line), before) * wr) / total;
        // Without gaps, neighbouring lines blend into each other.
        let distance = along.y + line;
        let flat = max(0.0, 1.0 - abs(distance));
        beam += color * mix(flat, scanline(distance, color), crt.grid.z);
    }
    let glow = textureSampleLevel(halation, smooth_sampler, uv, 0.0).rgb;

    var color = beam * phosphors(position) * crt.finish.x + glow * crt.finish.y;

    // Darker edges, and rounded corners softened over one screen pixel.
    let from_center = (uv - 0.5) * 2.0;
    color *= 1.0 - crt.look.x * dot(from_center, from_center) * 0.5;
    let half_size = crt.rect.zw * 0.5;
    let radius = crt.finish.z * min(crt.rect.z, crt.rect.w);
    let corner = abs((uv - 0.5) * crt.rect.zw) - (half_size - radius);
    let outside = length(max(corner, vec2f(0.0))) + min(max(corner.x, corner.y), 0.0) - radius;
    color *= clamp(0.5 - outside, 0.0, 1.0);

    return shoulder(max(color, vec3f(0.0)));
}

// Light a phosphor gives off during one refresh. It emits at full strength
// from the moment the beam passes until its share of the cycle is used, so
// the refreshes of one cycle add up to the original brightness. `since` is
// the time from the beam passing to the start of this refresh, in refreshes.
fn emission(level: vec3f, since: f32, refreshes: f32) -> vec3f {
    let lit_until = level * refreshes;
    return clamp(min(vec3f(since + 1.0), lit_until) - max(since, 0.0), vec3f(0.0), vec3f(1.0));
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let flat_uv = (position.xy - crt.rect.xy) / crt.rect.zw;
    let uv = warp(flat_uv);
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    var color = tube(uv, position.xy, false);
    let refreshes = crt.scan.x;
    if refreshes > 1.0 {
        // The beam sweeps the picture top to bottom once per cycle. Above
        // it this frame glows; below it the previous frame fades out.
        let passed = uv.y * refreshes;
        let refresh = crt.scan.y;
        color = emission(color, refresh - passed, refreshes)
            + emission(tube(uv, position.xy, true), refresh + refreshes - passed, refreshes);
    }
    return vec4f(select(color, encode_srgb(color), crt.finish.w != 0.0), 1.0);
}
