use kit_shaders_compiler::{GRAPH_VERSION, Graph, Node, Operation, compile};

fn node(id: u32, operation: Operation) -> Node {
    Node { id, operation, pos: [0.0, 0.0] }
}

fn color(id: u32, value: [f32; 4]) -> Node {
    node(id, Operation::Color { value })
}

fn graph(nodes: Vec<Node>, output: u32) -> Graph {
    Graph { version: GRAPH_VERSION, nodes, output }
}

#[test]
fn graph_round_trips_and_compiles_deterministically() {
    let mut graph = graph(
        vec![
            node(3, Operation::Multiply { left: Some(1), right: Some(2) }),
            color(1, [1.0, 0.5, 0.1, 1.0]),
            color(2, [0.5, 1.0, 1.0, 1.0]),
            node(4, Operation::Float { value: 2.0 }),
        ],
        3,
    );
    graph.nodes[0].pos = [120.0, -32.0];
    let json = serde_json::to_string(&graph).unwrap();
    let decoded: Graph = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, graph);
    let compiled = compile(&decoded).unwrap();
    assert_eq!(compiled.spirv[0], 0x0723_0203);
    let bytes: Vec<u8> = compiled.spirv.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(kit_graphics::validate_material_fragment(&bytes).is_ok());
    assert!(!compiled.node_lines.contains_key(&4));
    for (id, line) in &compiled.node_lines {
        assert!(compiled.source.lines().nth(*line - 1).unwrap().contains(&format!("n_{id}")));
    }
    let mut reordered = graph.clone();
    reordered.nodes.reverse();
    reordered.nodes.iter_mut().find(|node| node.id == 1).unwrap().pos = [1000.0, 500.0];
    let second = compile(&reordered).unwrap();
    assert_eq!(compiled.source, second.source);
    assert_eq!(compiled.spirv, second.spirv);
}

#[test]
fn reports_invalid_graphs_before_generating_a_shader() {
    let cases = [
        (graph(vec![color(1, [1.0; 4]), color(1, [1.0; 4])], 1), "duplicate"),
        (graph(vec![node(1, Operation::Add { left: Some(2), right: Some(2) })], 1), "missing"),
        (graph(vec![node(1, Operation::Add { left: None, right: None })], 1), "needs its left input"),
        (
            graph(
                vec![
                    node(1, Operation::Add { left: Some(2), right: Some(2) }),
                    node(2, Operation::Add { left: Some(1), right: Some(1) }),
                ],
                1,
            ),
            "cycle",
        ),
        (
            graph(
                vec![
                    color(1, [1.0; 4]),
                    node(2, Operation::Float { value: 1.0 }),
                    node(3, Operation::Add { left: Some(1), right: Some(2) }),
                ],
                3,
            ),
            "incompatible",
        ),
        (graph(vec![node(1, Operation::Float { value: 1.0 })], 1), "must produce a color"),
        (graph(vec![color(1, [f32::NAN; 4])], 1), "non-finite"),
    ];
    for (graph, expected) in cases {
        let error = compile(&graph).err().unwrap().to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn repeated_input_and_invalid_disconnected_nodes_are_checked() {
    let valid = graph(vec![color(1, [1.0; 4]), node(2, Operation::Add { left: Some(1), right: Some(1) })], 2);
    assert!(compile(&valid).is_ok());
    let invalid = graph(vec![color(1, [1.0; 4]), node(2, Operation::Add { left: Some(2), right: Some(2) })], 1);
    assert!(compile(&invalid).err().unwrap().to_string().contains("cycle"));
}
