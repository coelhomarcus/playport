struct Video {
    // Top-left and size in physical pixels, including in cropped 1:1 mode.
    rect: vec4f,
    // Width, height, packing (0 NV12, 1 YUY2, 2 UYVY, 3 decoded RGBA, 4 P010), full range.
    sample_layout: vec4u,
    // Kr, Kb, automatic sRGB encoding, and HLG-to-PQ conversion.
    color: vec4f,
    // Visible source region: left, top, width and height in source pixels.
    crop: vec4f,
    // Brightness offset, contrast, saturation and gamma; 0, 1, 1, 1 is none.
    adjust: vec4f,
    // Deinterlacing (0 off, 1 blend, 2 bob, 3 adaptive), the field bob
    // shows, sharpen strength (0 is off), then HDR tone mapping: 0 is off,
    // the source's peak in cd/m² for PQ and the peak negated for HLG.
    field: vec4f,
    // Color LUT strength (0 to 1), its size, 1 when it is used, then unused.
    lut: vec4f,
    // The input range the LUT covers: its low and high ends per channel.
    lut_low: vec4f,
    lut_high: vec4f,
};
@group(0) @binding(0) var plane0: texture_2d<f32>;
@group(0) @binding(1) var plane1: texture_2d<f32>;
@group(0) @binding(2) var<uniform> video: Video;
@group(0) @binding(3) var lut_table: texture_3d<f32>;
@group(0) @binding(4) var lut_sampler: sampler;
// The planes of the frame before, kept for adaptive deinterlacing.
@group(0) @binding(5) var previous0: texture_2d<f32>;
@group(0) @binding(6) var previous1: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

fn inverse_srgb(rgb: vec3f) -> vec3f {
    return select(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb > vec3f(0.04045));
}

fn p010_code(lanes: vec2f) -> f32 {
    let bytes = vec2u(round(lanes * 255.0));
    return f32((bytes.x | (bytes.y << 8u)) >> 6u);
}

fn hlg_to_pq(hlg: vec3f) -> vec3f {
    let scene = select(
        hlg * hlg / 3.0,
        (exp((hlg - 0.55991073) / 0.17883277) + 0.28466892) / 12.0,
        hlg > vec3f(0.5),
    );
    // BT.2100 reference display: 1000 cd/m² peak, zero black, gamma 1.2.
    let luminance = dot(scene, vec3f(0.2627, 0.6780, 0.0593));
    let display = 0.1 * pow(luminance, 0.2) * scene;
    let lm = pow(display, vec3f(2610.0 / 16384.0));
    return pow((3424.0 / 4096.0 + 2413.0 / 128.0 * lm) /
        (1.0 + 2392.0 / 128.0 * lm), vec3f(2523.0 / 32.0));
}

// SDR white in cd/m², the reference white of BT.2408.
const SDR_WHITE = 203.0;

fn pq_code(nits: f32) -> f32 {
    let lm = pow(nits / 10000.0, 2610.0 / 16384.0);
    return pow((0.8359375 + 18.8515625 * lm) / (1.0 + 18.6875 * lm), 2523.0 / 32.0);
}

fn pq_nits(code: vec3f) -> vec3f {
    let root = pow(code, vec3f(32.0 / 2523.0));
    return 10000.0 * pow(
        max(root - 0.8359375, vec3f(0.0)) / (18.8515625 - 18.6875 * root),
        vec3f(16384.0 / 2610.0),
    );
}

// An HDR pixel, BT.2020 and PQ or HLG encoded, as gamma-encoded BT.709 SDR.
// The light is brought to BT.709 primaries, and its brightest channel goes
// through the BT.2390 roll-off in PQ space: light up to a knee below SDR
// white stays as it is and the rest, up to the source's peak, bends into
// the range left, so highlights keep their detail instead of clipping. All
// three channels scale by the same factor, which keeps the hue.
fn tone_mapped(encoded: vec3f) -> vec3f {
    let peak = max(abs(video.field.w), SDR_WHITE * 1.5);
    var nits: vec3f;
    if video.field.w > 0.0 {
        nits = pq_nits(encoded);
    } else {
        let scene = select(
            encoded * encoded / 3.0,
            (exp((encoded - 0.55991073) / 0.17883277) + 0.28466892) / 12.0,
            encoded > vec3f(0.5),
        );
        // The BT.2100 reference display at the chosen peak, gamma 1.2.
        let luminance = dot(scene, vec3f(0.2627, 0.6780, 0.0593));
        nits = peak * pow(max(luminance, 1e-6), 0.2) * scene;
    }
    var light = max(vec3f(
        dot(nits, vec3f(1.6605, -0.5876, -0.0728)),
        dot(nits, vec3f(-0.1246, 1.1329, -0.0083)),
        dot(nits, vec3f(-0.0182, -0.1006, 1.1187)),
    ), vec3f(0.0));
    let brightest = max(light.r, max(light.g, light.b));
    if brightest > 0.0 {
        let source_peak = pq_code(peak);
        let source = min(pq_code(brightest) / source_peak, 1.0);
        let limit = pq_code(SDR_WHITE) / source_peak;
        let knee = 1.5 * limit - 0.5;
        var mapped = source;
        if source > knee {
            let t = (source - knee) / (1.0 - knee);
            let t2 = t * t;
            let t3 = t2 * t;
            mapped = (2.0 * t3 - 3.0 * t2 + 1.0) * knee
                + (t3 - 2.0 * t2 + t) * (1.0 - knee)
                + (3.0 * t2 - 2.0 * t3) * limit;
        }
        light *= pq_nits(vec3f(mapped * source_peak)).x / brightest;
    }
    let sdr = clamp(light / SDR_WHITE, vec3f(0.0), vec3f(1.0));
    return select(sdr * 12.92, 1.055 * pow(sdr, vec3f(1.0 / 2.4)) - 0.055, sdr > vec3f(0.0031308));
}

