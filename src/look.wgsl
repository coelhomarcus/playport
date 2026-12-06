// The filters that draw the game's own pixels: `grade` treats the color of
// the picture decoded at one texel per game pixel, through a 3D LUT, an
// artistic style and the screen's own color, and keeps a share of the
// previous frame; `draw` draws those pixels into the window with the grid
// of an LCD between them. Colors between the passes are linear light.
struct Look {
    // Picture rectangle in the target: left, top, width, height.
    rect: vec4f,
    // Columns and lines, how strongly the grid shows (0 to 1), and the
    // width of its lines in parts of a pixel.
    grid: vec4f,
    // Screen (0 none, 1 Game Boy, 2 Pocket, 3 Color, 4 Advance, 5 generic
    // LCD), color strength (0 to 1), contrast (1 is none), and the share of
    // the previous frame kept.
    screen: vec4f,
    // 1 for RGB subpixels, 1 when the target encodes sRGB itself, 1 to
    // ignore the previous frame, 1 for four shades.
    options: vec4f,
    // The unlit panel's color, gamma encoded, and 1 when the grid shows it
    // instead of darkness.
    background: vec4f,
    // Four shades, dark to light, gamma encoded.
    shades: array<vec4f, 4>,
    // LUT strength (0 to 1), its size, 1 when it is used, then unused.
    lut: vec4f,
    // The input range the LUT covers: its low and high ends per channel.
    lut_low: vec4f,
    lut_high: vec4f,
    // Artistic style (0 none, 1 cartoon, 2 posterize, 3 palette, 4 dither,
    // 5 monochrome), tones per channel, outline strength, and how far a
    // palette dither spreads.
    art: vec4f,
    // The monochrome color, gamma encoded.
    tint: vec4f,
    // Colors in `palette`, the dither pattern's size, then unused.
    palette_size: vec4f,
    // The limited palette, gamma encoded.
    palette: array<vec4f, 16>,
};
@group(0) @binding(0) var decoded: texture_2d<f32>;
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var<uniform> look: Look;
@group(0) @binding(3) var picture: texture_2d<f32>;
@group(0) @binding(4) var table: texture_3d<f32>;
@group(0) @binding(5) var smooth_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

fn to_linear(encoded: vec3f) -> vec3f {
    let rgb = clamp(encoded, vec3f(0.0), vec3f(1.0));
    return select(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb > vec3f(0.04045));
}

fn to_gamma(linear: vec3f) -> vec3f {
    let rgb = clamp(linear, vec3f(0.0), vec3f(1.0));
    return select(rgb * 12.92, 1.055 * pow(rgb, vec3f(1.0 / 2.4)) - 0.055, rgb > vec3f(0.0031308));
}

fn luma(rgb: vec3f) -> f32 {
    return dot(rgb, vec3f(0.299, 0.587, 0.114));
}

// The screen's shade for a brightness from 0 to 1: one of the four, or a
// smooth ramp through them.
fn shade(level: f32) -> vec3f {
    let clamped = clamp(level, 0.0, 1.0);
    if look.options.w != 0.0 {
        return look.shades[u32(min(floor(clamped * 4.0), 3.0))].rgb;
    }
    let along = clamped * 3.0;
    let index = u32(min(floor(along), 2.0));
    return mix(look.shades[index].rgb, look.shades[index + 1u].rgb, along - f32(index));
}

// The Advance's panel: a darker response and channels that bleed into
// each other. Rows: red, green, blue; each sums to one, so gray stays gray.
const ADVANCE = mat3x3f(
    vec3f(0.82, 0.10, 0.12),
    vec3f(0.24, 0.70, 0.16),
    vec3f(-0.06, 0.20, 0.72),
);

