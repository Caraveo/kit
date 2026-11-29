# KIT Hook SDK

`kit_hook_sdk` defines the platform Hook contract. Hooks are integrations for
distribution, storefronts, platform SDKs, authentication and deployment.
They are not native engine Modules and are not Circuits.

The [`Hook`] lifecycle is intentionally small:

- install, update, enable, disable and uninstall;
- export target registration and validation;
- build, package, deploy and cancellation;
- optional runtime initialization and shutdown.

Hooks must declare their permissions and classify publishing operations. The
SDK does not provide a credential store or a way to receive the REX token.

Modules:

- `HookManifest`: parses and validates `hook.toml` (built-in cards and
  installable packages, see `validate_package`).
- `schema`: the settings form a Hook declares (`config_schema`) and value
  validation shared by Kit and the Circuit API.
- `protocol`: the staged export protocol: the request Kit writes, the JSON
  events a Hook prints, readiness statuses and log redaction.