// A texel of the first or second plane, of this frame or the one before.
fn load0(texel: vec2i, previous: bool) -> vec4f {
    if previous {
        return textureLoad(previous0, texel, 0);
    }
    return textureLoad(plane0, texel, 0);
}

fn load1(texel: vec2i, previous: bool) -> vec4f {
    if previous {
        return textureLoad(previous1, texel, 0);
    }
    return textureLoad(plane1, texel, 0);
}

// Gamma-encoded RGB of one source pixel, before the output transfer, from
// this frame or the one before.
fn sample(pixel: vec2i, previous: bool) -> vec3f {
    if video.sample_layout.z == 3u {
        return load0(pixel, previous).rgb;
    }
    var code: vec3f;
    var scale = 1.0;
    var full_max = 255.0;
    if video.sample_layout.z == 0u {
        code = vec3f(load0(pixel, previous).r, load1(pixel / 2, previous).rg) * 255.0;
    } else if video.sample_layout.z == 4u {
        let chroma = load1(pixel / 2, previous);
        code = vec3f(p010_code(load0(pixel, previous).rg), p010_code(chroma.rg), p010_code(chroma.ba));
        scale = 4.0;
        full_max = 1023.0;
    } else {
        let packed = load0(vec2i(pixel.x / 2, pixel.y), previous);
        let even = pixel.x % 2 == 0;
        if video.sample_layout.z == 1u {
            code = vec3f(select(packed.b, packed.r, even), packed.g, packed.a) * 255.0;
        } else {
            code = vec3f(select(packed.a, packed.g, even), packed.r, packed.b) * 255.0;
        }
    }
    let is_full = video.sample_layout.w == 1u;
    let y = select((code.x - 16.0 * scale) / (219.0 * scale), code.x / full_max, is_full);
    let uv_centered = (code.yz - 128.0 * scale) / select(224.0 * scale, full_max, is_full);
    let kr = video.color.x;
    let kb = video.color.y;
    let r = y + 2.0 * (1.0 - kr) * uv_centered.y;
    let b = y + 2.0 * (1.0 - kb) * uv_centered.x;
    let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
    let rgb = clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0));
    if video.field.w != 0.0 {
        return tone_mapped(rgb);
    }
    return rgb;
}

// The source pixel at a continuous position, deinterlaced when asked. The
// source pixels are read in a loop, which keeps a single copy of `sample`
// in the compiled shader: DX12's compiler takes over a second to build one
// that inlines it at every call.
fn deinterlaced(position: vec2f) -> vec3f {
    let last = vec2i(video.sample_layout.xy) - 1;
    let pixel = clamp(vec2i(floor(position)), vec2i(0), last);
    let mode = u32(video.field.x);
    // Taps 0 and 1 are mixed by `weight`; adaptive adds the woven pixel and
    // its neighbours above and below, in this frame (2 to 4) and the one
    // before (5 to 7).
    var at = array<vec2i, 8>();
    at[0] = pixel;
    at[1] = pixel;
    var weight = 0.0;
    var taps = 1;
    if mode == 1u {
        // Blend: this line and its partner from the other field.
        at[1] = clamp(vec2i(pixel.x, pixel.y ^ 1), vec2i(0), last);
        weight = 0.5;
        taps = 2;
    } else if mode >= 2u {
        // Bob: rebuild the frame from one field, between its two nearest lines.
        let field = f32(video.field.y);
        // The field's first and last lines.
        let first = min(i32(field), last.y);
        let final_line = max(last.y - ((last.y - first) & 1), first);
        // Above the field's first line, that line repeats.
        let along = max((position.y - 0.5 - field) * 0.5, 0.0);
        let line = floor(along);
        let above = clamp(i32(line * 2.0 + field), first, final_line);
        at[0] = vec2i(pixel.x, above);
        at[1] = vec2i(pixel.x, min(above + 2, final_line));
        weight = clamp(along - line, 0.0, 1.0);
        taps = 2;
        if mode == 3u {
            let up = vec2i(pixel.x, max(pixel.y - 1, 0));
            let down = vec2i(pixel.x, min(pixel.y + 1, last.y));
            at[2] = pixel;
            at[3] = up;
            at[4] = down;
            at[5] = pixel;
            at[6] = up;
            at[7] = down;
            taps = 8;
        }
    }
    var rgb = array<vec3f, 8>();
    for (var tap = 0; tap < taps; tap++) {
        rgb[tap] = sample(at[tap], tap >= 5);
    }
    let bob = mix(rgb[0], rgb[1], weight);
    if mode != 3u {
        return bob;
    }
    // Adaptive: where this line and the lines beside it match the frame
    // before, the picture stands still and both fields weave into full
    // detail; where they changed, it moves and bob keeps it free of combing.
    // The ramp starts above capture noise and blends, so edges do not flicker.
    let change = max(max(abs(rgb[2] - rgb[5]), abs(rgb[3] - rgb[6])), abs(rgb[4] - rgb[7]));
    let motion = smoothstep(0.025, 0.075, max(change.r, max(change.g, change.b)));
    return mix(rgb[2], bob, motion);
}

