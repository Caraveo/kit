# Steam Hook 0.1.4

First release, for Kit 0.1.4 with the Hook Manager Circuit.

- A Steam export window with settings for your Steam app, depots, build,
  Steamworks features and store presence.
- Readiness checks: App ID and depots, branch rules, SteamCMD and its saved
  sign-in, store artwork against Valve's published sizes, and everything
  that must be completed in Steamworks.
- Build & package: SteamPipe build scripts from Kit's Windows, Linux and macOS
  builds. Preview: a SteamPipe preview that uploads nothing.
- Upload: only after you authorize it, through your own SteamCMD; reported
  as done only when Steam confirms the build ID.
- Sign-in happens in SteamCMD itself; Kit never sees your password.
