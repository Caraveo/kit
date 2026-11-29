// Kit built-in shaders. Colors arrive in linear space; targets are sRGB.
/* RAY_QUERY_ENABLE */

struct ExtraLight {
    position_range: vec4<f32>,
    direction_outer: vec4<f32>,
    color_kind: vec4<f32>,
    shadow_params: vec4<f32>,
};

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
    lights: array<ExtraLight, 8>,
    shadow_view_proj: mat4x4<f32>,
    sky_top: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_bottom: vec4<f32>,
    sky_sun: vec4<f32>,
    ray_flags: vec4<f32>,
    volumetric_flags: vec4<f32>,
    // Stencil shadow volumes (kit_shadow). x: shadow mask valid, y: primary
    // light's mask channel (< 0: none), z: primary light's receiver layers.
    // Extra lights keep their channel and layers in shadow_params.zw.
    volume: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var shadow_depth: texture_depth_2d;
/* RAY_QUERY_TLAS */
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(3) @binding(0) var<storage, read> grass_heights: array<f32>;
@group(2) @binding(0) var shore_depth: texture_depth_multisampled_2d;
@group(2) @binding(1) var water_radiance: texture_2d<f32>;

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

fn water_wave(position: vec2<f32>, time: f32) -> vec3<f32> {
    // Broad swells carry the mesh; avoid short waves the grid cannot resolve.
    let directions = array<vec2<f32>, 3>(
        vec2<f32>(0.94, 0.34), vec2<f32>(0.53, 0.85), vec2<f32>(0.99, -0.14));
    let frequencies = array<f32, 3>(0.49, 0.82, 1.13);
    let speeds = array<f32, 3>(-0.85, -0.57, -1.06);
    let weights = array<f32, 3>(0.62, 0.27, 0.11);
    var height = 0.0;
    var slope = vec2<f32>(0.0);
    for (var n = 0u; n < 3u; n++) {
        let phase = dot(position, directions[n]) * frequencies[n] + time * speeds[n];
        height += weights[n] * sin(phase);
        slope += weights[n] * frequencies[n] * cos(phase) * directions[n];
    }
    return vec3<f32>(height, slope);
}

