// Nearest, bilinear, bicubic and Lanczos resampling. Each target pixel
// weighs the source pixels around its center: the nearest alone, two by two
// for bilinear, four by four with Catmull-Rom cubics, six by six with
// three-lobe Lanczos. Nearest comes here only when FXAA ran first.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> settings: Settings;

const PI = 3.14159265;

// Catmull-Rom: the cubic through each sample with Keys' a = -0.5.
fn cubic(x: f32) -> f32 {
    let a = abs(x);
    if a < 1.0 {
        return (1.5 * a - 2.5) * a * a + 1.0;
    }
    if a < 2.0 {
        return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    }
    return 0.0;
}

// sinc(x) windowed by sinc(x / 3).
fn lanczos(x: f32) -> f32 {
    let a = abs(x);
    if a < 1e-5 {
        return 1.0;
    }
    if a >= 3.0 {
        return 0.0;
    }
    let p = PI * a;
    return 3.0 * sin(p) * sin(p / 3.0) / (p * p);
}

fn weight(x: f32, kernel: u32) -> f32 {
    if kernel == 2u {
        return cubic(x);
    }
    return lanczos(x);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if outside(position.xy, settings.rect) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let size = vec2f(textureDimensions(source));
    let kernel = u32(settings.options.x);
    if kernel == 0u {
        let nearest = vec2i(floor(source_position(position.xy, settings.rect, size)));
        return finish(texel(source, nearest), settings);
    }
    // Relative to the centers of the source pixels.
    let p = source_position(position.xy, settings.rect, size) - 0.5;
    let base = floor(p);
    let f = p - base;
    let origin = vec2i(base);
    if kernel == 1u {
        let top = mix(texel(source, origin), texel(source, origin + vec2i(1, 0)), f.x);
        let bottom = mix(texel(source, origin + vec2i(0, 1)), texel(source, origin + vec2i(1, 1)), f.x);
        return finish(mix(top, bottom, f.y), settings);
    }
    let radius = select(2, 3, kernel == 3u);
    var sum = vec3f(0.0);
    var total = 0.0;
    for (var y = 1 - radius; y <= radius; y++) {
        let wy = weight(f.y - f32(y), kernel);
        for (var x = 1 - radius; x <= radius; x++) {
            let w = wy * weight(f.x - f32(x), kernel);
            sum += texel(source, origin + vec2i(x, y)) * w;
            total += w;
        }
    }
    return finish(clamp(sum / total, vec3f(0.0), vec3f(1.0)), settings);
}
