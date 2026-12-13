// One rectangle of one surface, drawn from one texture. What is done with
// the texture is `kind`.

struct Draw {
    // The rectangle, in pixels of what is drawn on: first corner and size.
    dst: vec4<f32>,
    // The size of what is drawn on, in pixels.
    size: vec2<f32>,
    // A pixel drawn on, plus this, is the texel it is drawn from.
    shift: vec2<i32>,
    // A colour, linear and premultiplied; for a copy, alpha is the opacity.
    colour: vec4<f32>,
    // For a blur: the step from one sample to the next.
    axis: vec2<i32>,
    kind: u32,
    // Bit 0: the display's curve is a 2.4 gamma, not sRGB's. Bit 1: write
    // colour multiplied by alpha. Bit 2: what is drawn on encodes with
    // sRGB's curve whatever is written to it. Bit 3: a blur's weights are
    // all the first one.
    flags: u32,
    // For a blur: how many samples, how many of them come before the pixel
    // itself, and the weight of each, four to a vector.
    taps: u32,
    before: u32,
    weights: array<vec4<f32>, 64>,
}

const MASK: u32 = 0u;
const MASK_ALPHA: u32 = 1u;
const PICTURE: u32 = 2u;
const COPY: u32 = 3u;
const BLUR: u32 = 4u;
const BLUR_ALPHA: u32 = 5u;
const BLUR_SHAPE: u32 = 6u;
const PRESENT: u32 = 7u;

@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var between: sampler;
@group(1) @binding(0) var source: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let at = (draw.dst.xy + corner * draw.dst.zw) / draw.size * 2.0 - 1.0;
    return vec4<f32>(at.x, -at.y, 0.0, 1.0);
}

// A texel of the texture, or nothing where the texture does not reach.
fn texel(at: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(source));
    if (at.x < 0 || at.y < 0 || at.x >= size.x || at.y >= size.y) {
        return vec4<f32>(0.0);
    }
    return textureLoad(source, at, 0);
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3<f32>(0.0));
    return select(v / 12.92, pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v >= vec3<f32>(0.04045));
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(v * 12.92, 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055, v >= vec3<f32>(0.0031308));
}

// The display's curve, both ways.
fn decode(c: vec3<f32>) -> vec3<f32> {
    if ((draw.flags & 1u) != 0u) {
        return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.4));
    }
    return srgb_decode(c);
}

fn encode(c: vec3<f32>) -> vec3<f32> {
    if ((draw.flags & 1u) != 0u) {
        return pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.4));
    }
    return srgb_encode(c);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(floor(position.xy)) + draw.shift;
    switch draw.kind {
        // A shape in one colour: coverage is a tile's or a blurred shape's
        // one channel, or a picture's alpha.
        case MASK {
            return draw.colour * texel(at).r;
        }
        case MASK_ALPHA {
            return draw.colour * texel(at).a;
        }
        // A picture the reference renderer drew: straight alpha, encoded.
        case PICTURE {
            let t = texel(at);
            return vec4<f32>(decode(t.rgb) * t.a, t.a);
        }
        case COPY {
            return texel(at) * draw.colour.a;
        }
        case BLUR, BLUR_ALPHA, BLUR_SHAPE {
            let start = at - draw.axis * i32(draw.before);
            let size = vec2<i32>(textureDimensions(source));
            var sum = vec4<f32>(0.0);
            if ((draw.flags & 8u) != 0u) {
                // A box. Halfway between two texels the texture gives
                // their mean, which is exact, so two samples are had for
                // one read. Past the edge it gives the edge, and a surface
                // that is blurred has an empty edge.
                let weight = draw.weights[0].x;
                let scale = 1.0 / vec2<f32>(size);
                let middle = vec2<f32>(start) + 0.5;
                let step = vec2<f32>(draw.axis);
                for (var i = 0u; i + 1u < draw.taps; i += 2u) {
                    let uv = (middle + step * (f32(i) + 0.5)) * scale;
                    sum += textureSampleLevel(source, between, uv, 0.0) * (2.0 * weight);
                }
                if ((draw.taps & 1u) != 0u) {
                    let uv = (middle + step * f32(draw.taps - 1u)) * scale;
                    sum += textureSampleLevel(source, between, uv, 0.0) * weight;
                }
            } else {
                // The samples that fall on the texture: the rest are
                // nothing, and are not read.
                let along = dot(start, draw.axis);
                let first = max(-along, 0);
                let end = min(dot(size, draw.axis) - along, i32(draw.taps));
                // Where the line of samples is across the axis.
                let across = start - draw.axis * along;
                if (across.x >= 0 && across.y >= 0 && across.x < size.x && across.y < size.y) {
                    for (var i = first; i < end; i++) {
                        let weight = draw.weights[i >> 2u][i & 3];
                        sum += textureLoad(source, start + draw.axis * i, 0) * weight;
                    }
                }
            }
            if (draw.kind == BLUR_ALPHA) {
                return vec4<f32>(sum.a);
            }
            if (draw.kind == BLUR_SHAPE) {
                return vec4<f32>(sum.r);
            }
            return sum;
        }
        // The finished frame, as the display takes it.
        default {
            let t = texel(at);
            let alpha = clamp(t.a, 0.0, 1.0);
            var c = vec3<f32>(0.0);
            if (alpha > 0.0) {
                c = encode(t.rgb / alpha);
            }
            if ((draw.flags & 2u) != 0u) {
                c *= alpha;
            }
            if ((draw.flags & 4u) != 0u) {
                c = srgb_decode(c);
            }
            return vec4<f32>(c, alpha);
        }
    }
}
