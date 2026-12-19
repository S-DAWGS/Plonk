// Bodies are drawn straight from their cached meshes. This shader does the camera
// projection and the lighting that used to run on the CPU for every triangle,
// every frame. Keep it in step with `View::project` and `face_colour` in camera.rs.

struct Camera {
    rotation: mat4x4<f32>,
    centre: vec4<f32>,     // xyz: view centre (mm), w: 1 / view radius
    pan_scale: vec4<f32>,  // pan x, pan y, horizontal scale, vertical scale
    style: vec4<f32>,      // perspective (0/1), clay (0/1), hovered face, selected face (-1: none)
    depth: vec4<f32>,      // clip depth offset, scale, padding
    model: mat4x4<f32>,    // the body's pose (Motion Studio), identity when not moved
    colours: array<vec4<f32>, 5>,
}
@group(0) @binding(0) var<uniform> camera: Camera;

// Distance of the eye in perspective, in view radii (EYE in camera.rs).
const EYE: f32 = 3.5;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
}

// Direction palette (Z blue, Y teal, X sand, curved terracotta) under a key light
// and a fill light fixed to the camera, or one neutral clay material.
fn shade(normal: vec3<f32>, curved: bool) -> vec3<f32> {
    let seen = (camera.rotation * vec4<f32>(normal, 0.0)).xyz;
    if camera.style.y > 0.5 {
        let key = normalize(vec3<f32>(-0.30, 0.46, 0.84));
        let diffuse = 0.5 + 0.5 * dot(seen, key);
        return vec3<f32>(0.58, 0.56, 0.52) * (0.37 + 0.63 * pow(max(diffuse, 0.0), 1.5));
    }
    let n = abs(normal);
    var base = camera.colours[3].xyz;
    var sign = 0.0;
    if !curved {
        if n.z >= n.x && n.z >= n.y {
            base = camera.colours[0].xyz;
            sign = normal.z;
        } else if n.y >= n.x {
            base = camera.colours[1].xyz;
            sign = normal.y;
        } else {
            base = camera.colours[2].xyz;
            sign = normal.x;
        }
    }
    let key = normalize(vec3<f32>(-0.35, 0.55, 0.76));
    let fill = normalize(vec3<f32>(0.6, -0.25, 0.5));
    let light = 0.50 + 0.42 * max(dot(seen, key), 0.0) + 0.14 * max(dot(seen, fill), 0.0);
    return base * (light + 0.06 * max(sign, 0.0));
}

@vertex fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) face: u32,
    @location(3) curved: u32,
) -> Corner {
    let world = (camera.model * vec4<f32>(position, 1.0)).xyz;
    let q = (camera.rotation * vec4<f32>((world - camera.centre.xyz) * camera.centre.w, 0.0)).xyz;
    var shrink = 1.0;
    if camera.style.x > 0.5 {
        shrink = EYE / max(EYE - q.z, 0.2);
    }
    let xy = (q.xy - camera.pan_scale.xy) * shrink * camera.pan_scale.zw;

    var color = shade((camera.model * vec4<f32>(normal, 0.0)).xyz, curved == 1u);
    if camera.depth.w > 0.5 && camera.style.y < 0.5 && position.y < camera.depth.z {
        color = vec3<f32>(0.72, 0.45, 0.16) * (0.65 + 0.25 * abs(normal.z));
    }
    let which = f32(face);
    if which == camera.style.z {
        color = color * 1.12 + vec3<f32>(0.035);
    }
    if which == camera.style.w {
        color = 0.65 * color + 0.35 * camera.colours[4].xyz;
    }
    return Corner(vec4<f32>(xy, camera.depth.x - q.z * camera.depth.y, 1.0), color);
}

@fragment fn fragment(input: Corner) -> @location(0) vec4<f32> {
    return vec4<f32>(input.color, 1.0);
}
