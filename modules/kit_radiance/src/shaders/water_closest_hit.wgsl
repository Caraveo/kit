enable wgpu_ray_tracing_pipeline;

struct Payload {
    hit: u32,
    distance: f32,
};

var<incoming_ray_payload> payload: Payload;

@closest_hit
@incoming_payload(payload)
fn main(@builtin(ray_t_current_max) distance: f32) {
    payload.hit = 1u;
    payload.distance = distance;
}