fn water_vertex(vertex: u32, model: mat4x4<f32>, color: vec4<f32>, surface: vec4<f32>, emission: vec4<f32>) -> VOut {
    let cell = vertex / 6u;
    let corner = vertex % 6u;
    let xs = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    let zs = array<f32, 6>(1.0, 1.0, 0.0, 1.0, 0.0, 0.0);
    let uv = (vec2<f32>(f32(cell % 48u), f32(cell / 48u)) + vec2<f32>(xs[corner], zs[corner])) / 48.0;
    let base = (model * vec4<f32>(uv.x - 0.5, 0.0, uv.y - 0.5, 1.0)).xyz;
    let up = normalize(model[1].xyz);
    let time = frame.params.y * surface.y;
    let height = water_wave(base.xz, time).x * surface.x;
    let world = base + up * height;
    var o: VOut;
    o.clip = frame.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = up;
    o.uv = uv;
    o.color = color;
    o.extra = vec4<f32>(up, height);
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
fn fs_water(i: VOut) -> @location(0) vec4<f32> {
    let up = normalize(i.extra.xyz);
    let base = i.world - up * i.extra.w;
    let time = frame.params.y * i.surface.y;
    let slope = water_wave(base.xz, time).yz * i.surface.x;
    let gradient = vec3<f32>(slope.x, 0.0, slope.y);
    let normal = normalize(up - 0.65 * (gradient - up * dot(up, gradient)));
    let view = normalize(frame.camera_pos.xyz - i.world);
    let light = normalize(-frame.light_dir.xyz);
    let fresnel = pow(1.0 - clamp(abs(dot(normal, view)), 0.0, 1.0), 4.0);
    let deep = vec3<f32>(0.018, 0.16, 0.23);
    var color = mix(deep, vec3<f32>(0.24, 0.45, 0.58), fresnel * 0.6);
    let halfway = light + view;
    let half_vector = halfway / max(length(halfway), 0.0001);
    let glint = pow(max(dot(normal, half_vector), 0.0), 72.0);
    color += frame.light_color.rgb * glint * 0.18;
    // Two moving interference fields approximate the focused light pattern
    // under animated waves. This is intentionally local to the water pass so
    // the raster fallback gains the same caustic motion without extra passes.
    let caustic_uv = base.xz * 1.7 + vec2<f32>(time * 0.23, -time * 0.17);
    let c0 = sin(dot(caustic_uv, vec2<f32>(1.0, 1.37)) + sin(time * 0.8));
    let c1 = sin(dot(caustic_uv.yx, vec2<f32>(1.71, 0.83)) - time * 0.6);
    let caustic = pow(clamp(0.5 + 0.5 * c0 * c1, 0.0, 1.0), 3.0);
    color += frame.light_color.rgb * caustic * 0.06 * max(dot(normal, light), 0.0);
    let size = vec2<f32>(textureDimensions(shore_depth));
    let pixel = vec2<i32>(clamp(i.clip.xy, vec2<f32>(0.0), size - vec2<f32>(1.0)));
    if (i.emission.a > 0.5) {
        let radiance_size = vec2<f32>(textureDimensions(water_radiance));
        let radiance_pixel = vec2<i32>(clamp(i.clip.xy / size * radiance_size, vec2<f32>(0.0), radiance_size - vec2<f32>(1.0)));
        let reflection = textureLoad(water_radiance, radiance_pixel, 0).rgb;
        color = mix(color, reflection, fresnel);
    }
    let scene_depth = textureLoad(shore_depth, pixel, 0);
    if (scene_depth < 0.999999 && scene_depth >= i.clip.z && i.surface.z > 0.0 && i.surface.w > 0.0) {
        let ndc = (i.clip.xy / size) * 2.0 - vec2<f32>(1.0);
        let scene_h = frame.inv_view_proj * vec4<f32>(ndc, scene_depth, 1.0);
        let scene_world = scene_h.xyz / scene_h.w;
        // Measure along the water plane normal so waves cannot turn deep
        // geometry into alternating bands of shoreline foam.
        let depth = max(dot(i.world - scene_world, up), 0.0);
        let shallow = 1.0 - smoothstep(0.0, i.surface.z, depth);
        let foam = 1.0 - smoothstep(0.0, i.surface.z * 0.20, depth);
        color = mix(color, vec3<f32>(0.09, 0.48, 0.43), shallow * 0.22 * i.surface.w);
        color = mix(color, i.emission.rgb, foam * 0.78 * i.surface.w);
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
    let time = frame.params.y;
    let gust = sin(time * 1.4 + dot(root.xz, vec2<f32>(1.3, 0.9)));
    let crosswind = sin(time * 1.1 + dot(root.xz, vec2<f32>(-0.6, 1.1)) + 1.2);
    let heading = time * 0.35 + 0.7 * sin(time * 0.23);
    let wind = base_right * cos(heading) + base_forward * sin(heading);
    let across = base_forward * cos(heading) - base_right * sin(heading);
    let bend = (wind * (0.10 + 0.157 * gust) + across * (0.12 * crosswind)) * clamp(pc.surface.x, 0.1, 3.0);
    let world = root + right * xs[corner] + (up * y + bend * y * y) * length;
    var o: VOut;
    o.clip = frame.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = normalize(cross(right, up + 2.0 * y * bend));
    o.uv = vec2<f32>(xs[corner] + 0.5, 1.0 - y);
    o.color = pc.color;
    o.extra = pc.extra;
    o.surface = pc.surface;
    o.emission = pc.emission;
    return o;
}

// Pixel being shaded, set by fragment entry points that read the shadow mask.
var<private> shadow_pixel: vec2<i32> = vec2<i32>(-1, -1);

/* VOLUME_MASK_DECL */
fn volume_mask(channel: f32) -> f32 {
    /* VOLUME_MASK_BODY */ return 1.0;
}

// Stencil shadow-volume visibility of one light (1 = lit). Only the light's
// direct term is scaled, so ambient and other lights are untouched.
//
// Volumes follow the mesh's flat facets while shading uses smooth normals,
// so near a curved caster's own terminator a facet can shadow pixels whose
// smooth N·L is still slightly positive (a saw-tooth edge). Fading the
// shadow over the first 0.3 of N·L hides that: such grazing pixels receive
// little direct light anyway.
fn volume_visibility(channel: f32, light_layers: f32, receiver_layers: f32, n_dot_l: f32) -> f32 {
    if ((u32(max(receiver_layers, 0.0)) & u32(max(light_layers, 0.0))) == 0u) {
        return 1.0;
    }
    let shadow = 1.0 - volume_mask(channel);
    return 1.0 - shadow * smoothstep(0.0, 0.3, n_dot_l);
}

fn uses_volume(channel: f32) -> bool {
    return frame.volume.x > 0.5 && channel >= 0.0;
}

fn ray_visibility(world: vec3<f32>, n: vec3<f32>, direction: vec3<f32>, max_distance: f32, bias: f32) -> f32 {
    /* RAY_QUERY_BODY */ return 1.0;
}

fn shadow_visibility(
    world: vec3<f32>,
    n: vec3<f32>,
    l: vec3<f32>,
    light: f32,
    cast_ray: bool,
    max_distance: f32,
    bias: f32,
    strength: f32,
) -> f32 {
    if (cast_ray && frame.ray_flags.y > 0.5) {
        let visibility = ray_visibility(world, n, l, max_distance, bias);
        return max(1.0 - (1.0 - visibility) * strength, 0.0);
    }
    if (frame.light_dir.w != light) { return 1.0; }
    let clip = frame.shadow_view_proj * vec4<f32>(world + n * 0.035, 1.0);
    if (clip.w <= 0.0) { return 1.0; }
    let p = clip.xyz / clip.w;
    let uv = p.xy * 0.5 + 0.5;
    if (any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) || p.z <= 0.0 || p.z >= 1.0) {
        return 1.0;
    }
    let size = vec2<i32>(textureDimensions(shadow_depth));
    let pixel = vec2<i32>(uv * vec2<f32>(size));
    let map_bias = 0.00035 + 0.0005 * (1.0 - max(dot(n, l), 0.0));
    var visible = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            visible += select(0.0, 1.0, p.z <= textureLoad(shadow_depth, at, 0) + map_bias);
        }
    }
    return visible / 9.0;
}

