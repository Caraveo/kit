# Hooks

**Hooks** are Kit's export platform modules: one folder per platform. Each folder's `hook.toml` tells the editor's **Export** wizard what the platform is, whether Kit can build it, and how.

Platform Hooks are distinct from Circuits and engine Modules. The generic
`kit.hook-manager` Circuit discovers and manages them through the existing
Circuit API. Hook packages declare their lifecycle, permissions, export
targets, runtime services and publishing capabilities; they must not receive
the developer's REX token or publishing secrets.

```
hook/
├─ linux/    windows/    mac/      ← desktop: Kit exports these itself
├─ web/                            ← WebGPU web builds: Kit exports it
├─ steam/                          ← Request access (Steamworks)
├─ android/  ios/                  ← planned
└─ xbox/  ps5/  ps4/  switch/      ← Request access (licensed console SDKs)
```

## Access levels

| `access` | Meaning | In Export |
|---|---|---|
| `open` | Kit builds it: Linux, Windows, Mac, Web. | **Ready** (or a short note if a player file is missing) |
| `request` | The platform holder licenses the tools, and you apply to them for access. | **Request access**: a button to their developer portal, plus the requirements |
| `planned` | Kit doesn't support it yet. | **Coming later**, with what's missing |

## `hook.toml`

```toml
id = "switch"                 # folder name
name = "Nintendo Switch"
icon = "🎮"
group = "console"             # desktop | web | mobile | console
access = "request"            # open | request | planned
summary = "One sentence shown in Export."
request_url = "https://developer.nintendo.com/"   # where to apply (request/planned)
request_label = "Apply on the Nintendo Developer Portal"
requirements = ["Approval from Nintendo", "…"]

# Only in installed (licensed) hooks:
[export]
command = "export"            # a program in the hook's folder
args = ["--project", "{project}", "--out", "{out}", "--title", "{title}", "--build-id", "{build_id}"]
```

The editor ships with the manifests in this folder built in.

### Capability metadata

An installed Hook may add a declarative `capabilities` section:

```toml
schema = 1
version = "0.1.0"
kit = ">=0.1.3, <0.2.0"
platforms = ["linux", "windows", "macos"]
permissions = ["project.read", "network.client"]

[capabilities.authentication]
rex = true
platform_identity = true
publishing = true

[capabilities.export]
targets = ["steam"]
formats = ["steampipe"]

[[capabilities.publishing.actions]]
id = "upload-build"
mode = "official-command"
description = "Upload through the developer-provided platform tooling."
```

Publishing actions are classified as `official-api`, `official-command`,
`local-preparation`, `guided-action` or `unsupported`. A guided action is never
reported as a completed remote operation.

## Installed hooks

A hook installed next to the editor replaces the built-in one with the same `id`. Kit looks in these places:

- `hook/<id>/` beside the `kit-editor` program;
- `Kit.app/Contents/Resources/hook/<id>/` on macOS;
- `/usr/share/kit/hook/<id>/` for Linux packages;
- the per-user Kit settings folder's `hook/<id>/` for Hook Manager installs.

This is how a **Request access** platform becomes exportable. Once you're approved, the platform's licensed Kit hook goes into, for example, `hook/switch/`. Its manifest has an `[export]` section, so the card turns **Ready**. When you export, Kit runs the command with:

| Placeholder | Value |
|---|---|
| `{project}` | the project folder |
| `{out}` | the output folder chosen in Export |
| `{title}` | the game's title |
| `{build_id}` | the editor's build ID (a hook's player must match it) |
| `{kit_dir}` | the folder containing the editor |

The command must exit with status 0 and leave the game in `{out}`. Its last line of output, or of its errors if it fails, is shown to the user. Refreshing the Export wizard reloads installed hooks, so a newly installed Steam hook is available without restarting Kit.

Kit never runs hooks from inside a project folder. Hooks are installed beside Kit, in its package resources, or in the per-user Kit settings folder, so opening a project from someone else can't run code on your computer.

## Installable Hooks (Hook Manager)

With the **Hook Manager** Circuit (`kit.hook-manager`) enabled in a project,
**Project → Hook Manager…** lists the Hooks in the Circuit API catalog and
installs them for your user: verified (size, SHA-256 and a Hook-specific
publisher signature, required when a Hook ships an exporter), unpacked
atomically into the Kit settings folder's `hook/<id>/`, with only the declared
exporter made executable. Nothing in a package runs while installing.
Removing a Hook never touches the projects' settings for it. External
exporters only run in projects that enable the Hook Manager.

### Manifest fields for packages

