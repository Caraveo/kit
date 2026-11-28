use anyhow::{Context, Result, bail};
use kit_circuit::install;
use kit_gamesys::SceneFile;
use kit_resource::{PROJECT_FILE, ProjectConfig, ProjectSection};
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
        "project.create" => project_create(arguments),
        "project.inspect" => project_inspect(arguments),
        "circuit.list" => circuit_list(arguments),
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

fn resource_read(params: &Value) -> Result<Value> {
    let uri = params.get("uri").and_then(Value::as_str).context("resources/read requires uri")?;
    let value = match uri {
        "kit://engine/capabilities" => json!({
            "engine":"kit",
            "version":kit_resource::ProjectConfig::default().project.version,
            "mcp":{"stdio":true,"mutations":true,"scope":"project"},
            "automation":{"project":true,"scene":true,"entity":true,"component":true}
        }),
        "kit://project/current" => project_inspect(&json!({}))?,
        _ => bail!("unknown resource `{uri}`"),
    };
    Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":serde_json::to_string_pretty(&value)?}]}))
}
