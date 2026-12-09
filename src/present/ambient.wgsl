// Fills the bars beside the picture with a blurred, darker copy of it: the
// picture decoded into a tiny texture, spread over the window with a tent of
// smooth samples, and left out where the picture itself is.
@group(0) @binding(0) var small: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

struct Settings {
    // The picture in the window: left, top, width, height, in pixels.
    picture: vec4f,
    // Where the blurred copy lies: center x, y, then its width and height.
    cover: vec4f,
    // x: how bright the copy is, y: the tiny texture's width, z: its height.
    look: vec4f,
}
@group(0) @binding(2) var<uniform> settings: Settings;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let vertices = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(vertices[index], 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let picture = settings.picture;
    if all(position.xy >= picture.xy) && all(position.xy < picture.xy + picture.zw) {
        discard;
    }
    let uv = (position.xy - settings.cover.xy) / settings.cover.zw + 0.5;
    let texel = 1.0 / settings.look.yz;
    var color = vec3f(0.0);
    var total = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let weight = f32((2 - abs(x)) * (2 - abs(y)));
            let at = clamp(uv + vec2f(f32(x), f32(y)) * texel * 1.5, vec2f(0.0), vec2f(1.0));
            color += textureSampleLevel(small, smooth_sampler, at, 0.0).rgb * weight;
            total += weight;
        }
    }
    // Darker away from the picture, so it does not compete with it.
    let away = max(max(picture.x - position.x, position.x - (picture.x + picture.z)),
        max(picture.y - position.y, position.y - (picture.y + picture.w)));
    let fade = 1.0 - clamp(away / max(settings.cover.z, settings.cover.w), 0.0, 0.5);
    return vec4f(color / total * settings.look.x * fade, 1.0);
}
