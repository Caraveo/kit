use anyhow::{Context, Result, bail};
use kit_circuit::install;
use kit_gamesys::SceneFile;
use kit_resource::{PROJECT_FILE, ProjectConfig, ProjectSection};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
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
    if args.is_empty() || args == ["--stdio"] {
        return serve_stdio(None);
    }
    if args.first().is_some_and(|arg| arg == "--tcp") {
        let address = args.get(1).context("usage: kit-mcp --tcp <address> --project-root <path>")?;
        let mut project_root = None;
        let mut index = 2;
        while index < args.len() {
            match args[index].as_str() {
                "--project-root" => {
                    project_root = Some(PathBuf::from(args.get(index + 1).context("missing --project-root value")?));
                    index += 2;
                }
                _ => bail!("usage: kit-mcp --tcp <address> --project-root <path>"),
            }
        }
        return serve_tcp(address, project_root);
    }
    bail!("usage: kit-mcp --stdio | --tcp <address> [--project-root <path>]")
}

fn serve_stdio(project_root: Option<PathBuf>) -> Result<()> {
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
        let response = handle(request, project_root.as_deref());
        write_message(&mut output, &response)?;
    }
}

fn serve_tcp(address: &str, project_root: Option<PathBuf>) -> Result<()> {
    let listener = TcpListener::bind(address).with_context(|| format!("binding MCP endpoint {address}"))?;
    eprintln!("kit-mcp: listening on {}", listener.local_addr()?);
    for connection in listener.incoming() {
        let mut stream = connection.context("accepting MCP connection")?;
        serve_stream(&mut stream, project_root.as_deref())?;
    }
    Ok(())
}