fn direct_light(base: vec3<f32>, n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, surface: vec4<f32>) -> vec3<f32> {
    let diff = max(dot(n, l), 0.0);
    let halfway = l + v;
    let h = halfway / max(length(halfway), 0.0001);
    if (surface.z > 0.5) {
        let roughness = clamp(surface.x, 0.0, 1.0);
        let metallic = clamp(surface.y, 0.0, 1.0);
        let highlight = pow(max(dot(n, h), 0.0), mix(128.0, 2.0, roughness));
        let reflectance = mix(vec3<f32>(0.04), base, metallic);
        return base * (1.0 - metallic) * diff + highlight * reflectance;
    }
    let spec = pow(max(dot(n, h), 0.0), 64.0) * 0.4;
    return base * diff + vec3<f32>(spec);
}

fn shade(base: vec3<f32>, n_in: vec3<f32>, world: vec3<f32>, extra: vec4<f32>, surface: vec4<f32>, emission: vec4<f32>) -> vec3<f32> {
    if (frame.params.x < 0.5 || extra.w > 0.5) {
        return base;
    }
    let n = normalize(n_in);
    let l = normalize(-frame.light_dir.xyz);
    let v = normalize(frame.camera_pos.xyz - world);
    let sky = vec3<f32>(0.20, 0.17, 0.30);
    let ground = vec3<f32>(0.035, 0.03, 0.05);
    let ambient = mix(ground, sky, n.y * 0.5 + 0.5);
    let rim = pow(1.0 - max(dot(n, v), 0.0), 3.0) * 0.35 * ACCENT;
    var color = base * ambient + select(rim, emission.rgb, surface.z > 0.5);
    var primary_visibility = 1.0;
    if (uses_volume(frame.volume.y)) {
        primary_visibility = volume_visibility(frame.volume.y, frame.volume.z, surface.w, dot(n, l));
    } else {
        primary_visibility = shadow_visibility(
            world, n, l, 1.0, frame.ray_flags.x > 0.5, 10000.0, frame.ray_flags.z, frame.ray_flags.w);
    }
    color += direct_light(base, n, v, l, surface) * frame.light_color.rgb * primary_visibility;
    for (var i = 0u; i < 8u; i++) {
        let light = frame.lights[i];
        let kind = floor(light.color_kind.w);
        if (kind < 0.5) { break; }
        let cast_ray = fract(light.color_kind.w) > 0.25;
        var ray = -light.direction_outer.xyz;
        var power = 1.0;
        var max_distance = 10000.0;
        if (kind > 1.5) {
            let delta = light.position_range.xyz - world;
            let distance = length(delta);
            ray = delta / max(distance, 0.0001);
            max_distance = max(distance - 0.05, 0.01);
            let range_fraction = distance / light.position_range.w;
            let fade = max(1.0 - range_fraction * range_fraction, 0.0);
            power = fade * fade;
            if (kind > 2.5) {
                let outer = light.direction_outer.w;
                power *= smoothstep(outer, mix(outer, 1.0, 0.35), dot(-ray, light.direction_outer.xyz));
            }
        }
        var visibility = 1.0;
        if (uses_volume(light.shadow_params.z)) {
            visibility = volume_visibility(light.shadow_params.z, light.shadow_params.w, surface.w, dot(n, ray));
        } else {
            visibility = shadow_visibility(
                world, n, ray, f32(i) + 2.0, cast_ray, max_distance,
                light.shadow_params.x, light.shadow_params.y);
        }
        color += direct_light(base, n, v, ray, surface) * light.color_kind.rgb * power * visibility;
    }
    return color;
}