// The screen's color treatment, gamma encoded in and out.
fn screen_color(rgb: vec3f) -> vec3f {
    let kind = u32(look.screen.x);
    let strength = look.screen.y;
    let contrast = look.screen.z;
    if kind == 1u || kind == 2u {
        // Contrast moves the shades toward or away from the unlit panel.
        let shaded = mix(rgb, shade(luma(rgb)), strength);
        return clamp(mix(look.background.rgb, shaded, contrast), vec3f(0.0), vec3f(1.0));
    }
    var treated = rgb;
    if kind == 3u {
        // The Color's panel mixes neighbouring channels and washes color
        // out, with the channel mix emulators publish for it.
        let washed = vec3f(
            dot(rgb, vec3f(13.0, 2.0, 1.0)) / 16.0,
            dot(rgb, vec3f(0.0, 3.0, 1.0)) / 4.0,
            dot(rgb, vec3f(3.0, 2.0, 11.0)) / 16.0,
        );
        treated = mix(rgb, washed, strength);
    } else if kind == 4u {
        let panel = ADVANCE * pow(rgb, vec3f(3.2)) * 0.96;
        treated = mix(rgb, pow(clamp(panel, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2)), strength);
    }
    return clamp((treated - 0.5) * contrast + 0.5, vec3f(0.0), vec3f(1.0));
}

// The color through the 3D LUT, blended by its strength. The table holds
// red along x, green along y and blue along z, with texel centres on its
// grid points.
fn graded(rgb: vec3f) -> vec3f {
    if look.lut.z == 0.0 {
        return rgb;
    }
    let size = look.lut.y;
    let along = clamp((rgb - look.lut_low.rgb) / (look.lut_high.rgb - look.lut_low.rgb), vec3f(0.0), vec3f(1.0));
    let at = (along * (size - 1.0) + 0.5) / size;
    let color = textureSampleLevel(table, smooth_sampler, at, 0.0).rgb;
    return mix(rgb, color, look.lut.x);
}

// The ordered dither threshold of a pixel, from 0 to 1, in a Bayer matrix
// `size` pixels a side. Each bit of the position adds a digit of the 2 × 2
// matrix, the lowest bits the most significant.
fn bayer(cell: vec2i, size: u32) -> f32 {
    let at = vec2u(cell) % size;
    var value = 0u;
    for (var bit = 1u; bit < size; bit *= 2u) {
        let x = u32((at.x & bit) != 0u);
        let y = u32((at.y & bit) != 0u);
        value = value * 4u + (((x ^ y) << 1u) | y);
    }
    return (f32(value) + 0.5) / f32(size * size);
}

// Each channel rounded to `levels` tones, moved by `offset` before it is
// rounded down: 0.5 rounds to the nearest tone, a dither threshold picks
// between the two nearest.
fn quantize(rgb: vec3f, levels: f32, offset: f32) -> vec3f {
    let steps = levels - 1.0;
    return clamp(floor(rgb * steps + offset), vec3f(0.0), vec3f(steps)) / steps;
}

// The palette color nearest to `rgb`, weighting green most, as the eye
// does.
fn nearest(rgb: vec3f) -> vec3f {
    var best = look.palette[0].rgb;
    var best_distance = 1e9;
    let count = u32(look.palette_size.x);
    for (var index = 0u; index < count; index++) {
        let color = look.palette[index].rgb;
        let difference = (rgb - color) * vec3f(0.30, 0.59, 0.11);
        let distance = dot(difference, rgb - color);
        if distance < best_distance {
            best_distance = distance;
            best = color;
        }
    }
    return best;
}

// The brightness of the game pixel `offset` from `cell`, held inside the
// picture.
fn level(cell: vec2i, offset: vec2i) -> f32 {
    let last = vec2i(textureDimensions(decoded)) - 1;
    let rgb = textureLoad(decoded, clamp(cell + offset, vec2i(0), last), 0).rgb;
    return luma(clamp(rgb, vec3f(0.0), vec3f(1.0)));
}

// How much brightness changes around a game pixel: a Sobel filter over the
// three by three pixels around it.
fn edge(cell: vec2i) -> f32 {
    let top_left = level(cell, vec2i(-1, -1));
    let top = level(cell, vec2i(0, -1));
    let top_right = level(cell, vec2i(1, -1));
    let left = level(cell, vec2i(-1, 0));
    let right = level(cell, vec2i(1, 0));
    let bottom_left = level(cell, vec2i(-1, 1));
    let bottom = level(cell, vec2i(0, 1));
    let bottom_right = level(cell, vec2i(1, 1));
    let x = top_right + 2.0 * right + bottom_right - top_left - 2.0 * left - bottom_left;
    let y = bottom_left + 2.0 * bottom + bottom_right - top_left - 2.0 * top - top_right;
    return length(vec2f(x, y));
}

