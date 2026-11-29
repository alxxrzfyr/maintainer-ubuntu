# Contributing to Maintainer

Maintainer is a native Rust desktop application for Ubuntu-based Linux. This
document describes how to report problems, propose changes, and submit
contributions. Contributions of all sizes are welcome, including defect reports,
documentation corrections, tests, design feedback, and focused code changes.

All participants are required to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Authoritative documents

To prevent guidance from diverging, several documents are designated as
authoritative for specific subjects:

- [AGENTS.md](AGENTS.md) defines contributor rules, architecture boundaries,
  safety requirements, and performance acceptance criteria. It must be read
  before any code change is proposed.
- [README.md](README.md#development) defines setup and day-to-day commands.
- [docs/release-status.md](docs/release-status.md) defines current validation and
  remaining release work.
- [CHANGELOG.md](CHANGELOG.md) defines release history.

Commands, thresholds, and mutable status must not be duplicated in new
documents. Authors should link to the document that owns the relevant fact.

## Development environment

Development setup is described in the
[development instructions](README.md#development). Contributors should install
the pinned Rust toolchain and the documented build dependencies, then run the
checks listed under [Verify changes](README.md#verify-changes) before submitting
a pull request.

All applicable checks listed in the README must pass before submission. A
maintainer may request additional targeted validation when the change affects
security, performance, packaging, or release behavior.

Behavioral changes require a regression test that fails without the fix.
Privileged or destructive behavior should additionally cover authorization,
validation, denial, cancellation, and partial-failure paths.

## Change requirements

- Pull requests must remain focused. Unrelated refactoring and formatting of
  untouched files are not accepted.
- Changes must respect the crate boundaries defined in
  [AGENTS.md](AGENTS.md#stack-and-boundaries): `ui` presents, `core` collects and
  persists, and `helper` performs fixed privileged operations.
- A dependency may be added or changed only when necessary. The pull request
  must state the justification. Dependency and lockfile changes must be made
  with Cargo; `Cargo.lock` must never be edited by hand.
- The document that owns a changed fact must be updated. Contract changes must
  update the README and CHANGELOG within the same pull request.
- Secrets, credentials, signing keys, private logs, and personal data must never
  be committed. Usernames, hostnames, addresses, serial numbers, and sensitive
  paths must be redacted in reports.

## Commits and pull requests

Commit messages must state the problem and the change clearly. Each pull request
must include:

- a description of what changed and why;
- the tests performed and the commands executed;
- screenshots or recordings for visible interface changes;
- references to related issues, where applicable;
- any unverified scope or required follow-up work.

The pull request template serves as the submission checklist. Maintainers may
request a narrower scope or additional evidence before a change is accepted.

## Reporting defects and requesting features

The [issue templates](.github/ISSUE_TEMPLATE) define the information required to
reproduce a problem. Reports should include the distribution, application
version, architecture, desktop session, and reproduction steps. Sensitive output
must be redacted before submission.

Security vulnerabilities must not be reported through public issues. The
reporting procedure is defined in [SECURITY.md](SECURITY.md).

## Licensing

By submitting a contribution, the contributor agrees that it is licensed under
the [MIT License](LICENSE), consistent with the existing project license.
