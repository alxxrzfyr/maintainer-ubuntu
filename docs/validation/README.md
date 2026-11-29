# Validation records

No validation records have been committed yet. Results for the 1.0.0 candidate
are added here as the manual checks in [release status](../release-status.md) are
completed.

Use `YYYY-MM-DD/report.md` for reviewed findings and their scope. Keep supporting
measurements beside the report. Record the source or artifact, commands,
environment, results and limitations. Preserve dated observations; use release
status for current progress. A procedure or missing result is not a pass.

Raw local console output belongs in [logs](../../logs/README.md), which Git ignores.
Packages and source-bound candidate bundles stay outside the checkout.

JSON measurement files in a dated folder record the specific runtime identified
by `artifact_sha256`. They are historical measurements, not live status for the
branch head. A new runtime needs a new measurement.

JSON under `fixtures/` is controlled parser input, not host data or release
metadata. `fixtures/journal/malformed.jsonl` deliberately mixes invalid JSON and
valid records to exercise error handling. It must not be normalized into valid
JSON during a repository-wide formatting or freshness pass.
