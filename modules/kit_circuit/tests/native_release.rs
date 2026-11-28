use base64::Engine;
use std::process::Command;

#[test]
fn native_release_can_be_packed_and_verified_with_a_trusted_key() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let output = temp.path().join("output");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(
        source.join("circuit.toml"),
        r#"schema = 1
[circuit]
id = "kit.example"
name = "Example"
publisher = "kit"
description = "Native example"
version = "1.0.0"
license = "MIT"
kit = ">=0.0.6"
platforms = ["linux"]
permissions = ["native"]
[entry.native]
linux-x86_64 = "editor.so"
"#,
    )
    .unwrap();
    std::fs::write(source.join("editor.so"), b"example").unwrap();
    let binary = env!("CARGO_BIN_EXE_kit-circuit");
    let command = || {
        let mut command = Command::new(binary);
        command
            .env_remove("KIT_CIRCUIT_SIGNING_KEY")
            .env_remove("KIT_CIRCUIT_PUBLIC_KEY")
            .env_remove("KIT_CIRCUIT_KEY_ID");
        command
    };
    assert!(!command().args(["pack"]).arg(&source).arg("--out").arg(&output).status().unwrap().success());

    let secret = [7; 32];
    let key = ed25519_dalek::SigningKey::from_bytes(&secret);
    let encoding = base64::engine::general_purpose::STANDARD;
    assert!(
        command()
            .args(["pack"])
            .arg(&source)
            .arg("--out")
            .arg(&output)
            .env("KIT_CIRCUIT_SIGNING_KEY", encoding.encode(secret))
            .env("KIT_CIRCUIT_KEY_ID", "kit-1")
            .status()
            .unwrap()
            .success()
    );
    let package = output.join("kit.example-1.0.0.kitcircuit");
    let metadata = output.join("circuit.json");
    assert!(!command().arg("verify").arg(&package).arg(&metadata).status().unwrap().success());
    assert!(
        command()
            .arg("verify")
            .arg(&package)
            .arg(&metadata)
            .env("KIT_CIRCUIT_SIGNING_KEY", encoding.encode(secret))
            .env("KIT_CIRCUIT_KEY_ID", "kit-1")
            .status()
            .unwrap()
            .success()
    );
    assert!(
        command()
            .arg("verify")
            .arg(&package)
            .arg(&metadata)
            .env("KIT_CIRCUIT_PUBLIC_KEY", encoding.encode(key.verifying_key().to_bytes()))
            .env("KIT_CIRCUIT_KEY_ID", "kit-1")
            .status()
            .unwrap()
            .success()
    );
    let other = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
    assert!(
        !command()
            .arg("verify")
            .arg(&package)
            .arg(&metadata)
            .env("KIT_CIRCUIT_PUBLIC_KEY", encoding.encode(other.verifying_key().to_bytes()))
            .env("KIT_CIRCUIT_KEY_ID", "kit-1")
            .status()
            .unwrap()
            .success()
    );
}
