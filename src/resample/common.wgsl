// Shared by the resampling passes, which put it before their own code. The
// picture they read is gamma encoded, as the console sent it, and clamped
// to 0..1.
struct Settings {
    // Where the picture goes in the target: left, top, width and height in
    // pixels.
    rect: vec4f,
    // The smooth kernel (0 nearest, 1 bilinear, 2 bicubic, 3 Lanczos), 1 to decode sRGB
    // for an sRGB target, RCAS sharpening weight, then unused.
    options: vec4f,
};

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

// A texel, with the picture's edge repeating beyond it.
fn load(source: texture_2d<f32>, pixel: vec2i) -> vec4f {
    let last = vec2i(textureDimensions(source)) - 1;
    return textureLoad(source, clamp(pixel, vec2i(0), last), 0);
}

fn texel(source: texture_2d<f32>, pixel: vec2i) -> vec3f {
    return load(source, pixel).rgb;
}

fn code(source: texture_2d<u32>, pixel: vec2i) -> vec4u {
    let last = vec2i(textureDimensions(source)) - 1;
    return textureLoad(source, clamp(pixel, vec2i(0), last), 0);
}

// Whether a target pixel lies outside the picture, which stays black.
fn outside(position: vec2f, rect: vec4f) -> bool {
    return any(position < rect.xy) || any(position >= rect.xy + rect.zw);
}

// A target pixel's center in source pixels, for a source of `size`.
fn source_position(position: vec2f, rect: vec4f, size: vec2f) -> vec2f {
    return (position - rect.xy) / rect.zw * size;
}

// The output color: gamma encoded, or decoded for an sRGB target, which
// encodes it again.
fn finish(rgb: vec3f, settings: Settings) -> vec4f {
    let decoded = select(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb > vec3f(0.04045));
    return vec4f(select(rgb, decoded, settings.options.y != 0.0), 1.0);
}
