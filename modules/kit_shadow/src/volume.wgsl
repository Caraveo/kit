// Kit shadow volumes: stencil volume rasterization, the shadow mask and
// debug visualization.

struct Push {
    // Volumes: the camera's infinite-far view projection. Debug: the
    // camera's view projection.
    view_proj: mat4x4<f32>,
    // Mask: per-channel darkening (one channel non-zero). Debug: tint, or
    // the one-hot channel for the stencil view.
    color: vec4<f32>,
};
var<immediate> pc: Push;

@group(0) @binding(0) var shadow_mask: texture_2d<f32>;

// ---------------------------------------------------------------- volumes

@vertex
fn vs_volume(@location(0) position: vec4<f32>) -> @builtin(position) vec4<f32> {
    return pc.view_proj * position;
}

// ---------------------------------------------------------------- mask

struct FullOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> FullOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: FullOut;
    o.clip = vec4<f32>(uv * 2.0 - 1.0, 0.5, 1.0);
    return o;
}

// Drawn where the stencil count is non-zero; the blend subtracts it from
// the light's channel (initially 1 = lit).
@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return pc.color;
}

// ---------------------------------------------------------------- debug

struct DebugOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_debug(@location(0) position: vec4<f32>, @location(1) color: vec4<f32>) -> DebugOut {
    var o: DebugOut;
    o.clip = pc.view_proj * position;
    o.color = color;
    return o;
}

@fragment
fn fs_debug(i: DebugOut) -> @location(0) vec4<f32> {
    return i.color;
}

// Volume geometry tinted by facing: front faces warm, back faces cool.
@vertex
fn vs_debug_volume(@location(0) position: vec4<f32>) -> DebugOut {
    var o: DebugOut;
    o.clip = pc.view_proj * position;
    o.color = pc.color;
    return o;
}

@fragment
fn fs_debug_volume(i: DebugOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let tint = select(vec3<f32>(0.3, 0.55, 1.0), vec3<f32>(1.0, 0.55, 0.3), front);
    return vec4<f32>(mix(i.color.rgb, tint, 0.5), i.color.a);
}

// Stencil coverage of one light: shadowed pixels in red.
@fragment
fn fs_debug_stencil(i: FullOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(shadow_mask));
    let pixel = clamp(vec2<i32>(i.clip.xy), vec2<i32>(0), size - vec2<i32>(1));
    let mask = textureLoad(shadow_mask, pixel, 0);
    let shadow = 1.0 - dot(mask, pc.color);
    return vec4<f32>(1.0, 0.15, 0.25, shadow * 0.55);
}