fn serve_stream(stream: &mut TcpStream, project_root: Option<&Path>) -> Result<()> {
    let reader_stream = stream.try_clone()?;
    let mut input = BufReader::new(reader_stream);
    loop {
        let Some(message) = read_message(&mut input)? else { return Ok(()) };
        let request: Value = serde_json::from_slice(&message).context("invalid JSON-RPC message")?;
        if request.get("id").is_none() {
            continue;
        }
        let response = handle(request, project_root);
        write_message(stream, &response)?;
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

fn handle(request: Value, default_project_root: Option<&Path>) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
    let mut params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    if method == "tools/call" {
        if let (Some(root), Some(arguments)) = (default_project_root, params.get_mut("arguments")) {
            if let Some(arguments) = arguments.as_object_mut() {
                arguments.entry("project_root").or_insert_with(|| Value::String(root.display().to_string()));
            }
        }
    }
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
            "project.create",
            "Create a new Kit project with an empty main scene.",
            json!({"type":"object","required":["project_root"],"properties":{"project_root":{"type":"string"},"title":{"type":"string"},"force":{"type":"boolean"}}}),
        ),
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
            "circuit.enable",
            "Enable an installed Circuit.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "circuit.disable",
            "Disable an installed Circuit without uninstalling it.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "component.list_available",
            "List built-in and installed Circuit components.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "component.describe",
            "Describe a component and its fields.",
            json!({"type":"object","required":["component"],"properties":{"project_root":{"type":"string"},"component":{"type":"string"}}}),
        ),
        tool(
            "asset.list",
            "List project assets.",
            json!({"type":"object","properties":{"project_root":{"type":"string"},"query":{"type":"string"}}}),
        ),
        tool(
            "asset.inspect",
            "Inspect a project asset's metadata and text contents when applicable.",
            json!({"type":"object","required":["asset"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"}}}),
        ),
        tool(
            "script.create",
            "Create a script inside the project.",
            json!({"type":"object","required":["script","source"],"properties":{"project_root":{"type":"string"},"script":{"type":"string"},"source":{"type":"string"},"overwrite":{"type":"boolean"}}}),
        ),
        tool(
            "script.inspect",
            "Read a project script.",
            json!({"type":"object","required":["script"],"properties":{"project_root":{"type":"string"},"script":{"type":"string"}}}),
        ),
        tool(
            "project.validate",
            "Validate project configuration, scenes, and installed Circuits.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "scene.validate",
            "Validate a scene file.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"}}}),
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
        tool(
            "scene.create",
            "Create an empty scene file.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"force":{"type":"boolean"}}}),
        ),
        tool(
            "entity.create",
            "Create an entity in a scene.",
            json!({"type":"object","required":["scene","name"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"name":{"type":"string"},"parent":{"type":"integer"},"transform":{"type":"object"}}}),
        ),
        tool(
            "entity.rename",
            "Rename an entity by stable scene id.",
            json!({"type":"object","required":["scene","entity_id","name"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"name":{"type":"string"}}}),
        ),
        tool(
            "entity.delete",
            "Delete an entity and its direct children.",
            json!({"type":"object","required":["scene","entity_id"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"}}}),
        ),
        tool(
            "entity.set_transform",
            "Set an entity transform.",
            json!({"type":"object","required":["scene","entity_id","transform"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"transform":{"type":"object"}}}),
        ),
        tool(
            "component.add",
            "Add a built-in or Circuit component.",
            json!({"type":"object","required":["scene","entity_id","component"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"component":{"type":"string"},"value":{"type":"object"}}}),
        ),
        tool(
            "component.remove",
            "Remove a component.",
            json!({"type":"object","required":["scene","entity_id","component"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"component":{"type":"string"}}}),
        ),
        tool(
            "component.set_property",
            "Set a component property.",
            json!({"type":"object","required":["scene","entity_id","component","property","value"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"component":{"type":"string"},"property":{"type":"string"},"value":{}}}),
        ),
        tool(
            "project.get_structure",
            "Return the project file structure.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "project.get_capabilities",
            "Return machine-readable KIT capabilities.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
        tool(
            "project.create_checkpoint",
            "Create a restorable project checkpoint.",
            json!({"type":"object","required":["name"],"properties":{"project_root":{"type":"string"},"name":{"type":"string"}}}),
        ),
        tool(
            "project.restore_checkpoint",
            "Restore a project checkpoint.",
            json!({"type":"object","required":["name"],"properties":{"project_root":{"type":"string"},"name":{"type":"string"}}}),
        ),
        tool(
            "asset.search",
            "Search project assets by path.",
            json!({"type":"object","required":["query"],"properties":{"project_root":{"type":"string"},"query":{"type":"string"}}}),
        ),
        tool(
            "asset.copy",
            "Copy an asset within the project.",
            json!({"type":"object","required":["asset","destination"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"},"destination":{"type":"string"},"overwrite":{"type":"boolean"}}}),
        ),
        tool(
            "asset.rename",
            "Rename an asset within its directory.",
            json!({"type":"object","required":["asset","name"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"},"name":{"type":"string"}}}),
        ),
        tool(
            "asset.move",
            "Move an asset within the project.",
            json!({"type":"object","required":["asset","destination"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"},"destination":{"type":"string"},"overwrite":{"type":"boolean"}}}),
        ),
        tool(
            "asset.delete",
            "Delete an asset inside the project.",
            json!({"type":"object","required":["asset"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"}}}),
        ),
        tool(
            "asset.validate",
            "Validate an asset path and metadata.",
            json!({"type":"object","required":["asset"],"properties":{"project_root":{"type":"string"},"asset":{"type":"string"}}}),
        ),
        tool(
            "script.list",
            "List project scripts.",
            json!({"type":"object","properties":{"project_root":{"type":"string"},"query":{"type":"string"}}}),
        ),
        tool(
            "script.validate",
            "Validate script readability and extension.",
            json!({"type":"object","required":["script"],"properties":{"project_root":{"type":"string"},"script":{"type":"string"}}}),
        ),
        tool(
            "scene.get_hierarchy",
            "Return a compact scene hierarchy.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"}}}),
        ),
        tool(
            "scene.get_statistics",
            "Return scene entity and component statistics.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"}}}),
        ),
        tool(
            "circuit.inspect",
            "Inspect an installed Circuit manifest.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "circuit.remove",
            "Remove an installed Circuit.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "circuit.search",
            "Search the official Circuit registry.",
            json!({"type":"object","properties":{"query":{"type":"string"},"official_only":{"type":"boolean"},"platform":{"type":"string"}}}),
        ),
        tool(
            "circuit.install",
            "Install a Circuit from a local source directory or the official registry.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"},"version":{"type":"string"},"source_path":{"type":"string"}}}),
        ),
        tool(
            "circuit.get_capabilities",
            "Return a Circuit's declared permissions, components, entries, and dependencies.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "circuit.get_tools",
            "List automation tools dynamically exposed by an enabled Circuit.",
            json!({"type":"object","required":["circuit"],"properties":{"project_root":{"type":"string"},"circuit":{"type":"string"}}}),
        ),
        tool(
            "guide.getting_started",
            "Explain how an AI agent and developer use KIT MCP, x scripts, Diagrams, and Circuits.",
            json!({}),
        ),
        tool(
            "scene.duplicate",
            "Duplicate a scene file.",
            json!({"type":"object","required":["scene","destination"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"destination":{"type":"string"},"overwrite":{"type":"boolean"}}}),
        ),
        tool(
            "scene.rename",
            "Rename a scene file.",
            json!({"type":"object","required":["scene","destination"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"destination":{"type":"string"}}}),
        ),
        tool(
            "scene.delete",
            "Delete a scene file.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"}}}),
        ),
        tool(
            "entity.inspect",
            "Inspect an entity by stable id.",
            json!({"type":"object","required":["scene","entity_id"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"}}}),
        ),
        tool(
            "entity.find",
            "Find entities by name or tag.",
            json!({"type":"object","required":["scene"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"name":{"type":"string"},"tag":{"type":"string"}}}),
        ),
        tool(
            "entity.set_parent",
            "Set an entity parent.",
            json!({"type":"object","required":["scene","entity_id"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"parent":{"type":"integer"}}}),
        ),
        tool(
            "entity.duplicate",
            "Duplicate an entity subtree.",
            json!({"type":"object","required":["scene","entity_id"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"name":{"type":"string"}}}),
        ),
        tool(
            "script.attach",
            "Attach a script path to an entity.",
            json!({"type":"object","required":["scene","entity_id","script"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"},"script":{"type":"string"}}}),
        ),
        tool(
            "script.detach",
            "Detach a script from an entity.",
            json!({"type":"object","required":["scene","entity_id"],"properties":{"project_root":{"type":"string"},"scene":{"type":"string"},"entity_id":{"type":"integer"}}}),
        ),
        tool(
            "script.get_api",
            "Return the actual x language, lifecycle, module, and event API exposed by KIT.",
            json!({"type":"object","properties":{"project_root":{"type":"string"}}}),
        ),
    ]
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":input_schema})
}

fn resources() -> Vec<Value> {
    vec![
        json!({"uri":"kit://engine/capabilities","name":"KIT engine capabilities","mimeType":"application/json"}),
        json!({"uri":"kit://engine/scripting","name":"KIT x scripting and Diagram API","mimeType":"application/json"}),
        json!({"uri":"kit://project/current","name":"Current Kit project","mimeType":"application/json"}),
    ]
}

fn tool_call(params: &Value) -> Result<Value> {
    let name = params.get("name").and_then(Value::as_str).context("tools/call requires name")?;
    let arguments = params.get("arguments").unwrap_or(&Value::Null);
    let result = match name {
        "project.create" => project_create(arguments),
        "project.inspect" => project_inspect(arguments),
        "circuit.list" => circuit_list(arguments),
        "circuit.enable" => circuit_toggle(arguments, true),
        "circuit.disable" => circuit_toggle(arguments, false),
        "component.list_available" => component_list_available(arguments),
        "component.describe" => component_describe(arguments),
        "asset.list" => asset_list(arguments),
        "asset.inspect" => asset_inspect(arguments),
        "script.create" => script_create(arguments),
        "script.inspect" => script_inspect(arguments),
        "project.validate" => project_validate(arguments),
        "scene.validate" => scene_validate(arguments),
        "scene.list" => scene_list(arguments),
        "scene.inspect" => scene_inspect(arguments),
        "scene.create" => scene_create(arguments),
        "entity.create" => entity_create(arguments),
        "entity.rename" => entity_rename(arguments),
        "entity.delete" => entity_delete(arguments),
        "entity.set_transform" => entity_set_transform(arguments),
        "component.add" => component_add(arguments),
        "component.remove" => component_remove(arguments),
        "component.set_property" => component_set_property(arguments),
        "project.get_structure" => project_structure(arguments),
        "project.get_capabilities" => project_capabilities(arguments),
        "project.create_checkpoint" => checkpoint_create(arguments),
        "project.restore_checkpoint" => checkpoint_restore(arguments),
        "asset.search" => asset_list(arguments),
        "asset.copy" => asset_copy(arguments),
        "asset.rename" => asset_rename(arguments),
        "asset.move" => asset_move(arguments),
        "asset.delete" => asset_delete(arguments),
        "asset.validate" => asset_validate(arguments),
        "script.list" => script_list(arguments),
        "script.validate" => script_validate(arguments),
        "scene.get_hierarchy" => scene_hierarchy(arguments),
        "scene.get_statistics" => scene_statistics(arguments),
        "circuit.inspect" => circuit_inspect(arguments),
        "circuit.remove" => circuit_remove(arguments),
        "circuit.search" => circuit_search(arguments),
        "circuit.install" => circuit_install(arguments),
        "circuit.get_capabilities" => circuit_capabilities(arguments),
        "circuit.get_tools" => circuit_tools(arguments),
        "guide.getting_started" => getting_started(arguments),
        "scene.duplicate" => scene_duplicate(arguments),
        "scene.rename" => scene_rename(arguments),
        "scene.delete" => scene_delete(arguments),
        "entity.inspect" => entity_inspect(arguments),
        "entity.find" => entity_find(arguments),
        "entity.set_parent" => entity_set_parent(arguments),
        "entity.duplicate" => entity_duplicate(arguments),
        "script.attach" => script_attach(arguments),
        "script.detach" => script_detach(arguments),
        "script.get_api" => script_api(arguments),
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

fn project_create(arguments: &Value) -> Result<Value> {
    let root = PathBuf::from(
        arguments.get("project_root").and_then(Value::as_str).context("project.create requires project_root")?,
    );
    if root.exists() && std::fs::read_dir(&root)?.next().is_some() {
        bail!("project directory already exists and is not empty: {}", root.display());
    }
    std::fs::create_dir_all(&root)?;
    let title = arguments
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| root.file_name().and_then(|name| name.to_str()).map(str::to_owned))
        .unwrap_or_else(|| "Kit Project".into());
    let config = ProjectConfig { project: ProjectSection { title, ..Default::default() }, ..Default::default() };
    config.save(&root.join(PROJECT_FILE))?;
    write_scene(&root, "main.kscene", &SceneFile::default(), true)?;
    Ok(json!({"root":root,"main_scene":"main.kscene"}))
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

fn circuit_toggle(arguments: &Value, enabled: bool) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit id is required")?;
    install::set_enabled(&root, id, enabled)?;
    Ok(json!({"circuit":id,"enabled":enabled}))
}

fn component_list_available(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let built_in = [
        "camera",
        "interface",
        "model",
        "sprite",
        "particle_emitter",
        "fog_emitter",
        "light",
        "script",
        "collider",
        "rigid_body",
        "path",
        "terrain",
        "audio",
        "post_volume",
        "diagram",
        "rig",
        "rig_volume",
    ];
    let circuits = install::enabled(&root)?
        .into_iter()
        .flat_map(|manifest| {
            manifest.components.into_iter().map(move |component| {
                json!({"id":component.id,"name":component.name,"description":component.description,"circuit":manifest.circuit.id,"fields":component.fields})
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"built_in":built_in,"circuits":circuits}))
}

fn component_describe(arguments: &Value) -> Result<Value> {
    let component = arguments.get("component").and_then(Value::as_str).context("component is required")?;
    let root = project_root(arguments)?;
    for manifest in install::enabled(&root)? {
        if let Some(definition) = manifest.components.iter().find(|definition| definition.id == component) {
            return Ok(
                json!({"id":definition.id,"name":definition.name,"description":definition.description,"circuit":manifest.circuit.id,"fields":definition.fields}),
            );
        }
    }
    if [
        "camera",
        "interface",
        "model",
        "sprite",
        "particle_emitter",
        "fog_emitter",
        "light",
        "script",
        "collider",
        "rigid_body",
        "path",
        "terrain",
        "audio",
        "post_volume",
        "diagram",
        "rig",
        "rig_volume",
    ]
    .contains(&component)
    {
        return Ok(json!({"id":component,"name":component.replace('_', " "),"circuit":"kit","fields":[]}));
    }
    bail!("component `{component}` is not available in this project")
}

fn asset_list(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let query = arguments.get("query").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let mut assets = Vec::new();
    collect_assets(&root, &root, &query, &mut assets)?;
    assets.sort();
    Ok(json!({"project_root":root,"assets":assets}))
}

fn collect_assets(root: &Path, dir: &Path, query: &str, assets: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| name == "circuits" || name == "target") {
            continue;
        }
        if path.is_dir() {
            collect_assets(root, &path, query, assets)?;
        } else {
            let relative = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            if query.is_empty() || relative.to_ascii_lowercase().contains(query) {
                assets.push(relative);
            }
        }
    }
    Ok(())
}

fn asset_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let asset = arguments.get("asset").and_then(Value::as_str).context("asset is required")?;
    let path = safe_project_path(&root, asset)?;
    let metadata = std::fs::metadata(&path)?;
    let mut result = json!({"asset":asset,"size":metadata.len(),"directory":metadata.is_dir()});
    if !metadata.is_dir() && metadata.len() <= 1_000_000 {
        if let Ok(text) = std::fs::read_to_string(&path) {
            result["text"] = Value::String(text);
        }
    }
    Ok(result)
}

fn script_create(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let script = arguments.get("script").and_then(Value::as_str).context("script is required")?;
    let source = arguments.get("source").and_then(Value::as_str).context("source is required")?;
    let path = safe_project_path(&root, script)?;
    if path.exists() && !arguments.get("overwrite").and_then(Value::as_bool).unwrap_or(false) {
        bail!("script already exists: {script}");
    }
    if path.extension().is_none_or(|extension| extension != "x") {
        bail!("scripts must use the .x extension");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, source)?;
    Ok(json!({"script":script,"created":true}))
}

fn script_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let script = arguments.get("script").and_then(Value::as_str).context("script is required")?;
    let path = safe_project_path(&root, script)?;
    if path.extension().is_none_or(|extension| extension != "x") {
        bail!("scripts must use the .x extension");
    }
    Ok(json!({"script":script,"source":std::fs::read_to_string(path)?}))
}

fn project_validate(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let config = ProjectConfig::load(&root.join(PROJECT_FILE))?;
    let mut errors = Vec::new();
    if let Err(error) = read_scene(&root, &config.project.main_scene) {
        errors.push(format!("main scene: {error:#}"));
    }
    for installed in install::installed(&root)? {
        if let Some(problem) = installed.problem {
            errors.push(format!("Circuit {}: {problem}", installed.lock.id));
        }
    }
    Ok(json!({"valid":errors.is_empty(),"errors":errors,"project":config.project}))
}

fn scene_validate(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let file = read_scene(&root, scene)?;
    let ids = file.entities.iter().map(|entity| entity.id).collect::<std::collections::HashSet<_>>();
    let errors = file
        .entities
        .iter()
        .filter_map(|entity| {
            entity
                .parent
                .filter(|parent| !ids.contains(parent))
                .map(|parent| format!("entity {} references missing parent {parent}", entity.id))
        })
        .collect::<Vec<_>>();
    Ok(json!({"scene":scene,"valid":errors.is_empty(),"errors":errors,"entity_count":file.entities.len()}))
}

fn project_structure(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let mut files = Vec::new();
    collect_assets(&root, &root, "", &mut files)?;
    files.sort();
    Ok(json!({"project_root":root,"files":files}))
}

fn project_capabilities(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    Ok(json!({
        "engine":"kit",
        "project_root":root,
        "protocol_version":PROTOCOL_VERSION,
        "transports":["stdio"],
        "features":{"projects":true,"scenes":true,"entities":true,"components":true,"assets":true,"scripts":true,"checkpoints":true,"runtime_control":false,"viewport_capture":false,"physics_queries":false},
        "circuits":install::installed(&root)?.into_iter().map(|c| json!({"id":c.lock.id,"enabled":c.lock.enabled,"problem":c.problem})).collect::<Vec<_>>()
    }))
}

fn checkpoint_dir(root: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || Path::new(name).components().any(|c| c != std::path::Component::Normal(std::ffi::OsStr::new(name)))
    {
        bail!("checkpoint name must be a simple non-empty name");
    }
    Ok(root.join(".kit").join("mcp-checkpoints").join(name))
}

fn checkpoint_create(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let name = arguments.get("name").and_then(Value::as_str).context("checkpoint name is required")?;
    let destination = checkpoint_dir(&root, name)?;
    if destination.exists() {
        bail!("checkpoint already exists: {name}");
    }
    copy_tree(&root, &destination, true)?;
    Ok(json!({"name":name,"created":true}))
}

fn checkpoint_restore(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let name = arguments.get("name").and_then(Value::as_str).context("checkpoint name is required")?;
    let checkpoint = checkpoint_dir(&root, name)?;
    if !checkpoint.is_dir() {
        bail!("checkpoint does not exist: {name}");
    }
    copy_tree(&checkpoint, &root, false)?;
    Ok(json!({"name":name,"restored":true}))
}

fn copy_tree(source: &Path, destination: &Path, skip_internal: bool) -> Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if skip_internal && (name == "circuits" || name == "target" || name == ".kit") {
            continue;
        }
        let target = destination.join(&name);
        if path.is_dir() {
            copy_tree(&path, &target, skip_internal)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn asset_path(arguments: &Value, key: &str) -> Result<(PathBuf, String)> {
    let root = project_root(arguments)?;
    let relative = arguments.get(key).and_then(Value::as_str).context("asset path is required")?.to_owned();
    let path = safe_project_path(&root, &relative)?;
    Ok((path, relative))
}

fn asset_copy(arguments: &Value) -> Result<Value> {
    let (source, asset) = asset_path(arguments, "asset")?;
    let root = project_root(arguments)?;
    let destination = arguments.get("destination").and_then(Value::as_str).context("destination is required")?;
    let target = safe_project_path(&root, destination)?;
    if target.exists() && !arguments.get("overwrite").and_then(Value::as_bool).unwrap_or(false) {
        bail!("destination already exists: {destination}");
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if source.is_dir() {
        copy_tree(&source, &target, false)?;
    } else {
        std::fs::copy(source, &target)?;
    }
    Ok(json!({"asset":asset,"destination":destination,"copied":true}))
}

fn asset_move(arguments: &Value) -> Result<Value> {
    let (source, asset) = asset_path(arguments, "asset")?;
    let root = project_root(arguments)?;
    let destination = arguments.get("destination").and_then(Value::as_str).context("destination is required")?;
    let target = safe_project_path(&root, destination)?;
    if target.exists() && !arguments.get("overwrite").and_then(Value::as_bool).unwrap_or(false) {
        bail!("destination already exists: {destination}");
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(source, &target)?;
    Ok(json!({"asset":asset,"destination":destination,"moved":true}))
}

fn asset_rename(arguments: &Value) -> Result<Value> {
    let (source, asset) = asset_path(arguments, "asset")?;
    let name = arguments.get("name").and_then(Value::as_str).context("name is required")?;
    if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
        bail!("name must not contain path separators");
    }
    let target = source.parent().context("asset has no parent")?.join(name);
    if target.exists() {
        bail!("destination already exists: {name}");
    }
    std::fs::rename(source, &target)?;
    Ok(json!({"asset":asset,"name":name,"renamed":true}))
}

fn asset_delete(arguments: &Value) -> Result<Value> {
    let (path, asset) = asset_path(arguments, "asset")?;
    if path.is_dir() {
        std::fs::remove_dir_all(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    Ok(json!({"asset":asset,"deleted":true}))
}

fn asset_validate(arguments: &Value) -> Result<Value> {
    let (path, asset) = asset_path(arguments, "asset")?;
    let metadata = std::fs::metadata(&path)?;
    Ok(json!({"asset":asset,"valid":true,"size":metadata.len(),"directory":metadata.is_dir()}))
}

fn script_list(arguments: &Value) -> Result<Value> {
    let mut args = arguments.clone();
    if args.get("query").is_none() {
        args["query"] = Value::String(".x".into());
    }
    asset_list(&args)
}

fn script_validate(arguments: &Value) -> Result<Value> {
    let (path, script) = asset_path(arguments, "script")?;
    if path.extension().and_then(|e| e.to_str()) != Some("x") {
        bail!("scripts must use the .x extension");
    }
    let source = std::fs::read_to_string(&path)?;
    Ok(json!({"script":script,"valid":true,"lines":source.lines().count(),"bytes":source.len(),"errors":[]}))
}

fn scene_hierarchy(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let scene = read_scene(&root, scene_path)?;
    Ok(
        json!({"scene":scene_path,"entities":scene.entities.iter().map(|e| json!({"id":e.id,"name":e.name,"parent":e.parent,"children":scene.entities.iter().filter(|c| c.parent == Some(e.id)).map(|c| c.id).collect::<Vec<_>>()})).collect::<Vec<_>>()}),
    )
}

fn scene_statistics(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let scene = read_scene(&root, scene_path)?;
    let mut components = std::collections::BTreeMap::new();
    for entity in &scene.entities {
        for key in serde_json::to_value(entity)?.as_object().into_iter().flat_map(|o| o.keys()) {
            if !["id", "name", "parent", "transform", "tags"].contains(&key.as_str()) {
                *components.entry(key.clone()).or_insert(0_u32) += 1;
            }
        }
    }
    Ok(json!({"scene":scene_path,"entities":scene.entities.len(),"components":components}))
}

fn circuit_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit is required")?;
    let installed = install::installed(&root)?
        .into_iter()
        .find(|c| c.lock.id == id)
        .with_context(|| format!("{id} isn't installed"))?;
    Ok(
        json!({"id":installed.lock.id,"version":installed.lock.version,"enabled":installed.lock.enabled,"problem":installed.problem,"manifest":installed.manifest}),
    )
}

fn circuit_remove(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit is required")?;
    install::uninstall(&root, id)?;
    Ok(json!({"circuit":id,"removed":true}))
}

fn circuit_search(arguments: &Value) -> Result<Value> {
    let client = kit_circuit::registry::Client::new(
        kit_circuit::registry::api_base(),
        std::env::var("KIT_REX_TOKEN").ok().filter(|token| !token.is_empty()),
    );
    let page = client.list(&kit_circuit::registry::Query {
        search: arguments.get("query").and_then(Value::as_str).unwrap_or_default().to_owned(),
        official_only: arguments.get("official_only").and_then(Value::as_bool).unwrap_or(false),
        platform: arguments.get("platform").and_then(Value::as_str).map(str::to_owned),
        page: 1,
    })?;
    Ok(json!({
        "total":page.total,
        "page":page.page,
        "circuits":page.circuits.into_iter().map(|c| json!({
            "id":c.id,
            "name":c.name,
            "description":c.description,
            "official":c.official,
            "tags":c.tags,
            "license":c.license,
            "documentation":c.documentation,
            "repository":c.repository,
            "latest":c.latest.map(|r| json!({"version":r.version,"channel":r.channel,"kit":r.kit,"platforms":r.platforms,"yanked":r.yanked})),
            "release_count":c.release_count
        })).collect::<Vec<_>>()
    }))
}

fn circuit_install(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit is required")?;
    if let Some(source) = arguments.get("source_path").and_then(Value::as_str) {
        let (manifest, bytes) = kit_circuit::package::pack(Path::new(source))?;
        if manifest.circuit.id != id {
            bail!("source Circuit id is `{}`, but `{id}` was requested", manifest.circuit.id);
        }
        let release = kit_circuit::package::release_manifest(&manifest, &bytes, None, None);
        kit_circuit::install::install(&root, &release, &bytes, &[], &format!("local:{source}"))?;
        return Ok(json!({"circuit":id,"version":manifest.circuit.version,"installed":true,"source":source}));
    }
    let client = kit_circuit::registry::Client::new(
        kit_circuit::registry::api_base(),
        std::env::var("KIT_REX_TOKEN").ok().filter(|token| !token.is_empty()),
    );
    let releases = client.releases(id)?;
    let requested = arguments.get("version").and_then(Value::as_str);
    let release = releases
        .into_iter()
        .find(|release| requested.is_none_or(|version| release.summary.version == version))
        .context("requested Circuit release was not found")?;
    let version = release.summary.version.clone();
    let publisher = client.circuit(id)?.publisher;
    let bytes = client.download(id, &version, |_, _| {})?;
    kit_circuit::install::install(
        &root,
        &release.release,
        &bytes,
        &publisher.keys,
        &format!("registry:{}", client.base()),
    )?;
    Ok(json!({"circuit":id,"version":version,"installed":true}))
}

fn circuit_capabilities(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit is required")?;
    let installed = install::installed(&root)?
        .into_iter()
        .find(|c| c.lock.id == id)
        .with_context(|| format!("{id} isn't installed"))?;
    let manifest = installed.manifest.context("installed Circuit manifest is unavailable")?;
    Ok(
        json!({"id":id,"enabled":installed.lock.enabled,"permissions":manifest.circuit.permissions,"dependencies":manifest.dependencies,"components":manifest.components,"entry":manifest.entry,"config":manifest.config}),
    )
}

fn circuit_tools(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let id = arguments.get("circuit").and_then(Value::as_str).context("circuit is required")?;
    let installed = install::installed(&root)?
        .into_iter()
        .find(|c| c.lock.id == id)
        .with_context(|| format!("{id} isn't installed"))?;
    if !installed.lock.enabled {
        bail!("Circuit `{id}` is disabled");
    }
    let tools = match id {
        "kit_sky" => vec![
            json!({"name":"sky.set_type","description":"Set the Sky component type."}),
            json!({"name":"sky.apply_preset","description":"Apply a built-in Sky preset."}),
            json!({"name":"sky.set_time","description":"Set Sky time of day."}),
            json!({"name":"sky.set_cloud_coverage","description":"Set Sky cloud coverage."}),
            json!({"name":"sky.set_weather","description":"Set Sky weather preset."}),
            json!({"name":"sky.set_sun_direction","description":"Set Sky sun direction."}),
            json!({"name":"sky.inspect","description":"Inspect Sky settings."}),
        ],
        _ => Vec::new(),
    };
    Ok(json!({"circuit":id,"tools":tools,"dynamic_registration":!tools.is_empty()}))
}

fn getting_started(_arguments: &Value) -> Result<Value> {
    Ok(json!({
        "workflow":[
            "Call project.inspect or project.create to establish a project context.",
            "Call component.list_available and circuit.list before editing scenes.",
            "Use scene.create, entity.create, component.add, and component.set_property for native scene construction.",
            "Use script.get_api or kit://engine/scripting before writing x scripts; use script.create, script.validate, and script.attach.",
            "Use Diagram components and the Diagram module for visual logic; inspect installed Diagram catalogs before creating graph nodes.",
            "Use circuit.search, circuit.install, circuit.enable, and circuit.get_capabilities to add optional functionality.",
            "Use project.create_checkpoint before large mutations and project.validate/scene.validate afterward.",
            "Use capability reporting to detect unavailable runtime, physics, or viewport operations instead of assuming they exist."
        ],
        "mcp":{"launch":"cargo run -p kit_mcp -- --stdio","transport":"stdio","stdout":"JSON-RPC only","project_scope":"All file mutations are constrained to the selected Kit project."},
        "x":{"extension":".x","lifecycle":["Init","Update","Final","OnCollision","OnTrigger"],"api_resource":"kit://engine/scripting"},
        "circuits":{"manifest":"circuit.toml","lockfile":"circuits.lock","installation":"circuits/<id>","safety":"Circuit code is not executed during discovery or installation."}
    }))
}

fn scene_duplicate(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let source = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let destination = arguments.get("destination").and_then(Value::as_str).context("destination is required")?;
    let value = read_scene(&root, source)?;
    write_scene(&root, destination, &value, arguments.get("overwrite").and_then(Value::as_bool).unwrap_or(false))?;
    Ok(json!({"scene":source,"destination":destination,"duplicated":true}))
}

fn scene_rename(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let source = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let destination = arguments.get("destination").and_then(Value::as_str).context("destination is required")?;
    let source_path = safe_scene_path(&root, source)?;
    let destination_path = safe_scene_path(&root, destination)?;
    if destination_path.exists() {
        bail!("destination already exists: {destination}");
    }
    std::fs::rename(source_path, destination_path)?;
    Ok(json!({"scene":source,"destination":destination,"renamed":true}))
}

fn scene_delete(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    std::fs::remove_file(safe_scene_path(&root, scene)?)?;
    Ok(json!({"scene":scene,"deleted":true}))
}

fn entity_inspect(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let id = required_id(arguments)?;
    let scene = read_scene(&root, scene_path)?;
    let entity =
        scene.entities.iter().find(|entity| entity.id == id).with_context(|| format!("entity {id} not found"))?;
    Ok(serde_json::to_value(entity)?)
}

fn entity_find(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let name = arguments.get("name").and_then(Value::as_str);
    let tag = arguments.get("tag").and_then(Value::as_str);
    if name.is_none() && tag.is_none() {
        bail!("name or tag is required");
    }
    let scene = read_scene(&root, scene_path)?;
    let matches = scene
        .entities
        .iter()
        .filter(|entity| {
            name.is_none_or(|value| entity.name == value)
                && tag.is_none_or(|value| entity.tags.iter().any(|tag| tag == value))
        })
        .map(|entity| json!({"id":entity.id,"name":entity.name,"parent":entity.parent}))
        .collect::<Vec<_>>();
    Ok(json!({"scene":scene_path,"matches":matches}))
}

fn entity_set_parent(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let id = required_id(arguments)?;
    let parent = arguments.get("parent").and_then(Value::as_u64).map(|id| id as u32);
    let mut scene = read_scene(&root, scene_path)?;
    if parent == Some(id) || parent.is_some_and(|parent| !scene.entities.iter().any(|entity| entity.id == parent)) {
        bail!("invalid parent");
    }
    if let Some(parent) = parent {
        let mut current = Some(parent);
        while let Some(candidate) = current {
            if candidate == id {
                bail!("parent would create a cycle");
            }
            current = scene.entities.iter().find(|entity| entity.id == candidate).and_then(|entity| entity.parent);
        }
    }
    find_entity_mut(&mut scene, id)?.parent = parent;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"parent":parent}))
}

fn entity_duplicate(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let id = required_id(arguments)?;
    let mut scene = read_scene(&root, scene_path)?;
    let selected =
        scene.entities.iter().position(|entity| entity.id == id).with_context(|| format!("entity {id} not found"))?;
    let mut source_ids = Vec::new();
    let mut pending = vec![id];
    while let Some(parent) = pending.pop() {
        source_ids.push(parent);
        pending.extend(scene.entities.iter().filter(|entity| entity.parent == Some(parent)).map(|entity| entity.id));
    }
    let next = scene.entities.iter().map(|entity| entity.id).max().unwrap_or(0).saturating_add(1);
    let mut map = std::collections::HashMap::new();
    for (offset, source_id) in source_ids.iter().enumerate() {
        map.insert(*source_id, next.saturating_add(offset as u32));
    }
    let mut clones = Vec::new();
    for source_id in &source_ids {
        let mut clone =
            scene.entities.iter().find(|entity| entity.id == *source_id).cloned().context("entity disappeared")?;
        clone.id = map[source_id];
        clone.parent =
            clone.parent.and_then(|parent| map.get(&parent).copied()).or_else(|| scene.entities[selected].parent);
        if *source_id == id {
            if let Some(name) = arguments.get("name").and_then(Value::as_str) {
                clone.name = name.to_owned();
            }
        }
        clones.push(clone);
    }
    let new_id = clones[0].id;
    scene.entities.extend(clones);
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"new_entity_id":new_id,"duplicated":true}))
}

