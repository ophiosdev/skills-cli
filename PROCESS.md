# Upstream alignment (Rust CLI vs TypeScript `skills`)

How we stay on par with the upstream TypeScript implementation, and how
the automated alignment works. The bump procedure below is documented
procedure, intentionally not automated.

## Process at a glance

```mermaid
flowchart TD
    A["Upstream releases X.Y.Z"] --> B{"Detection<br/>manual check or<br/>nightly workflow<br/>(documented, not automated)"}
    B --> C["Open bump PR"]
    C --> D["Refresh vendored snapshot<br/>+ bump SKILLS_TS_VERSION pin<br/>in .mise.toml"]
    D --> S["Sync schema/config.json<br/>top-level mirror +<br/>key check vs Rust schema"]
    S --> E["Build reference from vendored<br/>snapshot into hash-keyed cache<br/>+ build Rust release"]
    E --> F["Run alignment harness<br/>offline lane, 22 cases<br/>twin dirs: exits, output,<br/>trees, lockfiles"]
    F --> G{"Any unexplained<br/>diffs?"}
    G -->|"yes"| H["Triage diffs:<br/>implement Rust changes<br/>port new upstream tests<br/>allowlist deliberate divergences"]
    H --> F
    G -->|"no"| I{"Merge gates green?<br/>alignment + full cargo suite"}
    I -->|"no"| H
    I -->|"yes"| J["Merge bump PR<br/>recorded version advances"]
    J --> B

    K["Ordinary Rust PR<br/>touching src/"] --> L["CI alignment job<br/>paths-filtered"]
    L --> F
    L --> I
```

Steady state: the pin in `.mise.toml` plus the vendored snapshot are
the recorded target. Drift between them fails the harness loudly
before any case runs.

## Pinning

- Target TS version: `SKILLS_TS_VERSION` in repo-root `.mise.toml`
  (`[env]` section). Currently `1.10.1`.
- Runtime pins live beside it: `node` (upstream `engines`), `pnpm`
  (upstream `packageManager`). Rust via mise as usual.
- The alignment reads the pin from `.mise.toml` (env var override
  `SKILLS_TS_VERSION` wins) and **fails loudly** if the vendored snapshot's
  `package.json` version differs from the pin.
- Reference snapshot is **not checked in** (its local directory is
  gitignored). The harness fetches it by pinned commit tarball
  (`SKILLS_TS_REPO` + `SKILLS_TS_SHA` in `.mise.toml`) into a tmp
  cache on first run — CI does the same via the harness itself.
  For manual reading, download that tarball to a directory of your
  choice (e.g. under `/tmp`); nothing in git depends on it.
- Config schema mirror: top-level `schema/config.json` is a tracked,
  byte-identical copy of the vendored snapshot's
  `schema/config.json` (the `skills.config.yaml` JSON Schema). The Rust
  binary itself references the remote `$id` URL in generated config
  headers; the top-level copy is the repo-tracked artifact editors and
  the alignment harness verify against. Drift fails the `schema-sync`
  alignment test.

## Port contracts (essential)

The load-bearing facts a bump must not break. Full history and the
test-mapping table live in a local-only porting ledger (not in git).

- **Env seams implementations must honor:** `SKILLS_GITHUB_API_URL`,
  `SKILLS_DOWNLOAD_URL`, `SKILLS_RAW_URL` / `SKILLS_GITHUB_RAW_URL`,
  `SKILLS_AUDIT_URL`, `SKILLS_API_URL`, `SKILLS_SYNC_PAUSE_DIR`
  (sync writes `ready` after initial lock read, waits for `go` before
  final lock write).
- **Deliberate divergences from upstream:** telemetry excised entirely
  (no module, config key, or `--no-telemetry` flags; `DISABLE_TELEMETRY`
  / `DO_NOT_TRACK` remain as security-audit opt-outs only); output
  strings say `skills …`, never `npx skills`; `--metadata` help drops
  the telemetry-event wording; sync lock-only case adds the
  `skills install` hint line and `No skills found in node_modules`
  spinner wording; `file://` global lock tracking deviates by design
  (ported tests require it; update fetches via clone + locked subpath).
- **Scope:** pure Rust CLI only — no library API, no JS/TS bindings.
  Security-audit lookups stay (separate feature from telemetry).
- **Runtime deps:** system `git` + `git-lfs` as subprocesses (no git
  library); lockfiles v1/v2 readable/writable, byte-compatible hashes.

## Alignment harness

Location: `tests/node/alignment.mjs` (Node stdlib only, no repo deps).

Reference: the pinned snapshot fetched by commit tarball
(`SKILLS_TS_REPO` + `SKILLS_TS_SHA`) into a tmp cache keyed by commit
(`$ALIGNMENT_CACHE` or `os.tmpdir()/skills-ts-vendor-<sha12>`), deps
installed once with the pinned pnpm, run from source via
`node src/cli.ts` (Node type stripping). The published npm tarball
for the same version string is **not** equivalent — the snapshot is
ahead of the release — and must not be used as reference. The harness
fails if the snapshot `package.json` version differs from the
`.mise.toml` pin.

Run:

```bash
mise trust .mise.toml          # once (env section)
mise install                   # node + pnpm per pin
mise exec -- cargo build --release
mise exec -- node --test tests/node/alignment.mjs [--keep]
# filter: mise exec -- node --test --test-name-pattern=<substr> tests/node/alignment.mjs
```

`SKILLS_BIN` overrides the Rust binary path (default
`target/release/skills`). CI job: `.github/workflows/alignment.yml`
(PRs touching `src/`, `tests/node/`, `.mise.toml`, `Cargo.toml`, plus
manual dispatch). It is not part of `cargo test` — cargo never runs it.

