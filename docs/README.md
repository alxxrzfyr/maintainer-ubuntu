# Documentation

| Document | Owns |
|---|---|
| [README](../README.md) | Product overview, setup, and commands |
| [Contributor instructions](../AGENTS.md) | Development rules and performance acceptance |
| [Contributing](../CONTRIBUTING.md) | Contribution requirements and workflow |
| [Code of Conduct](../CODE_OF_CONDUCT.md) | Community expectations and enforcement |
| [Security policy](../SECURITY.md) | Private vulnerability reporting and scope |
| [Release status](release-status.md) | Current scope, remaining work, and verification links |
| [Release guide](releasing.md) | Version preparation, tagging, artifact verification, and publication |
| [1.0.0 release notes](releases/1.0.0.md) | Draft announcement and user-facing changes |
| [Threat model](threat-model.md) | Trust boundaries, controls, and residual risks |
| [Validation records](validation/README.md) | Dated observations for specific artifacts |
| [Local logs](../logs/README.md) | Private raw output, ignored by Git |

[CHANGELOG](../CHANGELOG.md) records release history. Manual procedures stay in
[security](../tests/system/security.md), [compatibility](../tests/system/compatibility.md),
and [accessibility](../tests/system/accessibility.md) system tests.

Verify behavior against code. Update the document that owns a fact and link to it
elsewhere; do not copy commands, mutable status, or policy into multiple guides.
Do not rewrite dated observations to make a newer revision appear verified.
