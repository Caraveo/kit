# MCP Circuit 0.1.5

- Repackaged for the Kit 0.1.5 release.
- MCP is now only a Circuit: Kit's packages no longer include `kit-mcp`. The
  editor runs the server only from a project's installed, enabled MCP Circuit
  (its verified native entry for this computer), and does nothing, without
  errors, when the Circuit isn't installed.

- Added a local STDIO MCP server.
- Added project, scene, and installed-Circuit inspection tools.
- Added project creation and scene/entity/component mutation tools.
- Added engine and current-project MCP resources.
- Kept stdout reserved for framed JSON-RPC messages; diagnostics go to stderr.

