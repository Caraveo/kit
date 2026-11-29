# Hook Manager

Hook Manager is the generic Circuit that connects KIT to platform Hook
packages. It does not contain Steam-specific code. A Hook declares its platform,
version, Kit compatibility, permissions, export targets, runtime capabilities,
editor contributions and publishing actions.

Hook installation is authenticated through the existing REX identity and
performed through the Circuit API. Package checksums and publisher signatures
are verified before atomic installation. A project may enable or disable a Hook
without removing its installed package.

Hooks never receive REX tokens or publishing credentials. Sensitive platform
credentials remain in the operating system credential store or in the
platform's officially supported tooling.