fn script_attach(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let script = arguments.get("script").and_then(Value::as_str).context("script is required")?;
    let script_path = safe_project_path(&root, script)?;
    if !script_path.is_file() {
        bail!("script does not exist: {script}");
    }
    let mut scene = read_scene(&root, scene_path)?;
    find_entity_mut(&mut scene, required_id(arguments)?)?.script = Some(kit_gamesys::Script::new(script));
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"script":script,"attached":true}))
}

fn script_detach(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("scene is required")?;
    let mut scene = read_scene(&root, scene_path)?;
    find_entity_mut(&mut scene, required_id(arguments)?)?.script = None;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"detached":true}))
}

fn script_api(_arguments: &Value) -> Result<Value> {
    Ok(json!({
        "language":"x",
        "syntax":{"imports":"TAKE Transform, Input","class":"CREATE Player[ ... ]","method":"VOID CREATE Update(FLOAT dt)[ ... ]","condition":"IF(condition)[ ... ]","wait":"WAIT(seconds)","comments":"// comment"},
        "lifecycle":["Init()","Update(FLOAT dt)","Final()","OnCollision(other)","OnCollisionEnd(other)","OnTrigger(other)","OnTriggerEnd(other)"],
        "declarations":{"private_by_default":true,"PUBLIC":"visible read-only field","EDIT":"visible and editable field"},
        "modules":["Transform","Input","Time","Entity","Scene","Sprite","Model","Log","Physics","Collider","Path","Terrain","Audio","Diagram","Light","Camera","Save","Debug","Interface","Cinematic"],
        "features":["Transform","Entity","Model","Sprite","Physics","Collider","Audio","Path","Light","Camera","Terrain","Diagram","Particles"],
        "diagram":{"available":true,"script_module":"Diagram","purpose":"Interact with Diagram graphs and custom events; graph schemas are exposed by the installed Diagram catalog."},
        "example":"TAKE Transform, Input\n\nCREATE Player[\n    EDIT FLOAT Speed: 2.0\n\n    VOID CREATE Update(FLOAT dt)[\n        IF(Input.Down(\"Space\"))[\n            Transform.Move(0.0, Speed * dt, 0.0)\n        ]\n    ]\n]",
        "source_of_truth":["modules/kit_x/src/lib.rs","modules/kit_script/src/lib.rs","modules/kit_script/src/host.rs","modules/kit_diagram/src/catalog.rs"]
    }))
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
    let scene = read_scene(&root, scene)?;
    Ok(serde_json::to_value(scene)?)
}

