# AI Project Instructions

This file defines what Kit means by **Sync** and **tick**.

## Sync

When the owner says **sync**, perform the complete release synchronization
instead of updating only the local engine:

1. Inspect the worktree and preserve existing code; never overwrite unrelated
   work.
2. Update the Kit engine version and all seven official Circuits:
   `kit.cinematics`, `kit.hook-manager`, `kit.mcp`, `kit.multiplayer`,
   `kit.publish`, `kit.shader`, and `kit_sky`.
3. Keep Circuit manifests, package contents, release notes, and `Cargo.lock`
   consistent. Never install, reinstall, or upgrade Circuits automatically
   (in example projects, templates, or anywhere else) unless the owner states
   it; leave each project's installed Circuits and `circuits.lock` as they are.
4. Update and deploy the Circuit registry API so all official Circuits and
   releases are discoverable.
5. Update both website surfaces and all public links:
   `kitgameengine.com` must point to `kitgameengine.win`, including download,
   account, API, Circuit, documentation, and release links.
6. Run the relevant tests, checks, packaging validation, and Circuit checks.
7. Commit and push `origin main` without losing existing work.
8. Create the Kit release and all seven matching Circuit releases. The requested
   Kit release must be the current GitHub latest release.
9. Update the Snap release: set `version` in `snap/snapcraft.yaml` to the new
   Kit version (the snap downloads that GitHub release's Linux tarball, so this
   comes after step 8), build it with `snapcraft pack`, then push it to the
   Snap Store and release it to the `stable` channel
   (`snapcraft upload --release=stable kit-engine_<version>_amd64.snap`).
   Commit the `snapcraft.yaml` change with the rest of the sync.
10. Verify the live API, website, release assets, Snap Store listing
    (`snap info kit-engine` shows the new version on `stable`), versions, and
    local install.

Sync is complete only when source, registry, websites, releases, the Snap
Store, and local packages agree on the same version.

Failed deployments are non-blocking. If one deployment fails (the registry
API, a website, a GitHub or Circuit release, the Snap Store push, or any other
publish step), record the error and continue with the remaining steps instead
of stopping the sync. At the end, report every failed step with its error and
what is needed to retry it. The sync is then partial, not complete, until those
steps succeed.

## Tick

When the owner says **tick**, **tick up**, or asks to advance the version,
increase the release according to this sequence:

- `v0.0.1` through `v0.0.9`
- then `v0.1.0` through `v0.9.0`
- then `v0.9.1` through `v0.9.9`
- then `v1.0.0`

After `v1.0.0`, continue normal semantic versioning: patch releases increment
the final number, minor releases increment the middle number and reset patch
to zero, and major releases increment the first number and reset the others.
Unless the owner specifies otherwise, a tick is a coordinated Kit and Circuit
release and must use **Sync**.
