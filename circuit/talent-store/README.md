# Talent Store Circuit

The Talent Store is an installable KIT Circuit. It gives a project access to
the REX Talent Store and its publisher catalog without making Talents part of
the public KIT engine API.

Install it from **Project → Circuits → Available**, then open **Project →
Talent Store** to browse the available Talents for the signed-in REX account.
The Circuit Manager handles version pinning, permissions, signed package
verification, atomic installation, and removal.

## Public/private boundary

This Circuit is the public KIT SDK and editor integration:

- It declares the Talent Store service and required project permissions.
- It opens the REX Talent Store dashboard.
- It participates in normal Circuit installation and project locking.
- It provides the integration point for browsing and importing Talents.

The private `github.com/caraveo/kit-ai` service owns:

- Talent catalog and publisher records.
- Package validation and moderation.
- Entitlements, licensing, and protected downloads.
- Cloud storage and service-side security policy.

The public KIT repository must not contain proprietary validation rules,
publisher secrets, entitlement decisions, or DRM keys.

## Configuration

`store_url` is project configuration for service routing and local development.
It is not a credential. Authentication uses the developer's existing REX
account session; credentials must never be written to the project or exported
game.
