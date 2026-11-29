use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn install(project_root: &Path, executable: &Path) -> Result<()> {
    let command = executable.to_string_lossy().to_string();
    if command_exists("codex") {
        run_client("codex", project_root, ["mcp", "add", "kit", "--", &command, "--stdio"])?;
    }
    if command_exists("claude") {
        run_client("claude", project_root, ["mcp", "add", "--scope", "local", "kit", "--", &command, "--stdio"])?;
    }
    if command_exists("code") {
        install_json_config(
            &project_root.join(".vscode/mcp.json"),
            "servers",
            &json!({"kit": {"command": command, "args": ["--stdio"]}}),
        )?;
    }
    if command_exists("gemini") {
        if let Some(home) = home_dir() {
        install_json_config(
            &home.join(".gemini/settings.json"),
            "mcpServers",
            &json!({"kit": {"command": command, "args": ["--stdio"]}}),
        )?;
        }
    }
    Ok(())
}

fn run_client<const N: usize>(client: &str, cwd: &Path, args: [&str; N]) -> Result<()> {
    let status = Command::new(client)
        .args(args)
        .current_dir(cwd)
        .status()
        .with_context(|| format!("starting {client} MCP configuration"))?;
    if !status.success() {
        bail!("{client} could not configure the Kit MCP server ({status})");
    }
    Ok(())
}

fn install_json_config(path: &Path, key: &str, server: &Value) -> Result<()> {
    let mut root = if path.is_file() {
        serde_json::from_str::<Value>(&std::fs::read_to_string(path)?)
            .with_context(|| format!("parsing {}", path.display()))?
    } else {
        json!({})
    };
    let object = root.as_object_mut().context("MCP configuration must be a JSON object")?;
    let servers = object.entry(key).or_insert_with(|| Value::Object(Map::new()));
    let servers = servers.as_object_mut().with_context(|| format!("{key} must be a JSON object"))?;
    if let Some(server) = server.as_object() {
        for (name, value) in server {
            servers.insert(name.clone(), value.clone());
        }
    }
    let parent = path.parent().context("MCP configuration has no parent directory")?;
    std::fs::create_dir_all(parent)?;
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&root)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn command_exists(command: &str) -> bool {
    Command::new(command).arg("--version").output().is_ok()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}
