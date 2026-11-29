use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use kit_shaders_compiler::Graph;

fn main() {
    if let Err(error) = run() {
        eprintln!("kit-shaders: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        bail!("usage: kit-shaders <compile-graph|compile-source> <input> <output.spv>");
    }
    let input = Path::new(&args[1]);
    let output = Path::new(&args[2]);
    if let (Ok(input_path), Ok(output_path)) = (input.canonicalize(), output.canonicalize()) {
        if input_path == output_path {
            bail!("input and output must be different files");
        }
    }
    let source = std::fs::read_to_string(input).with_context(|| format!("reading {}", input.display()))?;
    let words = match args[0].to_str() {
        Some("compile-graph") => {
            let graph: Graph =
                serde_json::from_str(&source).with_context(|| format!("reading graph {}", input.display()))?;
            kit_shaders_compiler::compile(&graph)?.spirv
        }
        Some("compile-source") => kit_graphics::compile_wgsl_spirv(&source, &input.display().to_string())?,
        _ => bail!("expected compile-graph or compile-source"),
    };
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let parent = output.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).with_context(|| format!("writing {}", output.display()))?;
    temporary.write_all(&bytes).with_context(|| format!("writing {}", output.display()))?;
    temporary.persist(output).with_context(|| format!("replacing {}", output.display()))?;
    Ok(())
}
