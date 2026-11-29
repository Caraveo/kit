# MCP Circuit

The MCP Circuit provides a local, project-scoped Model Context Protocol server
over STDIO or a loopback TCP endpoint. It exposes real Kit project, scene, and
Circuit data to external development tools without requiring an AI provider or
public network service.

Run it from a Kit project with:

```bash
cargo run -p kit_mcp -- --stdio
```

MCP is a Circuit, not part of Kit: Kit's packages don't include `kit-mcp`.
The editor runs the server only when the open project has the MCP Circuit
installed and enabled, and only the Circuit's own signed server for this
computer (its native entry, verified like every native Circuit before it runs).
Without the Circuit nothing runs and no error is shown. When it runs, it uses
the shared project-scoped endpoint:

```bash
kit-mcp --tcp 127.0.0.1:42000 --project-root /path/to/project
```

The editor starts and stops that process when `Enable local MCP` and `Start MCP
automatically` are enabled (shown in Project Settings once the Circuit is
installed). Switching projects or changing either setting
restarts or stops the process immediately. The endpoint binds only to
`127.0.0.1`; it is not reachable from other machines.

The server supports MCP initialization, tool/resource discovery, project
creation and inspection, scene creation/listing/inspection, entity creation,
renaming, deletion and transform updates, plus component add/remove/property
updates, Circuit toggling, component discovery, asset/script inspection and
creation, project/scene validation, project structure/capability discovery,
asset copy/move/rename/delete, and named project checkpoints. Mutations are
validated and written through Kit's native `.kscene` serialization.

The server reports live runtime control, physics queries, and viewport capture
as unavailable in headless STDIO mode rather than returning fabricated data.

