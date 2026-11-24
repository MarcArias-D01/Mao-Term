// Instanced solid rectangles in pixel coordinates (origin top-left),
// optionally with antialiased rounded corners.

struct Globals {
    screen: vec4<f32>, // xy = surface size in pixels
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Position relative to the rectangle's center, in pixels.
    @location(1) local: vec2<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) radius: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) radius: f32,
) -> VsOut {
    // Triangle strip corners: (0,0) (1,0) (0,1) (1,1).
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = pos + corner * size;
    let ndc = vec2<f32>(p.x / globals.screen.x * 2.0 - 1.0, 1.0 - p.y / globals.screen.y * 2.0);
    var out: VsOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.color = color;
    out.local = (corner - vec2<f32>(0.5, 0.5)) * size;
    out.half_size = size * 0.5;
    out.radius = min(radius, min(size.x, size.y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (in.radius <= 0.0) {
        return in.color;
    }
    // Signed distance to a rounded box; one pixel of antialiasing.
    let q = abs(in.local) - in.half_size + vec2<f32>(in.radius, in.radius);
    let d = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - in.radius;
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
