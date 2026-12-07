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
    // Deinterlacing (0 off, 1 blend, 2 bob), the field bob shows, sharpen
    // strength (0 is off), then unused.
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

// Gamma-encoded RGB of one source pixel, before the output transfer.
fn sample(pixel: vec2i) -> vec3f {
    if video.sample_layout.z == 3u {
        return textureLoad(plane0, pixel, 0).rgb;
    }
    var code: vec3f;
    var scale = 1.0;
    var full_max = 255.0;
    if video.sample_layout.z == 0u {
        code = vec3f(textureLoad(plane0, pixel, 0).r, textureLoad(plane1, pixel / 2, 0).rg) * 255.0;
    } else if video.sample_layout.z == 4u {
        let chroma = textureLoad(plane1, pixel / 2, 0);
        code = vec3f(p010_code(textureLoad(plane0, pixel, 0).rg), p010_code(chroma.rg), p010_code(chroma.ba));
        scale = 4.0;
        full_max = 1023.0;
    } else {
        let packed = textureLoad(plane0, vec2i(pixel.x / 2, pixel.y), 0);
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
    return clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0));
}

// The source pixel at a continuous position, deinterlaced when asked. The
// one or two source pixels are read in a loop, which keeps a single copy of
// `sample` in the compiled shader: DX12's compiler takes over a second to
// build one that inlines it at every call.
fn deinterlaced(position: vec2f) -> vec3f {
    let last = vec2i(video.sample_layout.xy) - 1;
    let pixel = clamp(vec2i(floor(position)), vec2i(0), last);
    let mode = u32(video.field.x);
    var first_pixel = pixel;
    var second_pixel = pixel;
    var weight = 0.0;
    if mode == 1u {
        // Blend: this line and its partner from the other field.
        second_pixel = clamp(vec2i(pixel.x, pixel.y ^ 1), vec2i(0), last);
        weight = 0.5;
    } else if mode == 2u {
        // Bob: rebuild the frame from one field, between its two nearest lines.
        let field = f32(video.field.y);
        // The field's first and last lines.
        let first = min(i32(field), last.y);
        let final_line = max(last.y - ((last.y - first) & 1), first);
        // Above the field's first line, that line repeats.
        let along = max((position.y - 0.5 - field) * 0.5, 0.0);
        let line = floor(along);
        let above = clamp(i32(line * 2.0 + field), first, final_line);
        first_pixel = vec2i(pixel.x, above);
        second_pixel = vec2i(pixel.x, min(above + 2, final_line));
        weight = clamp(along - line, 0.0, 1.0);
    }
    let taps = select(1, 2, mode == 1u || mode == 2u);
    var rgb = vec3f(0.0);
    for (var tap = 0; tap < taps; tap++) {
        let second = tap == 1;
        rgb += sample(select(first_pixel, second_pixel, second)) * select(1.0 - weight, weight, second);
    }
    return rgb;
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

// The source pixel with its edges sharpened: the difference from its four
// neighbours is added back, held inside their range so edges gain no halo.
// The taps are read in a loop, for the reason `deinterlaced` gives.
fn sharpened(position: vec2f) -> vec3f {
    let strength = video.field.z;
    let offsets = array(vec2f(0.0, 0.0), vec2f(-1.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, -1.0), vec2f(0.0, 1.0));
    let taps = select(1, 5, strength > 0.0);
    var center = vec3f(0.0);
    var sum = vec3f(0.0);
    var low = vec3f(1.0);
    var high = vec3f(0.0);
    for (var tap = 0; tap < taps; tap++) {
        let rgb = deinterlaced(position + offsets[tap]);
        if tap == 0 {
            center = rgb;
        } else {
            sum += rgb;
        }
        low = min(low, rgb);
        high = max(high, rgb);
    }
    if taps == 1 {
        return center;
    }
    let average = sum * 0.25;
    return clamp(center + (center - average) * strength, low, high);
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