fn adjusted(rgb: vec3f) -> vec3f {
    let factors = video.adjust;
    if all(factors == vec4f(0.0, 1.0, 1.0, 1.0)) {
        return rgb;
    }
    var color = (rgb - 0.5) * factors.y + 0.5 + factors.x;
    let luma = dot(color, vec3f(video.color.x, 1.0 - video.color.x - video.color.y, video.color.y));
    color = mix(vec3f(luma), color, factors.z);
    color = clamp(color, vec3f(0.0), vec3f(1.0));
    return pow(color, vec3f(1.0 / factors.w));
}

// The source pixel sharpened by contrast-adaptive sharpening, after AMD's
// FidelityFX CAS: the center is pushed away from its four neighbours by a
// weight that shrinks where the 3 × 3 neighbourhood already spans most of
// the range, so soft detail gains the most and sharp edges and noise little.
// The result stays inside the neighbours' range, so edges gain no halo.
// The taps are read in a loop, for the reason `deinterlaced` gives.
fn sharpened(position: vec2f) -> vec3f {
    let sharpness = video.field.z;
    // The center, its four neighbours, then the four corners.
    let offsets = array(
        vec2f(0.0, 0.0), vec2f(-1.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, -1.0), vec2f(0.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0), vec2f(1.0, 1.0),
    );
    let taps = select(1, 9, sharpness > 0.0);
    var center = vec3f(0.0);
    var cross_sum = vec3f(0.0);
    var cross_low = vec3f(1.0);
    var cross_high = vec3f(0.0);
    var box_low = vec3f(1.0);
    var box_high = vec3f(0.0);
    for (var tap = 0; tap < taps; tap++) {
        let rgb = deinterlaced(position + offsets[tap]);
        if tap == 0 {
            center = rgb;
        } else if tap < 5 {
            cross_sum += rgb;
        }
        if tap < 5 {
            cross_low = min(cross_low, rgb);
            cross_high = max(cross_high, rgb);
        }
        box_low = min(box_low, rgb);
        box_high = max(box_high, rgb);
    }
    if taps == 1 {
        return center;
    }
    // Soft minimum and maximum: the cross's plus the whole square's, 0 to 2.
    let low = cross_low + box_low;
    let high = cross_high + box_high;
    // How far the neighbourhood is from black and white, relative to its
    // brightest pixel: the room left to sharpen.
    let room = sqrt(clamp(min(low, 2.0 - high) / max(high, vec3f(1e-5)), vec3f(0.0), vec3f(1.0)));
    let weight = room * (-1.0 / mix(8.0, 5.0, sharpness));
    let rgb = (cross_sum * weight + center) / (1.0 + 4.0 * weight);
    return clamp(rgb, cross_low, cross_high);
}

// The color through the 3D LUT, blended by its strength, as `graded` in
// `look.wgsl`. It comes after sharpening and the picture controls, and
// before the resampling method or the screen filter.
fn graded(rgb: vec3f) -> vec3f {
    if video.lut.z == 0.0 {
        return rgb;
    }
    let size = video.lut.y;
    let along = clamp((rgb - video.lut_low.rgb) / (video.lut_high.rgb - video.lut_low.rgb), vec3f(0.0), vec3f(1.0));
    let at = (along * (size - 1.0) + 0.5) / size;
    let color = textureSampleLevel(lut_table, lut_sampler, at, 0.0).rgb;
    return mix(rgb, color, video.lut.x);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = (position.xy - video.rect.xy) / video.rect.zw;
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    var rgb = graded(adjusted(sharpened(video.crop.xy + uv * video.crop.zw)));
    if video.sample_layout.z == 3u {
        return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
    }
    // Matching HDR surfaces consume encoded RGB directly.
    if video.color.w != 0.0 {
        return vec4f(hlg_to_pq(rgb), 1.0);
    }
    return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
}