// The artistic style's color, gamma encoded in and out.
fn styled(rgb: vec3f, cell: vec2i) -> vec3f {
    let style = u32(look.art.x);
    let levels = look.art.y;
    if style == 1u {
        // Flat color, darkened along the edges it finds.
        let outline = smoothstep(0.15, 0.45, edge(cell)) * look.art.z;
        return quantize(rgb, levels, 0.5) * (1.0 - outline);
    }
    if style == 2u {
        return quantize(rgb, levels, 0.5);
    }
    let threshold = bayer(cell, u32(look.palette_size.y));
    if style == 3u {
        return nearest(clamp(rgb + (threshold - 0.5) * look.art.w, vec3f(0.0), vec3f(1.0)));
    }
    if style == 4u {
        return quantize(rgb, levels, threshold);
    }
    if style == 5u {
        return look.tint.rgb * luma(rgb);
    }
    return rgb;
}

@fragment
fn grade(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let cell = vec2i(floor(position.xy));
    let rgb = clamp(textureLoad(decoded, cell, 0).rgb, vec3f(0.0), vec3f(1.0));
    var color = to_linear(screen_color(styled(graded(rgb), cell)));
    // A slow panel keeps part of what it showed before.
    let keep = select(look.screen.w, 0.0, look.options.z != 0.0);
    if keep > 0.0 {
        color = mix(color, textureLoad(history, cell, 0).rgb, keep);
    }
    return vec4f(color, 1.0);
}

// The share of a screen pixel spanning `footprint` around `at` that falls
// inside `low` to `high`, all in parts of a game pixel.
fn overlap(at: f32, footprint: f32, low: f32, high: f32) -> f32 {
    let half = footprint * 0.5;
    return clamp(min(at + half, high) - max(at - half, low), 0.0, footprint) / footprint;
}

@fragment
fn draw(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = (position.xy - look.rect.xy) / look.rect.zw;
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let grid = look.grid.xy;
    let at = uv * grid;
    let cell = min(vec2i(floor(at)), vec2i(grid) - 1);
    var color = textureLoad(picture, cell, 0).rgb;
    let inside = fract(at);
    // Game pixels per screen pixel, and screen pixels per game pixel.
    let footprint = grid / look.rect.zw;
    let size = min(look.rect.z / grid.x, look.rect.w / grid.y);

    // The grid fades out where game pixels are too small to show it
    // without moiré.
    let strength = look.grid.z * clamp((size - 2.0) * 0.5, 0.0, 1.0);
    if strength > 0.0 {
        // Lines of the grid's width centred on each pixel's edges.
        let edge = min(inside, 1.0 - inside);
        let half = look.grid.w * 0.5;
        let gap_x = overlap(edge.x, footprint.x, -half, half);
        let gap_y = overlap(edge.y, footprint.y, -half, half);
        let lit = mix(1.0, (1.0 - gap_x) * (1.0 - gap_y), strength);
        if look.background.w != 0.0 {
            // Between the dark pixels shows the pale, unlit panel.
            color = mix(to_linear(look.background.rgb), color, lit);
        } else {
            color *= lit;
        }
    }
    // Red, green and blue stripes need three screen pixels or more each.
    let stripes = look.options.x * clamp((size - 4.0) * 0.25, 0.0, 1.0);
    if stripes > 0.0 {
        let lit = vec3f(
            overlap(inside.x, footprint.x, 0.0, 1.0 / 3.0),
            overlap(inside.x, footprint.x, 1.0 / 3.0, 2.0 / 3.0),
            overlap(inside.x, footprint.x, 2.0 / 3.0, 1.0),
        );
        // The other two colors still glow a little through each stripe;
        // the gain keeps the average brightness.
        color *= mix(vec3f(1.0), mix(vec3f(0.35), vec3f(1.0), lit) * 1.6, stripes);
    }
    color = clamp(color, vec3f(0.0), vec3f(1.0));
    return vec4f(select(to_gamma(color), color, look.options.y != 0.0), 1.0);
}