Each case runs identical command scripts in twin temp dirs (TS vs Rust)
and diffs: exit codes, normalized stdout/stderr, final file trees,
and `skills-lock.json` semantically (sorted keys, `source` paths
resolved). Deliberate divergences are normalized in the harness, each
with a comment; anything else is a red DIFF with kept twin dirs.

Normalized on purpose:

- `npx skills` → `skills` (Rust strings intentionally drop `npx`)
- `--no-telemetry` help line removed (telemetry excised in Rust port)
- Rust-only sync hint line in the lock-only case
- malformed-lock JSON parser detail text (serde vs V8 wording)
- spinner frame chars collapsed (timing-dependent counts in pipe mode)
- twin-root absolute paths → `$ROOT` / `$PROJ`

Lanes:

- **Offline (default, in harness):** version, help texts, init,
  add-local variants, list/JSON, install restore/dry-run, remove,
  sync fixture, sync lock-only, update-local, config round-trip,
  error cases, malformed lock.
- **Network (future, not in harness):** GitHub clone adds, `find`,
  flagged-audit live cases. Add as separate opt-in cases only when
  they can be made non-flaky (stub servers preferred over live network).

## Bump procedure

When upstream releases `X.Y.Z`:

1. PR (working tree only — never commit, see `AGENTS.md` git rules):
   - Resolve the new release via GitHub MCP on `<SKILLS_TS_REPO>`:
     latest-release / release-by-tag lookup → tag + release notes;
     tag lookup → new commit SHA; commit list since the previous
     release → change inventory vs the penultimate release
     (per-commit patches only when triage needs detail).
   - Bump `SKILLS_TS_VERSION` and `SKILLS_TS_SHA` in `.mise.toml`
     (harness fails loudly on version mismatch; it fetches the new
     snapshot by SHA itself — no manual tarball handling).
   - Fallback without MCP: same lookups via the public GitHub API
     (no auth needed; add `Authorization: Bearer $GITHUB_TOKEN` only
     if rate-limited):
     `GET /repos/<SKILLS_TS_REPO>/releases/latest` (or
     `/releases/tags/vX.Y.Z`) → tag + release notes;
     `GET /repos/<SKILLS_TS_REPO>/git/ref/tags/vX.Y.Z` → commit SHA
     (follow `object.sha` via `/git/tags/<sha>` if annotated);
     `GET /repos/<SKILLS_TS_REPO>/compare/<old-sha>...<new-sha>`
     → commits + changed files vs the penultimate release.
     For deep file reading, download old/new tarballs to `/tmp` and
     `diff -rq --exclude=node_modules --exclude=.git --exclude=dist`.
2. Sync schema (mandatory, same PR): diff the new snapshot's
   `schema/config.json` against top-level `schema/config.json`.
   - Refresh the top-level copy byte-identically (no adjustments —
     upstream `telemetry` property stays in the mirror; the port's
     excisions live in Rust/truthful docs, not in the mirror).
   - Property changes (new/removed/renamed config keys, enum or
     default changes) require matching Rust updates in
     `src/config/schema.rs` / loader key handling + tests. A schema
     delta with no Rust counterpart is a finding, not paperwork.
   - The `schema-sync` alignment test must pass before merge.
3. Run alignment. Triage DIFFs:
   - Interpret every TypeScript diff together with the release
     description for `vX.Y.Z` (step 1), then decide the Rust
     implementation from both. If semantics are ambiguous — or whether
     a diff is a fix-vs-normalize call is unclear — STOP and ask the
     human. Never guess, never normalize an unexplained diff away.
   - New/changed flags/commands → implement in Rust (vendored source
     for `X.Y.Z` is the spec; PATH binary may be newer — ignore drift
     beyond pin).
   - New/changed upstream tests → port to `tests/*.rs`, update the
     mapping table in the local-only porting ledger.
   - Output wording changes → update Rust strings + tests.
4. Sync documentation (mandatory, same PR): diff the new snapshot's
   `docs/` against this repo's `docs/` and port every required change.
   Standing adjustments for copied docs:
   - `skills …` everywhere — never `npx skills`.
   - No cross-references to the upstream GitHub repository: link the
     local copies in `docs/` instead (functional example source URLs
     such as `skills add https://github.com/vercel-labs/agent-skills`
     stay — they are inputs, not references).
   - Telemetry sections rewritten for this port (no telemetry
     collected; audit requests unchanged, see `docs/troubleshooting.md`).
   - `docs/api.md` does not exist in this repo (CLI-only port);
     do not re-add it from upstream snapshots.
   Verify: every relative link in `docs/` and `README.md` resolves to a
   file in this repo, and every documented command/flag exists in
   `skills --help` output.
5. Bump Rust crate `version` in `Cargo.toml` to `X.Y.Z` in the same PR.
6. Only then add new divergence normalizations to the harness, each
   justified by a deliberate-decision note (cf. Port contracts above).
7. Merge gate: alignment offline lane green (including `schema-sync`)
   + full cargo suite green + docs sync verified (step 4).

## Troubleshooting

- `reference dep install failed`: network/npm registry; clear cache dir
  (`$ALIGNMENT_CACHE` or `/tmp/skills-ts-vendor-*`) and re-run.
- DIFF kept dirs: paths printed per case; inspect twin trees directly.
- Version mismatch failure: pin vs snapshot drift — see bump procedure.
- Slow first run: Node/pnpm via mise + reference deps download once
  (needs network on first run; cached afterwards).
