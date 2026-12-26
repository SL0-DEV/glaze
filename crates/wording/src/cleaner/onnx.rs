//! Makes a quantized model exact again before it runs. Its multiplications round what flows through
//! them to 256 steps, chosen anew for each text, and that changes the answers. They become plain
//! multiplications with the same weights: Mul(Cast(MatMulInteger(DynamicQuantizeLinear(x), w)), scale)
//! is then MatMul(x, DequantizeLinear(w)). After Hex's `cleanup/v2/onnx/model.rs`.
use std::collections::HashMap;

use anyhow::{Context, Result, ensure};

/// One field of a message as it lies in the file: its number, all its bytes, and its value where it
/// has a length.
struct Field<'a> {
    number: u64,
    all: &'a [u8],
    value: &'a [u8],
}

fn number(data: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = *data.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

fn fields(data: &[u8]) -> Result<Vec<Field<'_>>> {
    fn next<'a>(data: &'a [u8], at: &mut usize) -> Option<Field<'a>> {
        let start = *at;
        let key = number(data, at)?;
        let long = match key & 7 {
            0 => {
                number(data, at)?;
                0
            }
            1 => 8,
            2 => usize::try_from(number(data, at)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let value = data.get(*at..at.checked_add(long)?)?;
        *at += long;
        Some(Field { number: key >> 3, all: &data[start..*at], value })
    }
    let (mut at, mut found) = (0, Vec::new());
    while at < data.len() {
        found.push(next(data, &mut at).context("not a model")?);
    }
    Ok(found)
}

#[derive(Default)]
struct Node<'a> {
    kind: &'a str,
    inputs: Vec<&'a str>,
    outputs: Vec<&'a str>,
}

impl<'a> Node<'a> {
    fn of(data: &'a [u8]) -> Result<Self> {
        let mut node = Self::default();
        for field in fields(data)? {
            match field.number {
                1 => node.inputs.push(std::str::from_utf8(field.value)?),
                2 => node.outputs.push(std::str::from_utf8(field.value)?),
                4 => node.kind = std::str::from_utf8(field.value)?,
                _ => {}
            }
        }
        Ok(node)
    }
}

fn write_number(to: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        to.push(value as u8 | 0x80);
        value >>= 7;
    }
    to.push(value as u8);
}

fn write(to: &mut Vec<u8>, field: u8, value: &[u8]) {
    to.push(field << 3 | 2);
    write_number(to, value.len());
    to.extend_from_slice(value);
}

/// Adds a node to a graph.
fn add(graph: &mut Vec<u8>, kind: &str, inputs: &[&str], output: &str) {
    let mut node = Vec::new();
    for input in inputs {
        write(&mut node, 1, input.as_bytes());
    }
    write(&mut node, 2, output.as_bytes());
    write(&mut node, 3, output.as_bytes());
    write(&mut node, 4, kind.as_bytes());
    write(graph, 1, &node);
}

/// The model with exact multiplications, and how many there are.
pub fn exact(model: &[u8]) -> Result<(Vec<u8>, usize)> {
    /// The graph in a model; a graph's nodes are its field 1.
    const GRAPH: u64 = 7;
    let parts = fields(model)?;
    let graph = fields(parts.iter().find(|part| part.number == GRAPH).context("a model without a graph")?.value)?;
    let nodes: Vec<Option<Node>> =
        graph.iter().map(|part| (part.number == 1).then(|| Node::of(part.value)).transpose()).collect::<Result<_>>()?;
    let from: HashMap<&str, &Node> =
        nodes.iter().flatten().flat_map(|node| node.outputs.iter().map(move |output| (*output, node))).collect();

    // What a last step multiplies: the input, the weights with their step and their zero.
    let found = |whole: &str, steps: &str| {
        let made = |name: &str, kind: &str| from.get(name).copied().filter(|node| node.kind == kind);
        let product = made(made(whole, "Cast")?.inputs.first()?, "MatMulInteger")?;
        let rounded = made(product.inputs.first()?, "DynamicQuantizeLinear")?;
        let step = *rounded.outputs.get(1)?;
        let steps = &made(steps, "Mul")?.inputs;
        let weight_step = *steps.iter().find(|name| **name != step)?;
        steps.contains(&step).then(|| {
            let mut weights = vec![product.inputs[1], weight_step];
            weights.extend(product.inputs.get(3).filter(|name| !name.is_empty()));
            (rounded.inputs[0], weights)
        })
    };

    let (mut new, mut count) = (Vec::with_capacity(model.len()), 0);
    for (part, node) in graph.iter().zip(&nodes) {
        let exact = node.as_ref().filter(|node| node.kind == "Mul" && node.inputs.len() == 2).and_then(|node| {
            let (a, b) = (node.inputs[0], node.inputs[1]);
            Some((found(a, b).or_else(|| found(b, a))?, *node.outputs.first()?))
        });
        let Some(((input, weights), output)) = exact else {
            new.extend_from_slice(part.all);
            continue;
        };
        let whole = format!("{output}/weights");
        add(&mut new, "DequantizeLinear", &weights, &whole);
        add(&mut new, "MatMul", &[input, &whole], output);
        count += 1;
    }
    let mut out = Vec::with_capacity(new.len() + 1024);
    for part in &parts {
        if part.number == GRAPH {
            write(&mut out, GRAPH as u8, &new);
        } else {
            out.extend_from_slice(part.all);
        }
    }
    ensure!(!out.is_empty(), "an empty model");
    Ok((out, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounded_multiplication_becomes_an_exact_one() {
        let mut graph = Vec::new();
        let mut node = |kind: &str, inputs: &[&str], outputs: &[&str]| {
            let mut data = Vec::new();
            inputs.iter().for_each(|name| write(&mut data, 1, name.as_bytes()));
            outputs.iter().for_each(|name| write(&mut data, 2, name.as_bytes()));
            write(&mut data, 4, kind.as_bytes());
            write(&mut graph, 1, &data);
        };
        node("DynamicQuantizeLinear", &["x"], &["q", "step", "zero"]);
        node("MatMulInteger", &["q", "w", "zero", "w_zero"], &["whole"]);
        node("Cast", &["whole"], &["cast"]);
        node("Mul", &["step", "w_step"], &["steps"]);
        node("Mul", &["cast", "steps"], &["y"]);
        node("Mul", &["y", "y"], &["z"]);
        let mut model = vec![0x08, 0x09];
        write(&mut model, 7, &graph);
        let (new, count) = exact(&model).unwrap();
        assert_eq!((count, &new[..2]), (1, &[0x08, 0x09][..]));
        let graph = fields(&new).unwrap();
        let nodes: Vec<Node> = fields(graph[1].value).unwrap().iter().map(|part| Node::of(part.value).unwrap()).collect();
        let has = |kind: &str, inputs: &[&str], output: &str| {
            nodes.iter().any(|node| node.kind == kind && node.inputs == inputs && node.outputs == [output])
        };
        assert!(has("DequantizeLinear", &["w", "w_step", "w_zero"], "y/weights"));
        assert!(has("MatMul", &["x", "y/weights"], "y") && has("Mul", &["y", "y"], "z"));
        assert!(exact(&model[..model.len() - 3]).is_err());
    }
}