```toml
schema = 1
id = "steam"
name = "Steam"
group = "desktop"
access = "request"
version = "0.1.4"
kit = ">=0.1.4, <0.2.0"           # Kit versions it works with
hook_manager = ">=0.1.4"          # Hook Manager Circuit versions it works with
category = "game-platforms"
platforms = ["linux", "windows", "macos"]
architectures = ["x86_64", "aarch64"]
permissions = ["project.read", { id = "process.spawn", reason = "Runs your SteamCMD" }]
config_schema = "schemas/config.toml"   # the settings form Kit draws

[[optional_dependencies]]              # tools the developer provides (never bundled)
id = "steamcmd"
description = "SteamCMD from the Steamworks SDK"
url = "https://partner.steamgames.com/doc/sdk/uploading"

[export]
command = "bin/{target}/kit-hook-steam"   # {target}: linux-x86_64, windows-x86_64, macos-aarch64…
protocol = 1                              # staged protocol (below)
builds = ["windows", "linux", "mac"]      # Kit builds the Hook packages
builds_setting = "platforms.targets"      # which of them this project wants
```

### Settings form

`config_schema` points at a TOML file of `[[section]]`s and
`[[section.field]]`s (`type` = `text`, `multiline`, `number`, `bool`,
`choice`, `multi-choice`, `list` or `path`; `required`, `format = "digits" |
"id"`, `min`/`max`, `max_length`, `options`, `default`, `default_from =
"project.title" | "project.version"`, `visible_if`, `help`, `url`, and
`fulfilment = "local" | "official-api" | "manual"`). Kit draws it natively in
Export and stores values per project in `hooks.settings.toml`, one table per
Hook. Credentials never belong there.

### Staged protocol (`protocol = 1`)

Kit runs `<program> <stage> --request <request.json>` in a private job folder
with no shell, as the leader of its own process group. Stages: `validate`,
`package`, `preview`, `upload`, `sign-in`, `sign-out`. The request
(`kit_hook_sdk::protocol::Request`) carries the settings, Kit's finished
builds per platform (snapshots made from the saved project, so editing can
continue), the output folder, a per-user data folder and `authorized`, which
is true only for an upload the developer explicitly authorized in Kit.

The program prints one JSON event per line on standard output: `progress`,
`log`, `check` (readiness: `ready`, `needs-attention`, `missing`,
`requires-platform`, `not-applicable`), `artifact`, `need` (sign-in,
authorization or a missing tool) and `result` (with the platform's own build
ID only when the platform confirmed one). Other output is kept as log lines,
redacted before Kit shows or mirrors it.

Kit keeps the program's standard input open; **end of input means cancel**:
stop your tools and exit. Kit kills the whole process group after a grace
period, and closing Kit closes that pipe too. Anything a Hook starts that must
outlive the stage (a sign-in terminal) must be detached into its own process
group with its output not connected to Kit's pipes.

Kit keeps a job history per Hook (interrupted jobs are marked, never resumed),
reuses the latest matching package's builds for preview and upload, and, when
you're signed in to Kit, mirrors status and redacted logs to the Circuit API,
which can also ask Kit to cancel.

### Building and releasing a Hook

```sh
cargo build --release -p kit_hook_steam      # then copy to hook/steam/bin/<target>/
kit-circuit hook-install hook/steam          # local test install for this user
kit-circuit hook-pack hook/steam --out dist  # <id>-<version>.kithook + hook.json (signing via KIT_CIRCUIT_SIGNING_KEY)
kit-circuit hook-verify dist/steam-0.1.4.kithook dist/hook.json
```

A `hook/<id>/v<version>` tag runs `.github/workflows/hook-release.yml`: it
builds the exporter for every target, packs, signs and verifies the package,
and publishes it with `hook.json`. The Circuit API registers it within the
hour.

### Circuit API routes

```
GET  /hook                                     catalog (q, platform)
GET  /hook/{id}                                one Hook and its latest release
GET  /hook/{id}/versions                       releases with full hook.json
GET  /hook/{id}/versions/{version}/download    package location (sign-in required)
GET  /hook/{id}/manifest                       latest hook.toml manifest
GET  /hook/{id}/schema                         latest settings schema
POST /hook/{id}/validate                       validate { settings } against it
POST /hook/{id}/sync                           register new GitHub releases (publisher)
POST /hook/jobs                                mirror a job { hook, project, stage }
GET  /hook/jobs[?hook=]                        your mirrored jobs
GET  /hook/jobs/{id}   PATCH /hook/jobs/{id}   status, message, progress, platform build
POST /hook/jobs/{id}/logs                      append redacted lines
POST /hook/jobs/{id}/cancel                    ask the editor to cancel
```
