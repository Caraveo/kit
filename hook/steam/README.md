# Steam Hook

Package your Kit game for Steam, check it against Steam's requirements and
upload builds with your own SteamCMD, from **Export → Steam**.

Steam is a platform **Hook**, not part of Kit's engine: it is installed by the
**Hook Manager** Circuit and runs as its own program (`kit-hook-steam`) that
Kit drives through the Hook Manager's staged protocol (see `hook/README.md`).
Games made with Kit never depend on Steam.

## Architecture

```
Export → Steam (Kit editor, Hook Manager host)
   │  settings form    ← schemas/config.toml (stored in the project's hooks.settings.toml)
   │  readiness        ← kit-hook-steam validate
   │  build & package  ← Kit builds Windows/Linux/macOS → kit-hook-steam package (SteamPipe VDF)
   │  preview          ← kit-hook-steam preview  → your SteamCMD, SteamPipe preview (no upload)
   │  upload           ← kit-hook-steam upload   → your SteamCMD +run_app_build (after you authorize)
   │  sign in / out    ← kit-hook-steam sign-in / sign-out → SteamCMD's own login
   ▼
SteamCMD (yours) ── SteamPipe ──▶ Steamworks → Builds → you review and set live
```

| File | What it does |
|---|---|
| `hook.toml` | Identity, versions, permissions, capabilities, the exporter and its builds |
| `schemas/config.toml` | The settings Kit draws natively (Application, Platforms, Build, Steamworks features, Store presence) |
| `src/lib.rs` | Readiness checks and the six stages |
| `src/vdf.rs` | SteamPipe app/depot build scripts, validated before SteamCMD runs |
| `src/steamcmd.rs` | Finding SteamCMD, running it safely, reading its output, opening sign-in |
| `src/images.rs` | Store artwork sizes (PNG/JPEG headers) |

## Install

1. In your project, install and enable the **Hook Manager** Circuit (Project →
   Circuit Manager).
2. **Export → Hook Manager…** (or **Get the Steam Hook…** on the Steam card) →
   **Steam** → **Install**. Kit verifies the signed package and installs it for
   your user.
3. Steam appears in Export with its own panel. Disabling the Hook Manager in a
   project, or removing the Hook, takes Steam out of Export without touching
   your project or its Steam settings.

For local development: `cargo build --release -p kit_hook_steam`, copy
`target/release/kit-hook-steam` to `hook/steam/bin/<target>/` (for example
`linux-x86_64`), then `kit-circuit hook-install hook/steam`.

## What you need from Steam

- A **Steamworks partner account** and your app created in Steamworks
  (App ID), with one **depot** per platform (SteamPipe → Depots).
- **SteamCMD**: from the Steamworks SDK (`tools/ContentBuilder/builder*`) or
  Valve's SteamCMD download. It runs on Windows, macOS and x86 Linux (Valve
  has no native Linux ARM build) and any of them uploads every platform's
  depots. Leave its path empty in Build to let the Hook find it.
- A **build account** with permission to upload builds for the app.

The Steamworks SDK itself is never bundled; Kit's in-game Steamworks API
(achievements, stats, cloud…) arrives in a later release.

## Configure (Export → Steam → Settings)

- **Application**: App ID, name and version (filled from the project when
  known; nothing is invented), developer and publisher, build description,
  languages, an optional **beta** branch and whether uploads may set it live
  (off by default), and the build account name.
- **Platforms**: Windows x64, Linux x64 and macOS, each with its depot ID.
  Only platforms Kit can build on this computer are offered as ready.
- **Build**: launch arguments, exclusions (`*.pdb`, `*.log`…),
  redistributables and the SteamCMD path.
- **Steamworks features**: switches for the features you use, so readiness
  lists what to configure in Steamworks. They don't make Steam a requirement.
- **Store presence**: descriptions, genres, tags, screenshots and artwork for
  Kit to check. You still upload them in Steamworks.

## Readiness

**Check readiness** classifies each requirement as Ready, Needs attention,
Missing, Requires Steamworks or Not applicable, with a **Fix** button that
jumps to the setting and links to Valve's documentation:

- App ID, depots per platform (distinct, digits), branch (never `default`).
- Which chosen platforms Kit can build here.
- SteamCMD found, build account set, and SteamCMD's saved sign-in confirmed.
- Store artwork against Valve's published sizes: header 920×430, small
  462×174, main 1232×706, vertical 748×896, library capsule 600×900, library
  header 920×430, library hero 3840×1240, library logo PNG 1280 wide and/or
  720 tall, and at least 5 screenshots of 1920×1080 or larger at 16:9.
- Launch options, redistributables, Steam Deck review, system requirements,
  content survey, pricing, release date and review are **Requires
  Steamworks**: done on Steam's site, never reported as submitted.

## Export and upload

1. **Build & package**: Kit builds each chosen platform from your saved
   project (you can keep editing) and the Hook writes
   `out/steampipe/scripts/app_build_<appid>.vdf` with one depot per platform,
   content roots, file mappings and exclusions, validated first.
2. **Preview**: runs SteamPipe in preview mode with your SteamCMD: logs and a
   manifest in `out/steampipe/output`, nothing uploaded.
3. **Upload**: tick **I authorize uploading…**, then **Upload to Steam**.
   SteamCMD runs `+login <account> +run_app_build <script>` without
   prompting. Kit reports success only when Steam prints the build's ID, and
   links to Steamworks → Builds, where you review and set it live. Uploads
   set a branch live only if you chose a beta branch **and** switched that
   on; the default branch is only ever set live in Steamworks.

Preview and upload reuse the builds from your last package when the settings
haven't changed. Jobs can be cancelled; SteamCMD is stopped with everything it
started. An interrupted upload doesn't resume: run it again.

## Signing in

**Sign in…** opens SteamCMD's own sign-in in a terminal window. You type your
password and Steam Guard code there; Kit and the Hook never see them. SteamCMD
keeps its saved login, and later runs use it with `@NoPromptForPassword` so
they never ask. **Sign out** forgets the account in Kit and logs SteamCMD
out; SteamCMD's saved logins live in its `config/config.vdf`.

## Troubleshooting

- **Steam sign-in needed**: SteamCMD's saved login is missing or expired, or
  Steam Guard wants approval. Use **Sign in…**, then check readiness.
- **check login and subscription**: the build account can't upload for this
  App ID; give it Edit App Metadata / build permissions in Steamworks.
- **Kit can't build macOS here**: install the macOS player next to Kit, or
  untick macOS.
- **SteamCMD reported a problem**: open **Technical details** and the logs in
  the output folder (`out/steampipe/output/*.log`).

## Security

- No passwords, Steam Guard codes, Steamworks keys or SDK files are stored,
  logged, bundled or sent anywhere by Kit. Your Kit sign-in is never given
  to the Hook.
- The project's `hooks.settings.toml` holds only settings (account name, IDs,
  paths); keep it out of public repositories if you consider the account
  name private.
- SteamCMD runs without a shell, with validated arguments, in its own process
  group so cancelling stops it completely.
- Hook packages are signed; Kit verifies them before installing and only the
  exporter is executable.
- Mirrored job status and logs (when you're signed in to Kit) are redacted
  and never include builds.

## Official documentation

- https://partner.steamgames.com/doc
- https://partner.steamgames.com/doc/sdk/uploading
- https://partner.steamgames.com/doc/store/assets/standard
- https://partner.steamgames.com/doc/store/assets/libraryassets
- https://partner.steamgames.com/doc/store/application/branches
