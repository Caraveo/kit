@fragment
fn fs_main(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let center = abs(uv.y - 0.5);
    let rings = pow(0.5 + 0.5 * cos(center * 155.0), 3.0);
    let panes = smoothstep(0.12, 0.28, abs(sin(uv.x * 25.13274)));
    let core = 1.0 - smoothstep(0.0, 0.48, center);
    let amber = mix(vec3<f32>(0.7, 0.19, 0.035), vec3<f32>(1.7, 1.04, 0.32), core);
    return vec4<f32>(amber * (0.50 + 0.67 * rings) * (0.72 + 0.28 * panes), 1.0);
}
