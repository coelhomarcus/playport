// Separable Gaussian blur for the paused preview. The video is drawn into a
// quarter-size target, blurred there, then stretched over the window.
struct Blur {
    // Offset between taps in texture coordinates.
    step: vec2f,
    // Brightness applied to the result.
    gain: f32,
    unused: f32,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var<uniform> blur: Blur;

struct Varyings {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Varyings {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    let p = vertices[index];
    return Varyings(vec4f(p, 0.0, 1.0), vec2f(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5));
}

@fragment
fn fragment(input: Varyings) -> @location(0) vec4f {
    // A 9-tap kernel folded into 5 bilinear samples.
    let near = blur.step * 1.3846153846;
    let far = blur.step * 3.2307692308;
    var color = textureSample(source, smooth_sampler, input.uv) * 0.2270270270;
    color += (textureSample(source, smooth_sampler, input.uv + near)
        + textureSample(source, smooth_sampler, input.uv - near)) * 0.3162162162;
    color += (textureSample(source, smooth_sampler, input.uv + far)
        + textureSample(source, smooth_sampler, input.uv - far)) * 0.0702702703;
    return vec4f(color.rgb * blur.gain, 1.0);
}
