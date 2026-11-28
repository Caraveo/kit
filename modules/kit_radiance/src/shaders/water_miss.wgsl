enable wgpu_ray_tracing_pipeline;

struct Payload {
    radiance: vec4<f32>,
};

struct Environment {
    radiance: vec4<f32>,
};

var<incoming_ray_payload> payload: Payload;
@group(0) @binding(4) var<uniform> environment: Environment;

@miss
@incoming_payload(payload)
fn main() {
    payload.radiance = environment.radiance;
}
