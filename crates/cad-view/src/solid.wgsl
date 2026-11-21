struct PixelInput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
}
@vertex fn vertex(@location(0) position: vec3<f32>, @location(1) color: vec3<f32>) -> PixelInput {
    return PixelInput(vec4<f32>(position, 1.0), color);
}
@fragment fn fragment(input: PixelInput) -> @location(0) vec4<f32> {
    return vec4<f32>(input.color, 1.0);
}
