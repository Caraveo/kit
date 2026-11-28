// Kit built-in shaders. Colors arrive in linear space; targets are sRGB.

struct Frame {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // xyz: direction the light travels
    light_dir: vec4<f32>,
    // rgb: color * intensity
    light_color: vec4<f32>,
    // x: lighting on, y: time, z: grid plane (0 = XZ, 1 = XY), w: grid fade distance
    params: vec4<f32>,
    inv_view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(3) @binding(0) var<storage, read> grass_heights: array<f32>;
@group(2) @binding(0) var shore_depth: texture_depth_multisampled_2d;

struct Push {
    model: mat4x4<f32>,
    color: vec4<f32>,
    // sprites: flip u and flip v; meshes: negative two-sided flag and alpha cutoff
    // z: selected, w: unlit
    extra: vec4<f32>,
    // roughness, metallic, imported surface flag (sprites: x = soft round dot, for particles)
    surface: vec4<f32>,
    emission: vec4<f32>,
};
var<immediate> pc: Push;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) extra: vec4<f32>,
    @location(5) @interpolate(flat) surface: vec4<f32>,
    @location(6) @interpolate(flat) emission: vec4<f32>,
};

const ACCENT: vec3<f32> = vec3<f32>(0.533, 0.396, 1.0);

@vertex
fn vs_mesh(v: VIn) -> VOut {
    var o: VOut;
    let w = pc.model * vec4<f32>(v.pos, 1.0);
    o.clip = frame.view_proj * w;
    o.world = w.xyz;
    o.normal = (pc.model * vec4<f32>(v.normal, 0.0)).xyz;
    var uv = v.uv;
    if (pc.extra.x > 0.5) { uv.x = 1.0 - uv.x; }
    if (pc.extra.y > 0.5) { uv.y = 1.0 - uv.y; }
    o.uv = uv;
    o.color = pc.color;
    o.extra = pc.extra;
    o.surface = pc.surface;
    o.emission = pc.emission;
    return o;
}

struct Instance {
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) color: vec4<f32>,
    @location(8) extra: vec4<f32>,
    @location(9) surface: vec4<f32>,
    @location(10) emission: vec4<f32>,
};

@vertex
fn vs_instanced(v: VIn, instance: Instance) -> VOut {
    let model = mat4x4<f32>(instance.m0, instance.m1, instance.m2, instance.m3);
    let w = model * vec4<f32>(v.pos, 1.0);
    var o: VOut;
    o.clip = frame.view_proj * w;
    o.world = w.xyz;
    o.normal = (model * vec4<f32>(v.normal, 0.0)).xyz;
    var uv = v.uv;
    if (instance.extra.x > 0.5) { uv.x = 1.0 - uv.x; }
    if (instance.extra.y > 0.5) { uv.y = 1.0 - uv.y; }
    o.uv = uv;
    o.color = instance.color;
    o.extra = instance.extra;
    o.surface = instance.surface;
    o.emission = instance.emission;
    return o;
}

fn water_vertex(vertex: u32, model: mat4x4<f32>, color: vec4<f32>, surface: vec4<f32>, emission: vec4<f32>) -> VOut {
    let cell = vertex / 6u;
    let corner = vertex % 6u;
    let xs = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    let zs = array<f32, 6>(1.0, 1.0, 0.0, 1.0, 0.0, 0.0);
    let uv = (vec2<f32>(f32(cell % 48u), f32(cell / 48u)) + vec2<f32>(xs[corner], zs[corner])) / 48.0;
    let base = (model * vec4<f32>(uv.x - 0.5, 0.0, uv.y - 0.5, 1.0)).xyz;
    let axis_x = model[0].xyz;
    let axis_z = model[2].xyz;
    let up = normalize(model[1].xyz);
    let time = frame.params.y * surface.y;
    let directions = array<vec2<f32>, 4>(
        vec2<f32>(0.83, 0.56), vec2<f32>(-0.42, 0.91),
        vec2<f32>(-0.95, -0.31), vec2<f32>(0.22, -0.98));
    let frequencies = array<f32, 4>(1.35, 2.4, 1.8, 3.1);
    let speeds = array<f32, 4>(1.2, -0.85, 0.67, -1.05);
    let weights = array<f32, 4>(0.38, 0.25, 0.22, 0.15);
    var height = 0.0;
    var slope = vec2<f32>(0.0);
    for (var n = 0u; n < 4u; n++) {
        let phase = dot(base.xz, directions[n]) * frequencies[n] + time * speeds[n];
        height += weights[n] * sin(phase);
        slope += weights[n] * frequencies[n] * cos(phase) * directions[n];
    }
    height *= surface.x;
    slope *= surface.x;
    let dx = axis_x + up * dot(slope, axis_x.xz);
    let dz = axis_z + up * dot(slope, axis_z.xz);
    let handedness = sign(dot(cross(axis_z, axis_x), up));
    let world = base + up * height;
    var o: VOut;
    o.clip = frame.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = normalize(cross(dz, dx) * handedness);
    o.uv = uv;
    o.color = color;
    o.extra = vec4<f32>(0.0);
    o.surface = surface;
    o.emission = emission;
    return o;
}

