// Reduces the linear-light picture to the simulated grid, one output pixel
// per simulated pixel, and models the bandwidth of the video connection.
struct Signal {
    // Simulated columns and lines, the connection (0 RGB, 1 S-Video,
    // 2 composite), then unused.
    grid: vec4f,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var<uniform> signal: Signal;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

// The source averaged over one simulated pixel. Four bilinear taps cover up
// to four by four source pixels.
fn area(cell: vec2f) -> vec3f {
    var sum = vec3f(0.0);
    for (var i = 0; i < 4; i++) {
        let offset = vec2f(f32(i % 2), f32(i / 2)) * 0.5 + 0.25;
        sum += textureSampleLevel(source, smooth_sampler, (cell + offset) / signal.grid.xy, 0.0).rgb;
    }
    return sum * 0.25;
}

// NTSC filtered gamma-encoded signals, so the conversion uses gamma 2.2.
const TO_YIQ = mat3x3f(
    vec3f(0.299, 0.596, 0.211),
    vec3f(0.587, -0.274, -0.523),
    vec3f(0.114, -0.322, 0.312),
);
const TO_RGB = mat3x3f(
    vec3f(1.0, 1.0, 1.0),
    vec3f(0.956, -0.272, -1.106),
    vec3f(0.621, -0.647, 1.703),
);

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let cell = floor(position.xy);
    let kind = u32(signal.grid.z);
    if kind == 0u {
        return vec4f(area(cell), 1.0);
    }
    // Gaussian widths in simulated pixels: composite blurs both more.
    let composite = kind == 2u;
    let luma_width = select(0.35, 0.6, composite);
    let chroma_width = select(1.2, 2.4, composite);
    var luma = 0.0;
    var luma_total = 0.0;
    var chroma = vec2f(0.0);
    var chroma_total = 0.0;
    for (var i = -5; i <= 5; i++) {
        let x = f32(i);
        let yiq = TO_YIQ * pow(area(cell + vec2f(x, 0.0)), vec3f(1.0 / 2.2));
        let wl = exp(-0.5 * x * x / (luma_width * luma_width));
        let wc = exp(-0.5 * x * x / (chroma_width * chroma_width));
        luma += yiq.x * wl;
        luma_total += wl;
        chroma += yiq.yz * wc;
        chroma_total += wc;
    }
    let rgb = TO_RGB * vec3f(luma / luma_total, chroma / chroma_total);
    return vec4f(pow(max(rgb, vec3f(0.0)), vec3f(2.2)), 1.0);
}
