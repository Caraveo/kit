enable wgpu_ray_tracing_pipeline;

struct Camera {
    camera_pos: vec4<f32>,
    water_origin: vec4<f32>,
    water_normal: vec4<f32>,
    viewport: vec4<f32>,
    inv_view_proj: mat4x4<f32>,
};

struct Payload {
    hit: u32,
    distance: f32,
};

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<uniform> camera: Camera;
@group(0) @binding(2) var output: texture_storage_2d<rgba16float, write>;
var<ray_payload> payload: Payload;

@ray_generation
fn main(@builtin(ray_invocation_id) id: vec3<u32>) {
    var desc: RayDesc;
    desc.flags = 0u;
    desc.cull_mask = 0xffu;
    desc.tmin = 0.001;
    desc.tmax = 1000.0;
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / camera.viewport.xy;
    let ndc = vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
    let near_point = camera.inv_view_proj * ndc;
    let far_point = camera.inv_view_proj * vec4<f32>(ndc.xy, 1.0, 1.0);
    let near_world = near_point.xyz / near_point.w;
    let far_world = far_point.xyz / far_point.w;
    let incident = normalize(far_world - near_world);
    desc.origin = camera.water_origin.xyz + camera.water_normal.xyz * 0.01;
    desc.dir = reflect(incident, normalize(camera.water_normal.xyz));
    payload.hit = 0u;
    payload.distance = 0.0;
    traceRay(scene, desc, &payload);
    textureStore(output, vec2<i32>(id.xy), vec4<f32>(f32(payload.hit), payload.distance, 0.0, 0.0));
}
