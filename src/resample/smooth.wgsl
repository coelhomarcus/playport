// Nearest, bilinear, bicubic and Lanczos resampling. Each target pixel
// weighs the source pixels around its center: the nearest alone, two by two
// for bilinear, four by four with Catmull-Rom cubics, six by six with
// three-lobe Lanczos. Nearest comes here when FXAA ran first or when the
// picture is drawn smaller than its source.
//
// Drawn smaller, a target pixel covers more than one source pixel, and
// reading only the few nearest would skip the rest: thin lines and text
// vanish and shimmer as the picture moves. There each kernel widens to the
// pixels the target pixel covers, as supersampling does: nearest and
// bilinear average the area it covers, and bicubic and Lanczos stretch over
// it, keeping their sharpness.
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

// How far bicubic and Lanczos stretch, and the widest area averaged, in
// source pixels per target pixel. Beyond them the kernel stays this wide,
// which bounds the taps per pixel in a tiny window.
const MAX_STRETCH = 4.0;
const MAX_AREA = 32.0;

// A target pixel drawn from the `ratio` source pixels it covers along each
// axis, at least one of them more than one.
fn shrunk(center: vec2f, ratio: vec2f, kernel: u32) -> vec3f {
    var sum = vec3f(0.0);
    var total = 0.0;
    if kernel <= 1u {
        // The covered area; along an axis that is enlarged, bilinear keeps
        // its one-pixel tent and nearest its sharp edge.
        let width = min(select(max(ratio, vec2f(1.0)), ratio, kernel == 0u), vec2f(MAX_AREA));
        let low = center - width * 0.5;
        let high = center + width * 0.5;
        let first = vec2i(floor(low));
        let last = vec2i(ceil(high)) - 1;
        for (var y = first.y; y <= last.y; y++) {
            let wy = max(min(high.y, f32(y) + 1.0) - max(low.y, f32(y)), 0.0);
            for (var x = first.x; x <= last.x; x++) {
                let w = wy * max(min(high.x, f32(x) + 1.0) - max(low.x, f32(x)), 0.0);
                sum += texel(source, vec2i(x, y)) * w;
                total += w;
            }
        }
        return sum / max(total, 1e-6);
    }
    let stretch = clamp(ratio, vec2f(1.0), vec2f(MAX_STRETCH));
    let radius = select(2.0, 3.0, kernel == 3u) * stretch;
    // Relative to the centers of the source pixels.
    let p = center - 0.5;
    let first = vec2i(ceil(p - radius));
    let last = vec2i(floor(p + radius));
    for (var y = first.y; y <= last.y; y++) {
        let wy = weight((p.y - f32(y)) / stretch.y, kernel);
        for (var x = first.x; x <= last.x; x++) {
            let w = wy * weight((p.x - f32(x)) / stretch.x, kernel);
            sum += texel(source, vec2i(x, y)) * w;
            total += w;
        }
    }
    return clamp(sum / total, vec3f(0.0), vec3f(1.0));
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if outside(position.xy, settings.rect) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let size = vec2f(textureDimensions(source));
    let kernel = u32(settings.options.x);
    let center = source_position(position.xy, settings.rect, size);
    // Source pixels per target pixel.
    let ratio = size / settings.rect.zw;
    if any(ratio > vec2f(1.0)) {
        return finish(shrunk(center, ratio, kernel), settings);
    }
    if kernel == 0u {
        return finish(texel(source, vec2i(floor(center))), settings);
    }
    // Relative to the centers of the source pixels.
    let p = center - 0.5;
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
