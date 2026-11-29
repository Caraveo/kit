# AI Project Instructions

This file defines what Kit means by **Sync** and **tick**.

## Sync

When the owner says **sync**, perform the complete release synchronization
instead of updating only the local engine:

1. Inspect the worktree and preserve existing code; never overwrite unrelated
   work.
2. Update the Kit engine version and all six official Circuits:
   `kit.cinematics`, `kit.mcp`, `kit.multiplayer`, `kit.publish`, `kit.shader`,
   and `kit_sky`.
3. Keep Circuit manifests, package contents, example lockfiles, installed
   example packages, release notes, and `Cargo.lock` consistent.
4. Update and deploy the Circuit registry API so all official Circuits and
   releases are discoverable.
5. Update both website surfaces and all public links:
   `kitgameengine.com` must point to `kitgameengine.win`, including download,
   account, API, Circuit, documentation, and release links.
6. Run the relevant tests, checks, packaging validation, and Circuit checks.
7. Commit and push `origin main` without losing existing work.
8. Create the Kit release and all six matching Circuit releases. The requested
   Kit release must be the current GitHub latest release.
9. Verify the live API, website, release assets, versions, and local install.

Sync is complete only when source, registry, websites, releases, and local
packages agree on the same version.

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
