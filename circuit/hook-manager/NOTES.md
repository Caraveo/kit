# Hook Manager 0.1.4

First release, synchronized with Kit 0.1.4.

- Project → Hook Manager is the one place to install, update and remove
  platform Hooks. The Circuit has no settings.

- Platform Hooks live in `hook/<platform>` and keep their own `hook.toml`;
  they are distinct from engine Modules and Circuits.
- Hook packages (`.kithook` + `hook.json`) are packed deterministically and
  verified by size, SHA-256 and a Hook-specific publisher signature, which is
  required for Hooks that ship an exporter.
- Hooks install atomically per user (never inside a project) and only the
  declared exporter is made executable; nothing runs during installation.
- Hooks describe their project settings with a config schema that Kit draws
  natively, and drive exports through a staged protocol (validate, package,
  preview, upload, sign-in, sign-out) with readiness checks and progress.
- External Hook exporters run only in projects that enable this Circuit.
- Platform-specific publishing actions remain capability-aware and require
  explicit developer approval.
