struct Video {
    // Top-left and size in physical pixels, including in cropped 1:1 mode.
    rect: vec4f,
    // Width, height, packing (0 NV12, 1 YUY2, 2 UYVY, 3 decoded RGBA, 4 P010), full range.
    sample_layout: vec4u,
    // Kr, Kb, automatic sRGB encoding, and HLG-to-PQ conversion.
    color: vec4f,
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

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = (position.xy - video.rect.xy) / video.rect.zw;
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let pixel = vec2i(uv * vec2f(video.sample_layout.xy));
    if video.sample_layout.z == 3u {
        let rgb = textureLoad(plane0, pixel, 0).rgb;
        return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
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
    // Matching HDR surfaces consume encoded RGB directly.
    let rgb = clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0));
    if video.color.w != 0.0 {
        return vec4f(hlg_to_pq(rgb), 1.0);
    }
    return vec4f(select(rgb, inverse_srgb(rgb), video.color.z != 0.0), 1.0);
}