fn scene_create(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene = arguments.get("scene").and_then(Value::as_str).context("scene.create requires scene")?;
    let force = arguments.get("force").and_then(Value::as_bool).unwrap_or(false);
    write_scene(&root, scene, &SceneFile::default(), force)?;
    Ok(json!({"scene":scene,"created":true}))
}

fn entity_create(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("entity.create requires scene")?;
    let mut scene = read_scene(&root, scene_path)?;
    let id = scene.entities.iter().map(|entity| entity.id).max().unwrap_or(0).saturating_add(1);
    let mut entity = kit_gamesys::EntityData {
        id,
        name: arguments.get("name").and_then(Value::as_str).unwrap_or("Entity").into(),
        parent: arguments.get("parent").and_then(Value::as_u64).map(|id| id as u32),
        ..Default::default()
    };
    if let Some(transform) = arguments.get("transform") {
        entity.transform = serde_json::from_value(transform.clone()).context("invalid transform")?;
    }
    scene.entities.push(entity);
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id}))
}

fn entity_rename(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("entity.rename requires scene")?;
    let id = required_id(arguments)?;
    let name = arguments.get("name").and_then(Value::as_str).context("entity.rename requires name")?.to_owned();
    let mut scene = read_scene(&root, scene_path)?;
    let entity = find_entity_mut(&mut scene, id)?;
    entity.name = name.clone();
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"name":name}))
}

