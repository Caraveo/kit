enable wgpu_ray_tracing_pipeline;
enable primitive_index;

struct Payload {
    radiance: vec4<f32>,
};

struct Material {
    radiance: vec4<f32>,
};

var<incoming_ray_payload> payload: Payload;
@group(0) @binding(3) var<storage, read> materials: array<Material>;
struct Light {
    position_range: vec4<f32>,
    direction_kind: vec4<f32>,
    color: vec4<f32>,
};
@group(0) @binding(5) var<storage, read> lights: array<Light>;

@closest_hit
@incoming_payload(payload)
fn main(@builtin(primitive_index) primitive: u32) {
    payload.radiance = materials[primitive].radiance;
    if (arrayLength(&lights) > 0u) {
        payload.radiance *= lights[0].color;
    }
}
