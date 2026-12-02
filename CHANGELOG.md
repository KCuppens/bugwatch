# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `@bugwatch/react-native` SDK for bare React Native and Expo: global JS error and unhandled-rejection capture, native crash reporting (reported on next launch), console/network/app-state/navigation breadcrumbs, `BugwatchErrorBoundary`, and a pluggable `storage` adapter (AsyncStorage, MMKV) for the offline queue. The native module is untested on device.
- `OfflineOptions.storage` in `@bugwatch/core`: back the offline queue with any async key-value store.
- Source map upload and ingest-time symbolication for `react-native` and `javascript` events: `POST/GET/DELETE /api/v1/sourcemaps` (project API key, Postgres `source_maps` table, migration 036, 50 MiB cap) and `bugwatch sourcemaps upload --release <r> [--dist <d>] --bundle <name> <map>` / `--dir <dir>` in `@bugwatch/cli`. Original minified frames are kept in `frame.minified`.

### Changed

- `@bugwatch/core` reports platform `react-native` when running on React Native.
- Source map upload rate limit (`POST /api/v1/sourcemaps`) raised from 60 to 600 uploads/minute per project, so a full build's source maps (e.g. 136 files) upload without hitting 429s.
- Bumped `@bugwatch/cli` to 0.1.1.

### Fixed

- `POST /api/v1/projects/{id}/issues/_search` no longer answers 500 for the `first_seen_after`, `first_seen_before`, `last_seen_after` and `last_seen_before` filters. Values must be RFC 3339 timestamps; anything else answers 422.
- `bugwatch sourcemaps upload` no longer fails outright on HTTP 429: it retries using the server's `Retry-After` header (or the `Try again in N seconds` message), capped at 60s per wait, for up to 10 attempts per file.
- A new event on a resolved issue now reopens it (status `unresolved`) and fires the project's `new_issue` alert rules again as a regression ("Regression: … is back"). Ignored issues stay ignored and silent. Before, the event was counted and the issue stayed resolved with no alert.
- `issue_frequency` ("Error spike") alert rules now fire: each event on an existing issue counts that issue's events in the rule's `window_minutes`, and alerts once the count reaches `threshold`, at most once per window per issue. Before, no code evaluated them.
- Creating or editing an email, webhook or Slack notification channel in the dashboard no longer fails: the web app now sends the channel config's `type` tag that the API requires.

## [0.4.1] - 2025-05-15

### Added

- `onRequestError` hook in `@bugwatch/nextjs` for automatic server-side error capture
- Agent-first integration: API keys, MCP server, CLI, OpenAPI spec, webhooks, and documentation

### Changed

- Upgraded `@bugwatch/nextjs` to 0.4.1
- Pinned `@bugwatch/core` peer dependency to `^0.4.1` across all JS SDKs

### Fixed

- Unminified React production error codes in captured events for better readability

## [0.4.0] - 2025-05-10

### Added

- Rust SDK (`bugwatch` crate) with async and blocking clients
- Python SDK (`bugwatch-python`) with Django, Flask, FastAPI, and Celery integrations
- Server monitoring agent for CPU, memory, disk, and network metrics
- Uptime monitoring with configurable intervals and incident tracking

### Changed

- Bumped all JavaScript SDK packages to 0.4.0
- Bumped Rust SDK to 0.4.0
- Bumped Python SDK to 0.4.0
