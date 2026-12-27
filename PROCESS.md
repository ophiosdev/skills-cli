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
    D --> FLT["Filter inventory: drop TS-perf,<br/>TS-security, repo-settings<br/>changes"]
    FLT --> S["Sync schema/config.json<br/>top-level mirror +<br/>key check vs Rust schema"]
    S --> E["Check out pinned tag in snapshot<br/>clone + build Rust release"]
    E --> F["Run alignment harness<br/>offline lane, 30 cases<br/>twin dirs: exits, output,<br/>trees, lockfiles"]
    F --> G{"Any unexplained<br/>diffs?"}
    G -->|"yes"| H["Triage diffs + read linked PRs:<br/>implement Rust changes<br/>port new upstream tests<br/>allowlist deliberate divergences"]
    H --> F
    G -->|"no"| I{"Merge gates green?<br/>alignment + full cargo suite<br/>+ completions complete"}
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
  (`[env]` section).
- Runtime pins live beside it: `node` (upstream `engines`), `pnpm`
  (upstream `packageManager`). Rust via mise as usual.
- The alignment reads the pin from `.mise.toml` (env var override
  `SKILLS_TS_VERSION` wins) and **fails loudly** if the vendored snapshot's
  `package.json` version differs from the pin.
- Reference snapshot is **not checked in** (its local directory is
  gitignored). Keep a persistent local clone of `<SKILLS_TS_REPO>`
  and point the harness at it with `SKILLS_SNAPSHOT_DIR` (per-machine
  env, never committed): you check out the pinned release tag
  (`v<SKILLS_TS_VERSION>`) there; the harness installs deps once and
  asserts the clone's `package.json` version matches the pin. No
  tarballs anywhere —
  bumps are `fetch` + `checkout` in that same clone. CI clones into
  runner temp the same way (`.github/workflows/alignment.yml`).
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
  the telemetry-event wording; cross-host Git submodules skip by default
  (`git.submodules: all` is explicit global opt-in); sync lock-only case adds the
  `skills install` hint line and `No skills found in node_modules`
  spinner wording; `file://` global lock tracking deviates by design
  (ported tests require it; update fetches via clone + locked subpath).
- **Scope:** pure Rust CLI only — no library API, no JS/TS bindings.
  Security-audit lookups stay (separate feature from telemetry).
- **Runtime deps:** system `git` + `git-lfs` as subprocesses (no git
  library); lockfiles v1/v2 readable/writable, byte-compatible hashes.

## Alignment harness

Location: `tests/node/alignment.mjs` (Node stdlib only, no repo deps).

Reference: the pinned snapshot checked out at its release tag in the
local clone at `$SKILLS_SNAPSHOT_DIR`, deps installed once with the
pinned pnpm, run from source via `node src/cli.ts` (Node type
stripping). The published npm tarball for the same version string is
**not** equivalent — the snapshot is ahead of the release — and must
not be used as reference. The harness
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
  migrate legacy (dry-run/JSON/apply), sync fixture, sync lock-only,
  update-local, update --json, check-local, use-local, aliases,
  config round-trip, error cases, malformed lock.
- **Network (future, not in harness):** GitHub clone adds, `find`,
  flagged-audit live cases. Add as separate opt-in cases only when
  they can be made non-flaky (stub servers preferred over live network).

## Working mode: one change at a time

Work like a human would — one change at a time, finished and verified
before touching the next:

- Bump step 1 produces only a shallow inventory + filter decisions
  (file lists, PR titles, release notes). Do not deep-analyze or start
  implementing more than one item there.
- Then take ONE surviving change: read its linked PR docs and diff,
  implement it in Rust, add/update tests, verify (targeted cargo
  tests + the alignment case covering that change).
- Only when that change is done and verified, move to the next item.
- Never batch-analyze or batch-implement a whole release in one pass.
  After picking an item, the first visible output is a code/test diff
  within minutes — not a long silent analysis with no changes.
- If one change turns out too large, split it into sub-steps, finish
  and verify each sub-step, and say so explicitly. If blocked or
  unsure, stop and ask (step 3 guardrail) instead of wandering.

### Progress reporting (mandatory)

Silence is a defect. Report at every phase transition, in the open:

- **Phase start:** name the phase (inventory/filter, schema sync,
  alignment run, triage item N, docs sync, verification/gates).
- **After inventory + filter (step 1):** table of ALL identified
  changes with verdicts, e.g.:

  | # | Change (PR / files) | Verdict | Reason |
  |---|---|---|---|
  | 1 | `#3126 universal .agents/skills` | keep | observable: agent dirs |
  | 2 | `perf: faster hash` | drop | no observable behavior change |

- **Before analyzing an item:** name it (PR number/title/files).
- **Before implementing:** state the plan (Rust files touched, tests
  to port/add, alignment case expected to turn green).
- **After implementing:** report verification results for that item
  (targeted tests + alignment case), then name the next item.
- **Long steps:** if anything runs more than ~2 minutes without
  output (downloads, builds, test suites), send an interim status
  (what is running, what it waits on) instead of going silent.

## Bump procedure

When upstream releases `X.Y.Z`:

