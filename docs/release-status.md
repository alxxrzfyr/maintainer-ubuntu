# Release status

Version 1.0.0 is the first release of Maintainer and is not yet published. The
automated checks run in CI. Hardware performance measurements and interactive
desktop checks have not been recorded in this repository, so they are open.

Release preparation targets `v1.0.0` and Debian version `1.0.0-1`. All three
Cargo packages use `1.0.0`. Package metadata stays unreleased and development
until the acceptance decision is supported. The [changelog](../CHANGELOG.md),
[draft release notes](releases/1.0.0.md), and [release guide](releasing.md)
prepare publication without claiming that acceptance has passed.

## Current scope

Code implements bounded jobs, commands and scans, incremental `iced` updates,
private persistence and report export, retained-pidfd process review, protected
regular-file cleanup and recovery, and retained native APT plans with exact
approval and receipts. See the [threat model](threat-model.md) for security
controls and limits. Commands and layout are described in the
[README](../README.md); contributor rules and numerical acceptance live in
[AGENTS.md](../AGENTS.md).

## Automated verification

CI on each push runs formatting, lint, three complete native and Python test
passes, release builds, native amd64 and arm64 packages, and a disposable
installed-package check covering install, root refusal, unprivileged readiness,
removal and purge. A separate workflow audits secrets, dependency advisories and
workflow scripts. Check the Actions tab for the result on the exact commit; a
local pass or an older run is not evidence for a later commit.

## Open acceptance

These are not verified and must not be described as passed:

- **Performance:** idle memory, idle CPU and startup against the limits in
  [AGENTS.md](../AGENTS.md#performance-rules), measured on hardware rendering.
- **Desktop behavior:** interactive Polkit prompts, Wayland, accessibility, and
  reboot behavior, using the [security](../tests/system/security.md),
  [compatibility](../tests/system/compatibility.md) and
  [accessibility](../tests/system/accessibility.md) procedures.
- **Upgrade path:** there is no earlier release, so the installed upgrade check
  starts with the next release.

Record each completed check as a dated report under [validation](validation/README.md).
Green CI does not waive performance or manual acceptance.
