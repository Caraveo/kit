//! Offline shader graph compilation for the Shaders Circuit.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const GRAPH_VERSION: u32 = 1;
const MAX_NODES: usize = 4096;

pub type NodeId = u32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub version: u32,
    pub nodes: Vec<Node>,
    pub output: NodeId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: NodeId,
    pub operation: Operation,
    /// Canvas position, independent of the compiled shader.
    #[serde(default)]
    pub pos: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Float { value: f32 },
    Color { value: [f32; 4] },
    Add { left: Option<NodeId>, right: Option<NodeId> },
    Multiply { left: Option<NodeId>, right: Option<NodeId> },
}

impl Operation {
    fn inputs(&self) -> Vec<NodeId> {
        match self {
            Self::Float { .. } | Self::Color { .. } => Vec::new(),
            Self::Add { left, right } | Self::Multiply { left, right } => {
                [*left, *right].into_iter().flatten().collect::<BTreeSet<_>>().into_iter().collect()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueType {
    Float,
    Color,
}

/// Validated source and SPIR-V, with generated source line numbers for nodes.
pub struct CompiledShader {
    pub source: String,
    pub spirv: Vec<u32>,
    pub node_lines: BTreeMap<NodeId, usize>,
}

/// Validate and compile WGSL source to SPIR-V without requiring a GPU.
pub fn compile_source(source: &str) -> Result<Vec<u32>> {
    kit_graphics::compile_wgsl_spirv(source, "shader source")
}

/// Compile the graph to a fragment shader. Graph validation covers disconnected
/// nodes too; disconnected nodes are omitted from generated source.
pub fn compile(graph: &Graph) -> Result<CompiledShader> {
    ensure!(graph.version == GRAPH_VERSION, "unsupported shader graph version {}", graph.version);
    ensure!(graph.nodes.len() <= MAX_NODES, "shader graph exceeds {MAX_NODES} nodes");

    let mut nodes = BTreeMap::new();
    for node in &graph.nodes {
        ensure!(nodes.insert(node.id, node).is_none(), "duplicate node {}", node.id);
    }
    ensure!(nodes.contains_key(&graph.output), "output node {} is missing", graph.output);

    let mut indegree = BTreeMap::new();
    let mut dependents: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for node in nodes.values() {
        let inputs = node.operation.inputs();
        for input in &inputs {
            ensure!(nodes.contains_key(input), "node {} references missing node {input}", node.id);
            dependents.entry(*input).or_default().push(node.id);
        }
        indegree.insert(node.id, inputs.len());
    }
    let mut ready: BTreeSet<_> = indegree.iter().filter_map(|(&id, &count)| (count == 0).then_some(id)).collect();
    let mut ordered = Vec::with_capacity(nodes.len());
    while let Some(id) = ready.pop_first() {
        ordered.push(id);
        for dependent in dependents.get(&id).into_iter().flatten() {
            let count = indegree.get_mut(dependent).expect("known node");
            *count -= 1;
            if *count == 0 {
                ready.insert(*dependent);
            }
        }
    }
    ensure!(ordered.len() == nodes.len(), "shader graph contains a cycle");

    let mut types = BTreeMap::new();
    for id in &ordered {
        let node = nodes[id];
        let ty = match node.operation {
            Operation::Float { value } => {
                ensure!(value.is_finite(), "node {id} has a non-finite value");
                ValueType::Float
            }
            Operation::Color { value } => {
                ensure!(value.iter().all(|v| v.is_finite()), "node {id} has a non-finite color");
                ValueType::Color
            }
            Operation::Add { left, right } | Operation::Multiply { left, right } => {
                let left = left.ok_or_else(|| anyhow::anyhow!("node {id} needs its left input"))?;
                let right = right.ok_or_else(|| anyhow::anyhow!("node {id} needs its right input"))?;
                let left_type = types[&left];
                ensure!(left_type == types[&right], "node {id} has incompatible input types");
                left_type
            }
        };
        types.insert(*id, ty);
    }
    if types[&graph.output] != ValueType::Color {
        bail!("output node {} must produce a color", graph.output);
    }

    let mut used = BTreeSet::new();
    let mut pending = vec![graph.output];
    while let Some(id) = pending.pop() {
        if used.insert(id) {
            pending.extend(nodes[&id].operation.inputs());
        }
    }
    let mut lines = vec!["@fragment".to_owned(), "fn fs_main() -> @location(0) vec4<f32> {".to_owned()];
    let mut node_lines = BTreeMap::new();
    for id in ordered.into_iter().filter(|id| used.contains(id)) {
        let expression = match nodes[&id].operation {
            Operation::Float { value } => format!("{value:.9e}"),
            Operation::Color { value } => {
                format!("vec4<f32>({:.9e}, {:.9e}, {:.9e}, {:.9e})", value[0], value[1], value[2], value[3])
            }
            Operation::Add { left: Some(left), right: Some(right) } => format!("n_{left} + n_{right}"),
            Operation::Multiply { left: Some(left), right: Some(right) } => format!("n_{left} * n_{right}"),
            Operation::Add { .. } | Operation::Multiply { .. } => unreachable!("inputs checked above"),
        };
        node_lines.insert(id, lines.len() + 1);
        lines.push(format!("    let n_{id} = {expression};"));
    }
    lines.push(format!("    return n_{};", graph.output));
    lines.push("}".to_owned());
    let source = lines.join("\n") + "\n";
    let spirv = kit_graphics::compile_wgsl_spirv(&source, "shader graph")?;
    Ok(CompiledShader { source, spirv, node_lines })
}