@vertex
fn vs_water(@builtin(vertex_index) vertex: u32) -> VOut {
    return water_vertex(vertex, pc.model, pc.color, pc.surface, pc.emission);
}

@vertex
fn vs_water_instanced(@builtin(vertex_index) vertex: u32, instance: Instance) -> VOut {
    let model = mat4x4<f32>(instance.m0, instance.m1, instance.m2, instance.m3);
    return water_vertex(vertex, model, instance.color, instance.surface, instance.emission);
}

@fragment
fn fs_water(i: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let normal = normalize(select(-i.normal, i.normal, front));
    let view = normalize(frame.camera_pos.xyz - i.world);
    let light = normalize(-frame.light_dir.xyz);
    let fresnel = pow(1.0 - clamp(abs(dot(normal, view)), 0.0, 1.0), 4.0);
    let time = frame.params.y * i.surface.y;
    let ripple_a = sin(dot(i.world.xz, vec2<f32>(3.1, 1.8)) + time * 1.7);
    let ripple_b = sin(dot(i.world.xz, vec2<f32>(-2.0, 4.0)) - time * 1.1);
    let ripple = (ripple_a + ripple_b) * 0.5;
    let shallow = vec3<f32>(0.025, 0.32, 0.36);
    let deep = vec3<f32>(0.015, 0.12, 0.19);
    var color = mix(deep, shallow, 0.55 + 0.25 * ripple);
    color = mix(color, vec3<f32>(0.30, 0.52, 0.63), fresnel * 0.65);
    let half_vector = normalize(light + view);
    let glint = pow(max(dot(normal, half_vector), 0.0), 160.0);
    color += frame.light_color.rgb * glint * (0.65 + 0.35 * ripple * ripple);
    let size = vec2<f32>(textureDimensions(shore_depth));
    let pixel = vec2<i32>(clamp(i.clip.xy, vec2<f32>(0.0), size - vec2<f32>(1.0)));
    let scene_depth = textureLoad(shore_depth, pixel, 0);
    if (scene_depth < 0.999999 && i.surface.z > 0.0 && i.surface.w > 0.0) {
        let ndc = (i.clip.xy / size) * 2.0 - vec2<f32>(1.0);
        let scene_h = frame.inv_view_proj * vec4<f32>(ndc, scene_depth, 1.0);
        let scene_world = scene_h.xyz / scene_h.w;
        let depth = abs(dot(scene_world - i.world, normal));
        let shallow = 1.0 - smoothstep(0.0, i.surface.z, depth);
        let foam = 1.0 - smoothstep(0.0, i.surface.z * 0.22, depth);
        let flecks = smoothstep(-0.3, 0.5, ripple_a * ripple_b + 0.15);
        color = mix(color, vec3<f32>(0.09, 0.48, 0.43), shallow * 0.45 * i.surface.w);
        color = mix(color, i.emission.rgb, foam * (0.65 + 0.35 * flecks) * i.surface.w);
    }
    return vec4<f32>(color, clamp(i.color.a + fresnel * (1.0 - i.color.a) * 0.35, 0.0, 1.0));
}

