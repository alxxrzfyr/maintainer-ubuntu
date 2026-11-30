# Changelog

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-11-30

### Added

- Native `iced` desktop interface with six pages: Home, Activity, Storage,
  Updates, Health and Settings, in light and dark themes.
- Live monitoring of CPU, memory, disks, sensors, network traffic and processes
  with scoped `/proc` collection and exact-interval refresh.
- Bounded storage scans with large-file and duplicate review, hardlink-safe
  selection, and unprivileged XDG Trash cleanup.
- Reviewed APT updates with security, application and new-dependency labels,
  retained native plans, exact approval and resumable receipts.
- Health diagnostics for services, journal, hardware and optional S.M.A.R.T.,
  with redacted report preview and export.
- Optional network speed test with latency, jitter, parallel download and upload.
- Privileged helper and package owner over D-Bus with fixed operations and Polkit
  authorization, installed through a Debian package for amd64 and arm64.
- SQLite settings and history with recovery, using a bundled patched SQLite.
- Contributor guide, code of conduct, security policy, issue forms and a pull
  request template.

### Fixed

- Declare the XKB common X11 runtime library in the Debian package so X11
  desktop sessions can start the installed application.

[1.0.0]: https://github.com/alxxrzfyr/maintainer-ubuntu/releases/tag/v1.0.0
