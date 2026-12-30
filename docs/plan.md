# (Historical) Connector plan — moved to harness-service 2026-12-30

> Collector/loader, connectors, resources ingestion, VFS management, and skills loader now live in harness-service (`src/collector.rs`, `src/connectors/`, `src/resources/`, `src/vfs/`, `src/skills.rs`, `src/registry.rs`). openkb retains storage/search/recall only. This document is kept as historical design.

# Plan — Connector / plugin foundation

Baseline revision: `2034bbd63f4441dafed1b0873c93f5ee1d85053a`
Branch: `feat/connectors`

## Goal

Make `openkb` source ingestion extensible through connectors:

- Built-in sources implement one `Connector` trait and are resolved through a registry.
- Third-party connectors can be added as external CLI executables without rebuilding `openkb`.
- Existing sources (file, dir, URL/site/feed/sitemap, git, sqlite/postgres) keep working through the new abstraction.
- Add a built-in UpNote connector that resolves the macOS UpNote Markdown backup and tracks changes via its existing watch interval.
- S3 is not implemented in this pass; it is the reference use case for the external plugin contract.

## Design

### Connector contract (`src/connectors/`)

- `Connector` trait returns `ResourceRecord` for an ingest/refresh request and receives the VFS, source, options, target, and previous record.
- `ConnectorRegistry` resolves:
  1. explicit `connector` id (`--connector` / config `connector` / `type`),
  2. built-in auto-detection for URL, DB, git, UpNote, and local paths,
  3. external plugin executables named `openkb-connector-<id>` found in `$OPENKB_CONNECTOR_DIR`, `~/.config/openkb/connectors/`, or `PATH`.
- Existing low-level ingest implementations stay in `resources/`; thin built-in connectors delegate to them and return records compatible with `ResourceRecord`.
- `resources::ingest` and `resources::refresh_due` become compatibility wrappers over the connector layer.

### Options and persistence

- Extend `IngestOptions`, CLI, MCP params, and `sources.yaml` entries with:
  - `connector: Option<String>`
  - free-form `params` map (`--option key=value` on CLI; `params:` in sources config; JSON `params` in MCP/REST).
- Persist connector selection and plugin state in `ResourceRecord`
  (`connector` / `state`, with serde defaults for existing `resources.json` data).
- Existing resources records (no connector field) resolve by `kind` compatibility.

### External plugin protocol (v1)

- Executable: `openkb-connector-<id>` (or an explicit path passed as connector id).
- Invocation: executable receives one JSON request on stdin with `action`, `connector`, `source`, `target`, `options`, `params`, and `previous` state; exit 0 on success, non-zero with stderr on failure.
- Output: NDJSON lines on stdout:
  - `{"type":"file","path":"...", "content":"..."}` or `content_base64`
  - `{"type":"delete","path":"..."}`
  - `{"type":"meta","kind":"...","canonical":...,"etag":...,"last_modified":...,"content_hash":...,"state":{...}}`
- Paths are confined under the resource target; traversal is rejected.
- Errors include plugin id, exit status, and stderr excerpt.

### UpNote connector

- Built-in id `upnote`.
- Accepts `upnote://` / `upnote://<space>` (default space `General Space`), `upnote`, or an explicit local backup/Markdown path.
- Resolves the macOS backup root under `~/Library/Containers/com.getupnote.desktop/Data/Library/Application Support/UpNote/UpNote Backup` (override: `OPENKB_UPNOTE_BACKUP_DIR`), chooses a `Markdown` space directory, excludes `trash` and `.DS_Store`, and copies into the target (`resources/upnote` by default).
- Refresh re-resolves the source and reports changes under the existing `watch_interval` flow.

## Tasks

1. Add `src/connectors/` trait, request/result types, registry, built-in adapters, and UpNote resolution.
2. Extend `IngestOptions` / `ResourceRecord` / sources config and wire connector metadata through ingest and refresh.
3. Implement external CLI plugin runner and NDJSON protocol.
4. Expose `--connector` / `--option` on CLI, MCP `workspace ingest` / `agent_add`, `sources.yaml`, and REST `/resources/add`; update all affected struct literals.
5. Add tests: registry/detection, existing source regressions, UpNote resolution/excludes/target, plugin file/base64/delete/meta/state/error/traversal, config/CLI parsing.
6. Update README and `integrations/*/skills/openkb/SKILL.md` with connector usage and plugin protocol.
7. Run `cargo test` and `cargo check --all-targets`, then report CHECK evidence.

## Verification / acceptance

- All pre-existing tests pass (including existing ingest, refresh, sources, workspace, agent, HTTP tests).
- `openkb add --connector upnote upnote:// --to resources/upnote --watch-interval 60` ingests Markdown files and skips `trash`.
- A temporary external plugin executable can emit file/base64/delete/meta events and its files, deletes, metadata, and state are persisted and refreshed.
- Existing file/URL/git/DB ingestion works with no connector flag.

## CHECK evidence

- `cargo check --all-targets`: passed (existing warnings only).
- `cargo test`: 687 passed, 0 failed (includes 8 connector tests: built-in UpNote resolution, UpNote ingest/refresh, external plugin discovery, NDJSON file/base64/delete/meta/state, refresh previous-state handoff, plugin error stderr, traversal rejection, MCP workspace ingest with params).
- Added config/CLI tests for `type`/`connector`/`params` in sources YAML, `--connector`/`--option`, and option validation.
