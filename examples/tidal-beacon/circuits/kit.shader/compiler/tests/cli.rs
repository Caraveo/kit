use std::process::Command;

#[test]
fn offline_compiler_writes_spirv_and_preserves_output_on_invalid_input() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("graph.json");
    let output = temp.path().join("shader.spv");
    let binary = env!("CARGO_BIN_EXE_kit-shaders");
    std::fs::write(
        &source,
        r#"{"version":1,"nodes":[{"id":1,"operation":{"kind":"color","value":[0.2,0.6,0.3,1.0]}}],"output":1}"#,
    )
    .unwrap();
    assert!(Command::new(binary).arg("compile-graph").arg(&source).arg(&output).status().unwrap().success());
    let valid = std::fs::read(&output).unwrap();
    assert_eq!(&valid[..4], &[0x03, 0x02, 0x23, 0x07]);
    std::fs::write(&source, "invalid").unwrap();
    assert!(!Command::new(binary).arg("compile-graph").arg(&source).arg(&output).status().unwrap().success());
    assert_eq!(std::fs::read(&output).unwrap(), valid);

    std::fs::write(&source, "@compute @workgroup_size(1) fn main() {}").unwrap();
    assert!(Command::new(binary).arg("compile-source").arg(&source).arg(&output).status().unwrap().success());
    let valid_source = std::fs::read(&output).unwrap();
    assert_eq!(&valid_source[..4], &[0x03, 0x02, 0x23, 0x07]);
    assert!(!Command::new(binary).arg("compile-source").arg(&source).arg(&source).status().unwrap().success());
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "@compute @workgroup_size(1) fn main() {}");
    std::fs::write(&source, "bad wgsl").unwrap();
    assert!(!Command::new(binary).arg("compile-source").arg(&source).arg(&output).status().unwrap().success());
    assert_eq!(std::fs::read(&output).unwrap(), valid_source);
}
