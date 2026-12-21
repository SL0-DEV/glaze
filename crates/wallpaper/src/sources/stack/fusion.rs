//! Run a single-pass, same-pixel filter in the preceding full-size draw. Only
//! consider adjacent normal blends within the moving part of the stack.

use super::{EffectDraw, Gpu, Kit, LayerDraw, effect_pipeline, stack};
use wgpu::naga::{Expression, Module, Statement};

/// Only one pass's source survives until the next layer loads. A failed
/// optimization leaves the producer intact and the filter compiles normally.
#[derive(Default)]
pub(super) struct Plan<'a> {
    previous: Option<(String, &'a mut LayerDraw)>,
    pub next: Option<String>,
}

impl<'a> Plan<'a> {
    pub fn new(previous: Option<(String, &'a mut LayerDraw)>) -> Self {
        Self {
            previous,
            next: None,
        }
    }

    pub fn join(
        &mut self,
        gpu: &Gpu,
        kit: &Kit,
        code: &str,
        module: &Module,
    ) -> Option<&mut EffectDraw> {
        let (first, LayerDraw::Effect(effect)) = self.previous.take()? else {
            return None;
        };
        if !matches!(
            gpu.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
        ) {
            return None;
        }
        let producer = first.strip_prefix(stack::EFFECT_PRELUDE)?;
        if producer.contains("discard") || producer.contains("layer_mix") {
            return None;
        }
        let post = filter(code, module)?;
        let joined = combine(&first, &post, gpu.adapter.get_info().vendor);
        let module = stack::check::wgsl(&joined, |_| None).ok()?;
        let pipeline = effect_pipeline(gpu, kit, module, "paired effects", "glaze_paired").ok()?;
        effect.passes.last_mut()?.0 = pipeline;
        Some(effect)
    }
}

/// Only substitute a direct, unconditional sample_src(uv) in the effect
/// function. Locate the call in the validated module, never in a comment or
/// helper. Any other source read must still go through a separate texture.
fn filter(code: &str, module: &Module) -> Option<String> {
    let (_, effect) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("effect"))?;
    let span = effect.body.iter().find_map(|statement| {
        let Statement::Call {
            function,
            arguments,
            result: Some(result),
        } = statement
        else {
            return None;
        };
        if module.functions[*function].name.as_deref() == Some("sample_src")
            && matches!(
                effect.expressions[arguments[0]],
                Expression::FunctionArgument(1)
            )
        {
            effect.expressions.get_span(*result).to_range()
        } else {
            None
        }
    })?;
    if code.get(span.clone())? != "sample_src(uv)" {
        return None;
    }
    let before = code[..span.start]
        .strip_prefix(stack::EFFECT_PRELUDE)?
        .trim_start();
    let (fields, shader) = before.strip_prefix("struct Params {")?.split_once('}')?;
    let (helpers, body) = shader.split_once("fn effect(frag: vec2f, uv: vec2f) -> vec4f")?;
    let after = &code[span.end..];
    if helpers.contains("params")
        || [helpers, body, after].iter().any(|s| {
            ["src", "layer_input", "discard", "glaze_", "/*", "Params"]
                .iter()
                .any(|word| s.contains(word))
        })
        || body.contains("fn")
        || after.contains("fn")
    {
        return None;
    }
    Some(format!(
        r#"
struct GlazePostParams {{ {fields} }}
@group(0) @binding(6) var<uniform> glaze_post: GlazePostParams;
{helpers}
fn glaze_filter(frag: vec2f, uv: vec2f, params: GlazePostParams, glaze_pixel: vec4f) -> vec4f
{body}glaze_pixel{after}"#
    ))
}

fn combine(first: &str, post: &str, vendor: u32) -> String {
    // Preserve the intermediate UNORM8 write/read. Measured with a linear
    // ramp through two DX12 draws. Keep the standard conversion elsewhere.
    let pixel = match vendor {
        // NVIDIA truncates to 12 fractional bits before rounding, ties down.
        0x10de => "ceil(floor(raw * 4096.0) * (255.0 / 4096.0) - 0.5) * (1.0 / 255.0)",
        // AMD truncates the mantissa to 10 bits before rounding to UNORM8.
        0x1002 => {
            "round(bitcast<vec4f>(bitcast<vec4u>(raw) & vec4u(0xffffe000u)) * 255.0) * (1.0 / 255.0)"
        }
        _ => "round(raw * 255.0) * (1.0 / 255.0)",
    };
    format!(
        r#"{first}
{post}
@fragment
fn glaze_paired(@builtin(position) pos: vec4f) -> @location(0) vec4f {{
    let uv = pos.xy / paper.resolution;
    let raw = saturate(effect(pos.xy, uv));
    let pixel = {pixel};
    let value = glaze_filter(pos.xy, uv, glaze_post, pixel);
    if paper.layer_mix < 1.0 {{
        return vec4f(mix(pixel.rgb, saturate(value.rgb), paper.layer_mix), 1.0);
    }}
    return value;
}}"#
    )
}