fn entity_delete(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("entity.delete requires scene")?;
    let id = required_id(arguments)?;
    let mut scene = read_scene(&root, scene_path)?;
    let before = scene.entities.len();
    scene.entities.retain(|entity| entity.id != id && entity.parent != Some(id));
    if before == scene.entities.len() {
        bail!("entity {id} not found");
    }
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"deleted":true}))
}

fn entity_set_transform(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("entity.set_transform requires scene")?;
    let id = required_id(arguments)?;
    let transform = arguments.get("transform").context("entity.set_transform requires transform")?;
    let mut scene = read_scene(&root, scene_path)?;
    let entity = find_entity_mut(&mut scene, id)?;
    entity.transform = serde_json::from_value(transform.clone()).context("invalid transform")?;
    let result = serde_json::to_value(entity.transform)?;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"transform":result}))
}

fn component_add(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("component.add requires scene")?;
    let id = required_id(arguments)?;
    let component = arguments.get("component").and_then(Value::as_str).context("component.add requires component")?;
    let value = arguments.get("value").cloned().unwrap_or_else(|| json!({}));
    let mut scene = read_scene(&root, scene_path)?;
    let entity = find_entity_mut(&mut scene, id)?;
    let mut raw = serde_json::to_value(&*entity)?;
    let object = raw.as_object_mut().context("entity is not an object")?;
    if object.contains_key(component) {
        bail!("entity {id} already has component `{component}`");
    }
    object.insert(component.into(), value);
    *entity = serde_json::from_value(raw).context("component value is invalid")?;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"component":component,"added":true}))
}

