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
