# MCP Circuit

The MCP Circuit provides a local, project-scoped Model Context Protocol server
over STDIO. It exposes real Kit project, scene, and Circuit data to external
development tools without requiring an AI provider or network service.

Run it from a Kit project with:

```bash
cargo run -p kit_mcp -- --stdio
```

The server supports MCP initialization, tool/resource discovery, project
creation and inspection, scene creation/listing/inspection, entity creation,
renaming, deletion and transform updates, plus component add/remove/property
updates, Circuit toggling, component discovery, asset/script inspection and
creation, project/scene validation, project structure/capability discovery,
asset copy/move/rename/delete, and named project checkpoints. Mutations are
validated and written through Kit's native `.kscene` serialization.

The server reports live runtime control, physics queries, and viewport capture
as unavailable in headless STDIO mode rather than returning fabricated data.