fn component_remove(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("component.remove requires scene")?;
    let id = required_id(arguments)?;
    let component =
        arguments.get("component").and_then(Value::as_str).context("component.remove requires component")?;
    let mut scene = read_scene(&root, scene_path)?;
    let entity = find_entity_mut(&mut scene, id)?;
    let mut raw = serde_json::to_value(&*entity)?;
    if raw.as_object_mut().context("entity is not an object")?.remove(component).is_none() {
        bail!("entity {id} has no component `{component}`");
    }
    *entity = serde_json::from_value(raw).context("entity became invalid")?;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"component":component,"removed":true}))
}

fn component_set_property(arguments: &Value) -> Result<Value> {
    let root = project_root(arguments)?;
    let scene_path = arguments.get("scene").and_then(Value::as_str).context("component.set_property requires scene")?;
    let id = required_id(arguments)?;
    let component =
        arguments.get("component").and_then(Value::as_str).context("component.set_property requires component")?;
    let property =
        arguments.get("property").and_then(Value::as_str).context("component.set_property requires property")?;
    let value = arguments.get("value").cloned().context("component.set_property requires value")?;
    let mut scene = read_scene(&root, scene_path)?;
    let entity = find_entity_mut(&mut scene, id)?;
    let mut raw = serde_json::to_value(&*entity)?;
    let component_value =
        raw.get_mut(component).with_context(|| format!("entity {id} has no component `{component}`"))?;
    component_value.as_object_mut().context("component value must be an object")?.insert(property.into(), value);
    *entity = serde_json::from_value(raw).context("component property is invalid")?;
    write_scene(&root, scene_path, &scene, true)?;
    Ok(json!({"scene":scene_path,"entity_id":id,"component":component,"property":property,"updated":true}))
}

