# Security Policy

Maintainer performs privileged maintenance operations, reads system state, and
stores settings and history. Security reports are treated seriously and are
handled through the process described below.

## Supported versions

Security fixes target the latest published release. Where a fix is required, a
forward fix on the current release line is preferred over a backport to an older
version. Reporters should reproduce the issue against the newest release before
submitting a report.

## Reporting a vulnerability

**Security vulnerabilities must not be reported through public issues.**

Reports must be submitted through GitHub's private vulnerability reporting:
open the repository's **Security** tab and select **Report a vulnerability**.
Private vulnerability reporting is enabled for this repository and must remain
enabled while accepting external security reports.

Security vulnerabilities must not be submitted through public issues or
discussions. If private vulnerability reporting is unavailable, the repository
maintainer must restore a private reporting channel before accepting reports.

A report should include, where available:

- the affected package version (from `dpkg-query -W -f='${Version}' maintainer`
  or the package filename) and architecture (`dpkg --print-architecture`);
- the distribution and desktop session;
- reproduction steps and the expected versus observed behavior;
- the assessed impact and any preconditions or required privileges;
- redacted logs, screenshots, or a proof of concept.

Credentials, signing keys, and third-party personal data must not be included.
Usernames, hostnames, IP addresses, serial numbers, and sensitive paths must be
redacted.

## Scope

Reports are particularly valuable for the areas with the greatest trust impact:

- the privileged helper and package-owner D-Bus services, their Polkit policy,
  and caller or parameter validation;
- the update review and apply workflow, including shutdown and sleep inhibition
  and transaction receipts;
- file review, Trash, permanent deletion, and recovery identity handling;
- report redaction and preview before sharing;
- SQLite persistence, backup, recovery, and migration handling;
- dependency and build supply-chain issues.

The [threat model](docs/threat-model.md) documents trust boundaries, controls,
and known limitations. Behavior that the threat model records as an accepted
limitation may be closed as by design; such reports are nevertheless reviewed.

## Response process

The maintainer aims to acknowledge reports within five business days, then
confirm impact, prepare a fix, and coordinate disclosure. Reporters are asked to
allow reasonable time for a fix to be released before publishing details.
Reporters who request credit will be credited. Reports remain private until a
fix is available. Testing against systems or data without authorization is out
of scope.
