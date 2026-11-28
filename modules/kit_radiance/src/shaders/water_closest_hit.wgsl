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

@closest_hit
@incoming_payload(payload)
fn main(@builtin(primitive_index) primitive: u32) {
    payload.radiance = materials[primitive].radiance;
}