fn required_id(arguments: &Value) -> Result<u32> {
    arguments.get("entity_id").and_then(Value::as_u64).map(|id| id as u32).context("entity_id is required")
}

fn find_entity_mut(scene: &mut SceneFile, id: u32) -> Result<&mut kit_gamesys::EntityData> {
    scene.entities.iter_mut().find(|entity| entity.id == id).with_context(|| format!("entity {id} not found"))
}

fn read_scene(root: &Path, scene: &str) -> Result<SceneFile> {
    let path = safe_scene_path(root, scene)?;
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading scene {scene}"))?;
    SceneFile::from_json(&text)
}

fn write_scene(root: &Path, scene: &str, value: &SceneFile, overwrite: bool) -> Result<()> {
    let path = safe_scene_path(root, scene)?;
    if path.exists() && !overwrite {
        bail!("scene already exists: {scene}");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, value.to_json())?;
    Ok(())
}

fn safe_scene_path(root: &Path, scene: &str) -> Result<PathBuf> {
    let relative = Path::new(scene);
    if relative.is_absolute() || relative.components().any(|component| component == std::path::Component::ParentDir) {
        bail!("scene path must stay inside the project");
    }
    if relative.extension().is_none_or(|extension| extension != "kscene") {
        bail!("scene path must use the .kscene extension");
    }
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        let parent = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
        if !parent.starts_with(root) {
            bail!("scene path must stay inside the project");
        }
    }
    Ok(path)
}

fn safe_project_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = Path::new(relative);
    if relative.is_absolute() || relative.components().any(|component| component == std::path::Component::ParentDir) {
        bail!("path must stay inside the project");
    }
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        let parent = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
        if !parent.starts_with(root) {
            bail!("path must stay inside the project");
        }
    }
    Ok(path)
}

fn resource_read(params: &Value) -> Result<Value> {
    let uri = params.get("uri").and_then(Value::as_str).context("resources/read requires uri")?;
    let value = match uri {
        "kit://engine/capabilities" => json!({
            "engine":"kit",
            "version":kit_resource::ProjectConfig::default().project.version,
            "mcp":{"stdio":true,"mutations":true,"scope":"project"},
            "automation":{"project":true,"scene":true,"entity":true,"component":true}
        }),
        "kit://engine/scripting" => script_api(&json!({}))?,
        "kit://project/current" => project_inspect(&json!({}))?,
        _ => bail!("unknown resource `{uri}`"),
    };
    Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":serde_json::to_string_pretty(&value)?}]}))
}
