# Changelog

Every release entry records user-visible changes, upgrade implications and known
limits. Unreleased entries are not evidence that artifacts are publicly available.

## Unreleased

- Source builds require Rust 1.92: ONNX Runtime bindings move to ort
  2.0.0-rc.15, which needs it. The local embedder now builds its session from an
  explicit ONNX Runtime environment, as rc.15 requires.
- Source builds require Rust 1.89 to support rusqlite 0.41 and the bundled
  SQLite security update (RUSTSEC-2026-0459).
- Update serde_json to 1.0.157 and rustix to 1.1.6 for RUSTSEC-2026-0649,
  RUSTSEC-2026-0650, RUSTSEC-2026-0659 and RUSTSEC-2026-0486, and move serde to
  1.0.230 and pin-project-lite to 0.2.19 off yanked releases.
- Add `Store::supersede_with_existing(scope, predecessor_id, successor_id)`: retire
  a current record in favour of another current record that already exists in the
  same scope, without capturing a pointer record. Cross-scope, self, cyclic,
  non-current-successor and already-superseded requests fail with a typed
  `ExistingSupersessionError` and write nothing; an exact repeat is inert.
- Add `Store::remove_current_handoff(scope, id)` and
  `Store::was_handoff_removed(scope, id)`: remove a current handoff and its
  earlier same-scope versions from the live store in one transaction, and keep
  the removed ID so a delayed retry or Git link write cannot recreate it. Opening
  a schema v1 store upgrades it to schema v2 (migration
  `0007-scoped-handoff-removal`); sealed v1 backups stay readable. Backups taken
  after a removal are vacuumed and their search index rebuilt. This is live-store
  removal, not forensic erasure: older backups, journals and client transcripts
  are separate copies.
- Lexical search keeps Unicode letters and numbers in queries, matches accent
  variants, and keeps short non-ASCII topics. Without a query embedding, ranked
  search reads only the FTS candidates instead of every record in scope, and
  store-wide search ranks in one SQLite snapshot. Adds the
  `unicode-normalization` dependency.
- Add `privacy::check_capture(decision, scope, supersedes)`, the capture
  admission policy without opening a store, and
  `Store::capture_observed_handoff(decision, scope, observed_at_ms)`, which saves
  a queued handoff at the time it was observed rather than when it reached the
  store. Replays keep the original identity and date.
- Add `Store::record_scopes_after(after, limit)` to page through exact record
  scopes, and `Store::search_records_in_date_range(...)` to search or list exact
  scopes within a half-open window of UTC record dates, filtered before ranking
  and limiting. No schema migration is required.

## 0.1.0-beta.2 — 2026-10-09

- Reject recognizable credentials at library, CLI, and MCP ingestion boundaries
  before writes or embedding calls. Entire batches fail atomically; records are
  not silently redacted. This does not classify arbitrary confidential prose or
  scrub existing databases, backups, or Git caches.
- Remote URL indexing now requires `OPEN_WHY_ALLOW_REMOTE_CLONE=1`. Prefer local
  repositories: a full Git checkout can retain secrets outside the rationale store.
- Bound MCP frames and request IDs, redact leak-scanner findings, protect Git
  caches with owner-only permissions, and reject credential-bearing clone URLs.
  Required CI now includes checksum-pinned Gitleaks history scanning.

- Consolidate onboarding and reference documentation, with a single prioritized
  contributor roadmap.

Upgrade: back up and verify the store, stop existing daemons, install beta.2 and
reconnect clients. Store schema, named contracts and Rust MSRV 1.88 are unchanged.
Previously accepted credential-shaped inputs now fail explicitly. Old stores,
backups and clones are not scrubbed; inspect and rotate exposed credentials
separately. Confidential prose and unrecognized secrets can still be stored.

## 0.1.0-beta.1 — 2026-10-09

- Follow-up review: doctor now checks all pinned model inputs/digests and refuses
  auto-fetch on lexical builds. Remote reindexing advances its managed checkout
  to fetched HEAD before reading decision files and refuses conflicting edits.
- Integration manifests accept semantic prerelease/build versions; the library
  example declares the beta minimum and demonstrates external event rationale
  through public APIs, including replay, supersession and scope refusal.

- Fix daemon identity bypass and database endpoint collisions. New endpoints
  append `.sock` to the whole filename. Stop old daemons before upgrading;
  stale sockets now fail closed. Relative paths remain supported, while parent
  traversal, symlink aliases and hard-linked MCP stores are rejected.
- Isolate remote Git caches by full URL identity and validate cached origin.
  Old basename caches are retained but no longer reused; reindex a URL into its
  new scope. Failed refresh now returns an error instead of silently using stale evidence.
- Add backup, verify-backup and restore-to-new-path commands. They preserve store
  identity and reject missing, incompatible or corrupt sources and overwrites.
- Keep local embeddings enabled in default Cargo builds; offer
  `--no-default-features` to omit ONNX/tokenizers for lexical installs.
- Pin model inputs to an immutable revision and verify SHA-256 before use.
  Nonmatching older/custom model files now fail explicitly.
- Add a synthetic public evaluation and explicit real-inference test command.
- Add macOS CI and hosted artifact validation/provenance. Published lexical
  archives cover Apple Silicon and Ubuntu 24.04 x86-64 (glibc 2.39 required).
- Keep schema family/version and named MCP contracts unchanged. Rust MSRV 1.88.

Known limits: the default ONNX build fails against Debian 12 ARM64’s older C++
runtime; the recommended lexical build avoids it. No stable API guarantee, no Windows/Android support, no automatic
contradiction resolution or broad retrieval-accuracy claim. Codex CLI 0.162.0 on
macOS ARM64 passed a bounded evidence-read check; independent human first use,
Claude Code, client-driven supersession and reconnect remain unverified.
