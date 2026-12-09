// The color LUT over a picture a screen filter already drew: each pixel of
// `picture` graded as `graded` in `present.wgsl` does it in the decode pass.
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var lut_table: texture_3d<f32>;
@group(0) @binding(2) var lut_sampler: sampler;

struct Settings {
    // Strength, table size, unused, and 1 when the picture is linear light
    // from an sRGB target.
    lut: vec4f,
    low: vec4f,
    high: vec4f,
}
@group(0) @binding(3) var<uniform> settings: Settings;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

fn srgb_encode(rgb: vec3f) -> vec3f {
    return select(rgb * 12.92, 1.055 * pow(rgb, vec3f(1.0 / 2.4)) - 0.055, rgb > vec3f(0.0031308));
}

fn srgb_decode(rgb: vec3f) -> vec3f {
    return select(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb > vec3f(0.04045));
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let texel = textureLoad(picture, vec2i(position.xy), 0);
    var rgb = clamp(texel.rgb, vec3f(0.0), vec3f(1.0));
    let linear = settings.lut.w != 0.0;
    if linear {
        rgb = srgb_encode(rgb);
    }
    let size = settings.lut.y;
    let along = clamp((rgb - settings.low.rgb) / (settings.high.rgb - settings.low.rgb), vec3f(0.0), vec3f(1.0));
    let at = (along * (size - 1.0) + 0.5) / size;
    var color = mix(rgb, textureSampleLevel(lut_table, lut_sampler, at, 0.0).rgb, settings.lut.x);
    if linear {
        color = srgb_decode(color);
    }
    return vec4f(color, texel.a);
}
