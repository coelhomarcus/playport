// Turns the picture drawn for a recording into the two planes of NV12:
// limited-range BT.709 luma at full size and chroma averaged over each
// 2 × 2 block.
@group(0) @binding(0) var picture: texture_2d<f32>;
// x is 1 when the picture holds linear light, from an sRGB target.
@group(0) @binding(1) var<uniform> settings: vec4f;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

fn encoded(pixel: vec2i) -> vec3f {
    let rgb = clamp(textureLoad(picture, pixel, 0).rgb, vec3f(0.0), vec3f(1.0));
    if settings.x == 0.0 {
        return rgb;
    }
    return select(rgb * 12.92, 1.055 * pow(rgb, vec3f(1.0 / 2.4)) - 0.055, rgb > vec3f(0.0031308));
}

fn luma_of(rgb: vec3f) -> f32 {
    return dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
}

@fragment
fn luma(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let y = luma_of(encoded(vec2i(position.xy)));
    return vec4f((16.0 + 219.0 * y) / 255.0, 0.0, 0.0, 1.0);
}

@fragment
fn chroma(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let base = vec2i(position.xy) * 2;
    let rgb = (encoded(base) + encoded(base + vec2i(1, 0)) + encoded(base + vec2i(0, 1))
        + encoded(base + vec2i(1, 1))) * 0.25;
    let y = luma_of(rgb);
    let cb = (rgb.b - y) / 1.8556;
    let cr = (rgb.r - y) / 1.5748;
    return vec4f((128.0 + 224.0 * cb) / 255.0, (128.0 + 224.0 * cr) / 255.0, 0.0, 1.0);
}
