enable wgpu_ray_tracing_pipeline;

struct Payload {
    hit: u32,
    distance: f32,
};

var<incoming_ray_payload> payload: Payload;

@miss
@incoming_payload(payload)
fn main() {
    payload.hit = 0u;
    payload.distance = 0.0;
}
