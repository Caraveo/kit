use anyhow::{Context, Result, bail};
use kit_circuit::install;
use kit_gamesys::SceneFile;
use kit_resource::{PROJECT_FILE, ProjectConfig};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const PROTOCOL_VERSION: &str = "2025-06-18";

fn main() {
    if let Err(error) = run() {
        eprintln!("kit-mcp: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() && args != ["--stdio"] {
        bail!("usage: kit-mcp --stdio");
    }
    serve_stdio()
}

fn serve_stdio() -> Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    loop {
        let Some(message) = read_message(&mut input)? else { return Ok(()) };
        let request: Value = serde_json::from_slice(&message).context("invalid JSON-RPC message")?;
        if request.get("id").is_none() {
            continue;
        }
        let response = handle(request);
        write_message(&mut output, &response)?;
    }
}

fn read_message(input: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        headers.push(line);
    }
    let length = headers
        .iter()
        .find_map(|line| line.strip_prefix("Content-Length:").or_else(|| line.strip_prefix("content-length:")))
        .map(str::trim)
        .context("MCP message is missing Content-Length")?
        .parse::<usize>()
        .context("invalid Content-Length")?;
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn write_message(output: &mut impl Write, message: &Value) -> Result<()> {
    let body = serde_json::to_vec(message)?;
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(&body)?;
    output.flush()?;
    Ok(())
}

fn handle(request: Value) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    match dispatch(method, &params) {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => json!({
            "jsonrpc":"2.0",
            "id":id,
            "error":{"code":-32602,"message":format!("{error:#}")}
        }),
    }
}

fn dispatch(method: &str, params: &Value) -> Result<Value> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {
                "tools": {"listChanged": false},
                "resources": {"subscribe": false, "listChanged": false},
                "prompts": {"listChanged": false}
            },
            "serverInfo": {"name":"kit-mcp","version":env!("CARGO_PKG_VERSION")}
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "resources/list" => Ok(json!({"resources": resources()})),
        "resources/read" => resource_read(params),
        "prompts/list" => Ok(json!({"prompts": []})),
        "tools/call" => tool_call(params),
        _ => bail!("method `{method}` is not supported"),
    }
}

fn tools() -> Vec<Value> {
    vec![
        tool(
            "project.inspect",
            "Inspect a Kit project configuration and its enabled Circuits.",
            json!({"type":"object","properties":{"project_root":{"type":"string","description":"Project directory; defaults to the server working directory."}}}),
        ),
        tool(
            "circuit.list",
            "List installed Circuits and manifest problems for a Kit project.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "scene.list",
            "List project scene files.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "scene.inspect",
            "Inspect a project scene and return its serialized entity hierarchy.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string","description":"Project-relative .kscene path."}}}),
        ),
    ]
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":input_schema})
}

fn resources() -> Vec<Value> {
    vec![
        json!({"uri":"kit://engine/capabilities","name":"KIT engine capabilities","mimeType":"application/json"}),
        json!({"uri":"kit://project/current","name":"Current Kit project","mimeType":"application/json"}),
    ]
}

fn tool_call(params: &Value) -> Result<Value> {
    let name = params.get("name").and_then(Value::as_str).context("tools/call requires name")?;
    let arguments = params.get("arguments").unwrap_or(&Value::Null);
    let result = match name {
        "project.inspect" => project_inspect(arguments),
        "circuit.list" => circuit_list(arguments),
        "scene.list" => scene_list(arguments),
        "scene.inspect" => scene_inspect(arguments),
        _ => bail!("unknown tool `{name}`"),
    }?;
    Ok(
        json!({"content":[{"type":"text","text":serde_json::to_string_pretty(&result)?}],"structuredContent":result,"isError":false}),
    )
}

fn project_root(arguments: &Value) -> Result<PathBuf> {
    let path =
        arguments.get("project_root").and_then(Value::as_str).map(PathBuf::from).unwrap_or(std::env::current_dir()?);
    let root = path.canonicalize().with_context(|| format!("project root does not exist: {}", path.display()))?;
    if !root.join(PROJECT_FILE).is_file() {
        bail!("{} is not a Kit project (missing {PROJECT_FILE})", root.display());
    }
    Ok(root)
}

fn project_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let config = ProjectConfig::load(&root.join(PROJECT_FILE))?;
    let circuits = install::installed(&root)?
        .into_iter()
        .map(|installed| {
            json!({
                "id": installed.lock.id,
                "version": installed.lock.version,
                "enabled": installed.lock.enabled,
                "source": installed.lock.source,
                "problem": installed.problem,
                "name": installed.manifest.map(|m| m.circuit.name)
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"root":root,"project":config,"circuits":circuits}))
}

fn circuit_list(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let circuits = install::installed(&root)?
        .into_iter()
        .map(|installed| {
            json!({
                "id": installed.lock.id,
                "version": installed.lock.version,
                "enabled": installed.lock.enabled,
                "source": installed.lock.source,
                "problem": installed.problem,
                "manifest": installed.manifest.map(|m| json!({"name":m.circuit.name,"description":m.circuit.description,"components":m.components}))
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"project_root":root,"circuits":circuits}))
}

fn scene_list(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let mut scenes = Vec::new();
    collect_scenes(&root, &root, &mut scenes)?;
    scenes.sort();
    Ok(json!({"project_root":root,"scenes":scenes}))
}

fn collect_scenes(root: &Path, dir: &Path, scenes: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| name == "circuits") {
            continue;
        }
        if path.is_dir() {
            collect_scenes(root, &path, scenes)?;
        } else if path.extension().is_some_and(|ext| ext == "kscene") {
            scenes.push(path.strip_prefix(root)?.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn scene_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene = arguments.get("scene").and_then(Value::as_str).context("scene.inspect requires scene")?;
    let path = root.join(scene);
    let canonical = path.canonicalize().with_context(|| format!("scene does not exist: {scene}"))?;
    if !canonical.starts_with(&root) || canonical.extension().is_none_or(|ext| ext != "kscene") {
        bail!("scene must be a project-local .kscene file");
    }
    let text = std::fs::read_to_string(&canonical)?;
    let scene = serde_json::from_str::<SceneFile>(&text).context("invalid scene JSON")?;
    Ok(serde_json::to_value(scene)?)
}

fn resource_read(params: &Value) -> Result<Value> {
    let uri = params.get("uri").and_then(Value::as_str).context("resources/read requires uri")?;
    let value = match uri {
        "kit://engine/capabilities" => json!({
            "engine":"kit",
            "version":kit_resource::ProjectConfig::default().project.version,
            "mcp":{"stdio":true,"mutations":false}
        }),
        "kit://project/current" => project_inspect(&json!({}))?,
        _ => bail!("unknown resource `{uri}`"),
    };
    Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":serde_json::to_string_pretty(&value)?}]}))
}
