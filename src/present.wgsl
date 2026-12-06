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
};
@group(0) @binding(0) var plane0: texture_2d<f32>;
@group(0) @binding(1) var plane1: texture_2d<f32>;
@group(0) @binding(2) var<uniform> video: Video;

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

// The source pixel at a continuous position, deinterlaced when asked.
fn deinterlaced(position: vec2f) -> vec3f {
    let last = vec2i(video.sample_layout.xy) - 1;
    let pixel = clamp(vec2i(floor(position)), vec2i(0), last);
    let mode = u32(video.field.x);
    if mode == 1u {
        // Blend: this line and its partner from the other field.
        let partner = vec2i(pixel.x, pixel.y ^ 1);
        return (sample(pixel) + sample(clamp(partner, vec2i(0), last))) * 0.5;
    }
    if mode == 2u {
        // Bob: rebuild the frame from one field, between its two nearest lines.
        let field = f32(video.field.y);
        // The field's first and last lines.
        let first = min(i32(field), last.y);
        let final_line = max(last.y - ((last.y - first) & 1), first);
        // Above the field's first line, that line repeats.
        let along = max((position.y - 0.5 - field) * 0.5, 0.0);
        let line = floor(along);
        let above = clamp(i32(line * 2.0 + field), first, final_line);
        let below = min(above + 2, final_line);
        let weight = clamp(along - line, 0.0, 1.0);
        return mix(sample(vec2i(pixel.x, above)), sample(vec2i(pixel.x, below)), weight);
    }
    return sample(pixel);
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
fn sharpened(position: vec2f) -> vec3f {
    let center = deinterlaced(position);
    let strength = video.field.z;
    if strength <= 0.0 {
        return center;
    }
    let left = deinterlaced(position - vec2f(1.0, 0.0));
    let right = deinterlaced(position + vec2f(1.0, 0.0));
    let up = deinterlaced(position - vec2f(0.0, 1.0));
    let down = deinterlaced(position + vec2f(0.0, 1.0));
    let average = (left + right + up + down) * 0.25;
    let low = min(center, min(min(left, right), min(up, down)));
    let high = max(center, max(max(left, right), max(up, down)));
    return clamp(center + (center - average) * strength, low, high);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = (position.xy - video.rect.xy) / video.rect.zw;
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    var rgb = adjusted(sharpened(video.crop.xy + uv * video.crop.zw));
    if video.sample_layout.z == 3u {
        return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
    }
    // Matching HDR surfaces consume encoded RGB directly.
    if video.color.w != 0.0 {
        return vec4f(hlg_to_pq(rgb), 1.0);
    }
    return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
}
