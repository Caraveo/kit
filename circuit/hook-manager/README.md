# Hook Manager

Hook Manager is the generic Circuit that connects Kit to platform Hook
packages (`hook/<platform>`). It contains no platform-specific code: each Hook
brings its manifest, settings schema and exporter, and Kit hosts them.

With this Circuit enabled in a project:

- **Project → Hook Manager…** finds Hooks in the Circuit API catalog and
  installs, updates and removes them for your user. Packages are verified
  (checksum and publisher signature, required for exporters) and installed
  atomically; nothing runs during installation.
- An installed Hook's platform appears in Export with its own settings form
  (stored in the project's `hooks.settings.toml`), a readiness dashboard and
  its stages: check readiness, build & package, preview, upload (only after
  you authorize it), sign in and sign out.
- Jobs run in the background on snapshots of your saved project, can be
  cancelled, keep a history, and, when you're signed in to Kit, mirror their
  status and redacted logs to your account.

Disabling the Circuit stops external Hook exporters from running in the
project without removing anything. Hooks never receive your Kit sign-in or
platform credentials; platform sign-in stays in the platform's own tools.

See `hook/README.md` for the manifest, settings schema, staged protocol,
release workflow and Circuit API routes.