1. PR (working tree only — never commit, see `AGENTS.md` git rules):
   - Clone or update the reference repo locally (gitignored, local
     reading/diffing only — the harness fetches by pin itself):
     `git clone https://github.com/vercel-labs/skills <snapshot-dir>`
     or, if it already exists, `git -C <snapshot-dir> fetch --tags origin`
     (ensure `origin` is `vercel-labs/skills`; add it as upstream
     remote if the local clone tracks a fork).
   - Check out the new target release there:
     `git -C <snapshot-dir> checkout vX.Y.Z`.
     Bump `SKILLS_TS_VERSION` in `.mise.toml` to `X.Y.Z`
     (+ `SKILLS_TS_REPO` if the snapshot source repo changes);
     harness fails loudly on version mismatch.
   - Diff against the last target release in the clone:
     `git -C <snapshot-dir> diff <prev-tag>..vX.Y.Z --stat`, then
     per-file diffs for the files that matter.
   - Understand the changes together with the release description
     for `vX.Y.Z` (GitHub release page, or MCP/API release lookup —
     public repo, no auth needed). Deep file reading uses the same
     clone (`git diff`/`git show` per file) — no tarballs anywhere.
   - Filter the inventory BEFORE deep reading. Drop, without PR
     deep-dive:
     - pure TypeScript performance/internal refactors with no
       CLI-observable behavior change;
     - TypeScript-specific security changes (dependency/toolchain
       hardening, CI security config) — unless they change observable
       CLI behavior or security-audit semantics, which do transfer;
     - GitHub repository settings (workflows, templates, CODEOWNERS,
       automations, release tooling) — never ported.
   - For every surviving item, read its linked PR documentation
     (release notes link PRs as `#NNNN`): fetch the PR description
     and linked context via GitHub MCP PR lookup or the public API
     (`GET /repos/<SKILLS_TS_REPO>/issues/<n>` / `/pulls/<n>`), and
     combine it with the code diff. PR intent + code semantics decide
     the Rust implementation in step 3 — release notes alone are
     highlights, not specification.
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
3. Run alignment. Triage DIFFs, one change at a time (see
   "Working mode" above):
   - Interpret every TypeScript diff together with the release
     description and the linked PR documentation (step 1), then
     decide the Rust implementation from all three. If semantics are ambiguous — or whether
     a diff is a fix-vs-normalize call is unclear — STOP and ask the
     human. Never guess, never normalize an unexplained diff away.
   - Pure TypeScript performance/internal refactors with no
     CLI-observable behavior change (output, files, exit codes) →
     ignore deliberately. If a perf change alters observable limits,
     timeouts, or errors, treat it as behavioral and port it.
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
5. Verify shell completions are complete (mandatory, same PR):
   `skills completions` is Rust-only — upstream has no completion spec
   to diff against — so completeness is measured against this repo's
   own parser: the dispatch table in `src/cli.rs` and each command's
   `*_specs()` list feeding `completions_command()` in
   `src/commands/completions.rs` (flags flow from specs; subcommands,
   aliases, and positionals are hand-listed there).
   - Inventory every command, alias, subcommand, positional, and flag
     the bump added, removed, or renamed (upstream `cli.ts` dispatch
     plus the Rust specs from step 3). For each delta:
     - new command → dispatch in `src/cli.rs` + a subcommand entry
       with its specs fn in `completions_command()`;
     - new/renamed alias or `config` subcommand, changed positional →
       update the hand-listed aliases/`positional(...)` entries;
     - new/changed flag → confirm it reaches the tree via `*_specs()`
       (new optional-value flags need the `arg_from_spec` special case,
       cf. sync `--gitignore`);
     - deliberately hidden upstream names stay absent (cf. the
       `experimental_install` note in `completions.rs`).
   - Extend the `every_spec_flag_reaches_clap_tree` cases in
     `completions.rs` tests with any new command: the hardcoded cases
     list does not auto-discover commands, so a missing entry fails
     silently.
   - Verify: `mise exec -- cargo test completions -- --test-threads=2`
     passes, and all six shells generate and mention every new
     command/flag: `for s in bash elvish fish nushell powershell zsh;
     do ./target/release/skills completions "$s" >/dev/null || exit 1;
     done` (build the release first, see Alignment harness).
   A bump that adds or renames a command or flag without a completions
   counterpart is a finding, not paperwork (same rule as step 2).
6. Bump Rust crate `version` in `Cargo.toml` to `X.Y.Z` in the same PR.
7. Only then add new divergence normalizations to the harness, each
   justified by a deliberate-decision note (cf. Port contracts above).
8. Merge gate: alignment offline lane green (including `schema-sync`)
   + full cargo suite green + docs sync verified (step 4)
   + completions verified (step 5).

## Troubleshooting

- `reference dep install failed`: network/npm registry; clear cache dir
  (delete `node_modules` inside `$SKILLS_SNAPSHOT_DIR`) and re-run.
- DIFF kept dirs: paths printed per case; inspect twin trees directly.
- Version mismatch failure: pin vs snapshot drift — see bump procedure.
- Slow first run: Node/pnpm via mise + reference deps download once
  (needs network on first run; cached afterwards).