// Terrain grass is generated per instance: no per-blade objects or scripts.
@vertex
fn vs_terrain_grass(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VOut {
    let columns = u32(pc.extra.x);
    let rows = u32(pc.extra.y);
    let size = pc.extra.z;
    let resolution = u32(pc.extra.w);
    let col = instance % columns;
    let row = instance / columns;
    let seed = f32(instance);
    let jitter = vec2<f32>(fract(sin(seed * 12.9898 + 1.0) * 43758.5453),
                           fract(sin(seed * 78.233 + 2.0) * 12345.6789));
    let grid = (vec2<f32>(f32(col), f32(row)) + vec2<f32>(0.25) + jitter * 0.5)
        / vec2<f32>(f32(columns), f32(rows));
    let cell = grid * f32(resolution - 1u);
    let ix = min(u32(cell.x), resolution - 2u);
    let iz = min(u32(cell.y), resolution - 2u);
    let uv = cell - vec2<f32>(f32(ix), f32(iz));
    let h00 = grass_heights[iz * resolution + ix];
    let h10 = grass_heights[iz * resolution + ix + 1u];
    let h01 = grass_heights[(iz + 1u) * resolution + ix];
    let h11 = grass_heights[(iz + 1u) * resolution + ix + 1u];
    let cell_size = size / f32(resolution - 1u);
    var height: f32;
    var dx: f32;
    var dz: f32;
    if (uv.x + uv.y <= 1.0) {
        height = h00 + (h10 - h00) * uv.x + (h01 - h00) * uv.y;
        dx = h10 - h00;
        dz = h01 - h00;
    } else {
        height = h11 + (h01 - h11) * (1.0 - uv.x) + (h10 - h11) * (1.0 - uv.y);
        dx = h11 - h01;
        dz = h11 - h10;
    }
    let root = (pc.model * vec4<f32>((grid.x - 0.5) * size, height, (grid.y - 0.5) * size, 1.0)).xyz;
    let tangent_x = (pc.model * vec4<f32>(cell_size, dx, 0.0, 0.0)).xyz;
    let tangent_z = (pc.model * vec4<f32>(0.0, dz, cell_size, 0.0)).xyz;
    let determinant_sign = sign(dot(cross(pc.model[0].xyz, pc.model[1].xyz), pc.model[2].xyz));
    let up = normalize(cross(tangent_z, tangent_x) * determinant_sign);
    let base_right = normalize(tangent_x);
    let base_forward = normalize(cross(base_right, up));
    let card = vertex / 24u;
    let segment = (vertex % 24u) / 6u;
    let corner = vertex % 6u;
    let xs = array<f32, 6>(-0.5, 0.5, 0.5, -0.5, 0.5, -0.5);
    let ys = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let angle = jitter.x * 6.2831853 + f32(card) * 1.04719755;
    let right = base_right * cos(angle) + base_forward * sin(angle);
    let y = (f32(segment) + ys[corner]) * 0.25;
    let length = pc.surface.x * 1.1;
    let wave = sin(frame.params.y * 1.4 + grid.x * size * 1.3 + grid.y * size * 0.9)
        * 0.157 * clamp(pc.surface.x, 0.1, 3.0);
    let curve = (0.10 * clamp(pc.surface.x, 0.1, 3.0) + wave) * y * y * length;
    let world = root + right * xs[corner] + up * (y * length) + base_right * curve;
    var o: VOut;
    o.clip = frame.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = cross(right, up);
    o.uv = vec2<f32>(xs[corner] + 0.5, 1.0 - y);
    o.color = pc.color;
    o.extra = pc.extra;
    o.surface = pc.surface;
    o.emission = pc.emission;
    return o;
}

fn shade(base: vec3<f32>, n_in: vec3<f32>, world: vec3<f32>, extra: vec4<f32>, surface: vec4<f32>, emission: vec4<f32>) -> vec3<f32> {
    if (frame.params.x < 0.5 || extra.w > 0.5) {
        return base;
    }
    let n = normalize(n_in);
    let l = normalize(-frame.light_dir.xyz);
    let v = normalize(frame.camera_pos.xyz - world);
    let h = normalize(l + v);
    let diff = max(dot(n, l), 0.0);
    let spec = pow(max(dot(n, h), 0.0), 64.0) * 0.4;
    // Studio hemisphere: soft violet sky, dark floor.
    let sky = vec3<f32>(0.20, 0.17, 0.30);
    let ground = vec3<f32>(0.035, 0.03, 0.05);
    let ambient = mix(ground, sky, n.y * 0.5 + 0.5);
    let rim = pow(1.0 - max(dot(n, v), 0.0), 3.0) * 0.35 * ACCENT;
    if (surface.z > 0.5) {
        let roughness = clamp(surface.x, 0.0, 1.0);
        let metallic = clamp(surface.y, 0.0, 1.0);
        let highlight = pow(max(dot(n, h), 0.0), mix(128.0, 2.0, roughness));
        let reflectance = mix(vec3<f32>(0.04), base, metallic);
        return base * (ambient + (1.0 - metallic) * diff * frame.light_color.rgb)
            + highlight * reflectance * frame.light_color.rgb + emission.rgb;
    }
    return base * (ambient + diff * frame.light_color.rgb) + spec * frame.light_color.rgb + rim;
}

@fragment
fn fs_mesh(i: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (!front && i.extra.x >= 0.0) { discard; }
    let t = textureSample(tex, samp, i.uv) * i.color;
    if (t.a < -i.extra.y) { discard; }
    let normal = select(-i.normal, i.normal, front);
    var c = shade(t.rgb, normal, i.world, i.extra, i.surface, i.emission);
    if (i.extra.z > 0.5) {
        let v = normalize(frame.camera_pos.xyz - i.world);
        let f = pow(1.0 - abs(dot(normalize(i.normal), v)), 2.0);
        c = mix(c, ACCENT, 0.2 + 0.6 * f);
    }
    return vec4<f32>(c, t.a);
}

@fragment
fn fs_sprite(i: VOut) -> @location(0) vec4<f32> {
    var t = textureSample(tex, samp, i.uv) * i.color;
    if (i.surface.x > 0.5) {
        // Particles without a texture: a soft round dot.
        let d = length(i.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        t.a = t.a * (1.0 - smoothstep(0.55, 1.0, d));
    }
    if (t.a < 0.004) {
        discard;
    }
    var c = t.rgb + i.emission.rgb;
    if (i.extra.z > 0.5) {
        c = mix(c, ACCENT, 0.35);
    }
    return vec4<f32>(c, t.a);
}

fn grid_line(p: vec2<f32>, size: f32) -> f32 {
    let c = p / size;
    let d = max(fwidth(c), vec2<f32>(1e-5, 1e-5));
    let g = abs(fract(c - 0.5) - 0.5) / d;
    return 1.0 - min(min(g.x, g.y), 1.0);
}

@fragment
fn fs_grid(i: VOut) -> @location(0) vec4<f32> {
    var p = i.world.xz;
    if (frame.params.z > 0.5) {
        p = i.world.xy;
    }
    let minor = grid_line(p, 1.0);
    let major = grid_line(p, 10.0);
    let dist = length(i.world - frame.camera_pos.xyz);
    var fade = 1.0 - smoothstep(frame.params.w * 0.25, frame.params.w, dist);
    if (frame.params.z > 0.5) {
        fade = 1.0;
    }
    // Axis lines are a little brighter.
    let axis_w = fwidth(p) * 1.5;
    let axis = max(1.0 - smoothstep(0.0, axis_w.x, abs(p.x)), 1.0 - smoothstep(0.0, axis_w.y, abs(p.y)));
    let a = max(max(minor * 0.16, major * 0.32), axis * 0.5) * fade;
    let col = mix(vec3<f32>(0.30, 0.22, 0.55), ACCENT, axis);
    return vec4<f32>(col, a);
}

struct FOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> FOut {
    var o: FOut;
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    o.clip = vec4<f32>(uv * 2.0 - 1.0, 1.0, 1.0);
    o.uv = uv;
    return o;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(c, vec3<f32>(2.2, 2.2, 2.2));
}

// Dimension's stage: radial-gradient(ellipse at 50% 43%, #40345b, #201b30 50%, #151420 89%)
@fragment
fn fs_backdrop(i: FOut) -> @location(0) vec4<f32> {
    let center = vec2<f32>(0.5, 0.43);
    let radii = vec2<f32>(0.5, 0.57) * 1.41421;
    let t = length((i.uv - center) / radii);
    let c0 = vec3<f32>(64.0, 52.0, 91.0) / 255.0;
    let c1 = vec3<f32>(32.0, 27.0, 48.0) / 255.0;
    let c2 = vec3<f32>(21.0, 20.0, 32.0) / 255.0;
    var c = mix(c0, c1, smoothstep(0.0, 0.5, t));
    c = mix(c, c2, smoothstep(0.5, 0.89, t));
    return vec4<f32>(srgb_to_linear(c), 1.0);
}

// ---------------------------------------------------------------- terrain

struct TIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec3<f32>,
};

struct TOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
};

@vertex
fn vs_terrain(v: TIn) -> TOut {
    var o: TOut;
    let w = pc.model * vec4<f32>(v.pos, 1.0);
    o.clip = frame.view_proj * w;
    o.world = w.xyz;
    o.normal = (pc.model * vec4<f32>(v.normal, 0.0)).xyz;
    o.color = v.color;
    return o;
}

@fragment
fn fs_terrain(i: TOut) -> @location(0) vec4<f32> {
    var c = shade(i.color * pc.color.rgb, i.normal, i.world, pc.extra, pc.surface, pc.emission);
    if (pc.extra.z > 0.5) {
        c = mix(c, ACCENT, 0.12);
    }
    return vec4<f32>(c, 1.0);
}
