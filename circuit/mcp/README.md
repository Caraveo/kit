# MCP Circuit

The MCP Circuit provides a local, project-scoped Model Context Protocol server
over STDIO. It exposes real Kit project, scene, and Circuit data to external
development tools without requiring an AI provider or network service.

Run it from a Kit project with:

```bash
cargo run -p kit_mcp -- --stdio
```

The initial server supports MCP initialization, tool/resource discovery,
project inspection, scene listing and inspection, and installed-Circuit
inspection. Mutating operations will be added through the same validated
command surface.