@fragment
fn fs_mesh(i: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (!front && i.extra.x >= 0.0) { discard; }
    let t = textureSample(tex, samp, i.uv) * i.color;
    if (t.a < -i.extra.y) { discard; }
    let normal = select(-i.normal, i.normal, front);
    shadow_pixel = vec2<i32>(i.clip.xy);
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
    if (frame.volumetric_flags.x > 0.5) {
        let light_ray = normalize(-frame.light_dir.xyz);
        var shadow = 1.0;
        if (i.surface.y > 0.5) {
            let radius = length(pc.model[0].xyz) * 0.5;
            var accumulated = 0.0;
            let samples = u32(clamp(i.surface.z, 1.0, 16.0));
            let softness = clamp(i.surface.w, 0.0, 3.0);
            var sample = 0u;
            for (; sample < 16u; sample++) {
                if (sample >= samples) { break; }
                let t = select(0.5, f32(sample) / f32(samples - 1u), samples > 1u);
                let offset = (t - 0.5) * radius * 2.0 * softness;
                accumulated += shadow_visibility(
                    i.world + light_ray * offset,
                    normalize(i.normal),
                    light_ray,
                    1.0,
                    frame.ray_flags.x > 0.5,
                    10000.0,
                    frame.ray_flags.z,
                    frame.volumetric_flags.y,
                );
            }
            shadow = accumulated / f32(samples);
        } else {
            shadow = shadow_visibility(
                i.world,
                normalize(i.normal),
                light_ray,
                1.0,
                frame.ray_flags.x > 0.5,
                10000.0,
                frame.ray_flags.z,
                frame.volumetric_flags.y,
            );
        }
        c *= shadow;
    }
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

fn hash21(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

// Dimension's stage: radial-gradient(ellipse at 50% 43%, #40345b, #201b30 50%, #151420 89%)
@fragment
fn fs_backdrop(i: FOut) -> @location(0) vec4<f32> {
    if (frame.sky_top.w > 0.5) {
        let ray = normalize((frame.inv_view_proj * vec4<f32>(i.uv * 2.0 - 1.0, 1.0, 1.0)).xyz / max((frame.inv_view_proj * vec4<f32>(i.uv * 2.0 - 1.0, 1.0, 1.0)).w, 0.0001) - frame.camera_pos.xyz);
        let up = clamp(ray.y * 0.5 + 0.5, 0.0, 1.0);
        var c = mix(frame.sky_bottom.rgb, frame.sky_horizon.rgb, smoothstep(0.0, 0.48, up));
        c = mix(c, frame.sky_top.rgb, smoothstep(0.48, 1.0, up));
        let sun = pow(max(dot(ray, normalize(frame.sky_sun.xyz)), 0.0), 900.0);
        if (frame.sky_sun.w < 1.5) { c += sun * vec3<f32>(1.0, 0.82, 0.55) * 2.0; }
        if (frame.sky_horizon.w > 0.0 && frame.sky_sun.w > 0.5) {
            let h = hash21(floor((i.uv + vec2<f32>(frame.params.y * 0.00001, 0.0)) * 900.0));
            c += step(0.9975, h) * frame.sky_horizon.w * vec3<f32>(0.8, 0.9, 1.0);
        }
        return vec4<f32>(c * frame.sky_bottom.w, 1.0);
    }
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
    shadow_pixel = vec2<i32>(i.clip.xy);
    var c = shade(i.color * pc.color.rgb, i.normal, i.world, pc.extra, pc.surface, pc.emission);
    if (pc.extra.z > 0.5) {
        c = mix(c, ACCENT, 0.12);
    }
    return vec4<f32>(c, 1.0);
}

@fragment
fn fs_shadow_mesh(i: VOut) -> @location(0) vec4<f32> {
    if (textureSample(tex, samp, i.uv).a * i.color.a < -i.extra.y) { discard; }
    return vec4<f32>(0.0);
}

@fragment
fn fs_shadow_terrain() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// Shadow-volume depth prepass (kit_shadow): the same coverage as fs_mesh
// (one-sided faces, alpha cutoff), writing "lit" into the shadow mask.
@fragment
fn fs_volume_prepass(i: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (!front && i.extra.x >= 0.0) { discard; }
    if (textureSample(tex, samp, i.uv).a * i.color.a < -i.extra.y) { discard; }
    return vec4<f32>(1.0);
}

@fragment
fn fs_volume_prepass_terrain() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
