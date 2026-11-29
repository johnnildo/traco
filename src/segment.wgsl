// Each instance is one tapered capsule; the quad around it is shaded with a distance field,
// which gives smooth width changes and anti-aliased edges without tessellation.

struct Globals {
    viewport: vec2<f32>,
    // Camera zoom: screen pixels per world unit.
    scale: f32,
    _pad: f32,
    // World -> screen: x' = m.x*x + m.z*y + t.x, y' = m.y*x + m.w*y + t.y
    m: vec4<f32>,
    t: vec2<f32>,
    _pad2: vec2<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct Instance {
    @location(0) p0: vec2<f32>,
    @location(1) p1: vec2<f32>,
    @location(2) r: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    // Position in the segment's frame: x along p0 -> p1, y across.
    @location(0) local: vec2<f32>,
    // (length, r0, r1, unused)
    @location(1) @interpolate(flat) seg: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vid: u32, inst: Instance) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
        vec2(0.0, -1.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    let c = corners[vid];
    // Everything below works in screen pixels, so the anti-aliasing stays one pixel wide.
    let lin = mat2x2<f32>(g.m.xy, g.m.zw);
    let p0 = lin * inst.p0 + g.t;
    let p1 = lin * inst.p1 + g.t;
    let r = inst.r * g.scale;
    let d = p1 - p0;
    let len = length(d);
    let dir = select(vec2(1.0, 0.0), d / len, len > 1e-4);
    let nrm = vec2(-dir.y, dir.x);
    let rmax = max(r.x, r.y) + 1.0; // +1 px for the anti-aliased edge
    let along = mix(-rmax, len + rmax, c.x);
    let across = c.y * rmax;
    let p = p0 + dir * along + nrm * across;

    var out: VOut;
    out.pos = vec4(p.x / g.viewport.x * 2.0 - 1.0, 1.0 - p.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.local = vec2(along, across);
    out.seg = vec4(len, r.x, r.y, 0.0);
    out.color = inst.color;
    return out;
}

// Inigo Quilez's uneven capsule, axis along +y from (0,0) radius r1 to (0,h) radius r2.
fn sd_uneven_capsule(p_in: vec2<f32>, r1: f32, r2: f32, h: f32) -> f32 {
    let p = vec2(abs(p_in.x), p_in.y);
    let b = (r1 - r2) / h;
    let a = sqrt(1.0 - b * b);
    let k = dot(p, vec2(-b, a));
    if (k < 0.0) {
        return length(p) - r1;
    }
    if (k > a * h) {
        return length(p - vec2(0.0, h)) - r2;
    }
    return dot(p, vec2(a, b)) - r1;
}

@fragment
fn fs(v: VOut) -> @location(0) vec4<f32> {
    let h = v.seg.x;
    let r0 = v.seg.y;
    let r1 = v.seg.z;
    let q = vec2(v.local.y, v.local.x);
    var d: f32;
    if (h <= abs(r0 - r1) + 1e-3) {
        // One end circle swallows the other (or a dot): the formula above is undefined.
        d = min(length(q) - r0, length(q - vec2(0.0, h)) - r1);
    } else {
        d = sd_uneven_capsule(q, r0, r1, h);
    }
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    if (coverage <= 0.0) {
        discard;
    }
    return v.color * coverage;
}
