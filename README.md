# skills

CLI for the open agent skills ecosystem. Discover reusable agent instructions at [skills.sh](https://skills.sh).

<!-- agent-list:start -->
Supports **OpenCode**, **Claude Code**, **Codex**, **Cursor**, and [74 more](docs/agents.md).
<!-- agent-list:end -->

> **Rust edition.** This is a native Rust port of the TypeScript `skills` CLI
> feature-parity with the original:
>
> - **Single binary.** One static executable (~8.5 MB). No Node.js runtime,
>   no `node_modules`, nothing to install besides `git` (and `git-lfs` for
>   repositories that use LFS) on your PATH.
> - **Much faster.** Cold start is ~5 ms vs ~160 ms for the Node.js build
>   (measured over repeated `--version` runs) — roughly 35× snappier to
>   invoke, script, and embed in agent tooling.
> - **Lockfile compatible.** Reads and writes the same `skills-lock.json`
>   (v2/v1) format. Locks produced by the TypeScript CLI restore with this
>   binary and vice versa.
> - **No telemetry.** Usage tracking is removed entirely. Security-audit
>   lookups against skills.sh remain, as upstream.
> - **CLI only.** There is intentionally no library API — this binary is the
>   product.


## Install

Download a prebuilt archive from this repository's [GitHub Releases](https://github.com/ophiosdev/skills-cli/releases/latest) page:

| Platform                      | Artifact                                   |
| ----------------------------- | ------------------------------------------ |
| Linux x86_64                  | `skills-x86_64-unknown-linux-musl.tar.gz`  |
| Linux aarch64                 | `skills-aarch64-unknown-linux-musl.tar.gz` |
| macOS Apple Silicon (aarch64) | `skills-aarch64-apple-darwin.tar.gz`       |
| macOS Intel (x86_64)          | `skills-x86_64-apple-darwin.tar.gz`        |
| Windows x86_64                | `skills-x86_64-pc-windows-msvc.zip`        |
| Windows aarch64               | `skills-aarch64-pc-windows-msvc.zip`       |

Example install on Linux x86_64 (replace the target triple for macOS or Linux aarch64):

```bash
tmpdir=$(mktemp -d)
curl -fsSL https://github.com/ophiosdev/skills-cli/releases/latest/download/skills-x86_64-unknown-linux-musl.tar.gz \
  | tar -xz -C "$tmpdir"
install -m 755 "$tmpdir"/*/skills ~/.local/bin/skills
rm -rf "$tmpdir"
```

Or build from source (requires [mise](https://mise.jdx.dev) and a C toolchain):

```bash
mise install
mise exec -- cargo build --release
# binary at target/release/skills
```

Runtime requirements: `git` and `git-lfs` on PATH (used for cloning skill
repositories, same as the TypeScript CLI).

## Quick Start

Install to the current project by default; pass `-g` for user-wide installs:

```bash
# Add skills from a repo (interactive)
skills add vercel-labs/agent-skills

# Target one skill and agent
skills add vercel-labs/agent-skills --skill web-design-guidelines -a claude-code

# Search skills.sh
skills find

# Run one skill without installing (omit --agent to print the prompt)
skills use vercel-labs/agent-skills@web-design-guidelines --agent claude-code

# Sync skills bundled in npm dependencies and package.json
skills sync -y

# Restore project skills from skills-lock.json
skills install

# Scaffold a new SKILL.md
skills init my-skill
```

## Commands

| Command | Description |
| --- | --- |
| [`skills add <source>`](docs/commands.md#skills-add) | Install skills from git repos, URLs, or local paths |
| [`skills find [query]`](docs/commands.md#skills-find) | Search for skills |
| [`skills install`](docs/commands.md#skills-install) | Restore skills from `skills-lock.json` |
| [`skills sync`](docs/commands.md#skills-sync) | Sync skills from npm packages and `package.json` |
| [`skills list`](docs/commands.md#skills-list) | List installed skills |
| [`skills use <source>@<skill>`](docs/commands.md#skills-use) | Run one skill without installing |
| [`skills check`](docs/commands.md#skills-check) | Check for updates and local changes |
| [`skills update [skills...]`](docs/commands.md#skills-update) | Update installed skills |
| [`skills remove [skills...]`](docs/commands.md#skills-remove) | Remove installed skills |
| [`skills init [name]`](docs/commands.md#skills-init) | Create a `SKILL.md` template |
| [`skills config`](docs/commands.md#skills-config) | View, edit, and validate YAML config |

Run `skills --help` or read the [CLI reference](docs/commands.md) for all flags and source formats.

## Lock File Content Hash

`skills-lock.json` (version 2) stores a `computedHash` for each project skill over the files installed into `.agents/skills/<name>`. `list`, `check`, and `install --frozen-lockfile` compare it against disk. External tools can reproduce it:

1. Collect every file in the skill folder, skipping `metadata.json`, `.git`, `__pycache__`, and `__pypackages__`. Follow symlinks to files or folders; skip broken symlinks, loops, symlinks into `.git`, and symlinks outside the limit (repo root for `github`, `gitlab`, and `git` sources; skill folder for local paths).
2. Normalize each file path relative to the skill folder with `/` separators.
3. Replace CRLF with LF in text files (files without a NUL byte). Leave binary files unchanged.
4. Sort files by raw UTF-8 path bytes (no locale-aware sort).
5. Feed `path`, NUL, decimal ASCII byte length (after step 3), NUL, and file content for each file into one SHA-256 digest.
6. Format the digest as lowercase hex.

Test vectors:

| Files | `computedHash` |
| --- | --- |
| none | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` |
| `SKILL.md` = `# hi\n` | `93c36952d8843b33e68ae970ebabcc03e1687c9bb0dd1ecaf357060318952f55` |
| `SKILL.md` = `a\n`, `docs/b.md` = `b\n` | `b22c4d22aa319d2924312fa18fcbfedc88fa89c74dbd8f298c683e1caf7b7f24` |

The last vector equals `printf 'SKILL.md\0002\000a\ndocs/b.md\0002\000b\n' | sha256sum`.

Git entries also store `commit`. `skills install` (with or without `--frozen-lockfile`) and `skills sync --frozen-lockfile` fetch that commit instead of the latest commit on `ref`, keeping `computedHash` stable after upstream changes. `skills update` advances `commit` and backfills it on older entries. The Git host must support fetching commits by SHA (GitHub and GitLab do).

Skills installed with `--rename` hash the installed copy (whose `SKILL.md` frontmatter holds the new `name`), so the hash differs from upstream.

Reading a v1 lock upgrades it offline: installed skills matching their v1 hash receive a computed v2 hash; other entries receive an empty hash until `skills install` refetches them (`--frozen-lockfile` fails until then).

## Documentation

- [CLI reference](docs/commands.md): source formats, flags, sync, restore, and config
- [Supported agents](docs/agents.md): agent IDs, skill directories, and feature matrix
- [Creating skills](docs/creating-skills.md): `SKILL.md` frontmatter, discovery paths, and plugin manifests
- [Troubleshooting and configuration](docs/troubleshooting.md): common fixes, env vars, and submodules

## Telemetry

`skills` collects no telemetry. Security-audit requests run for confirmed-public GitHub repositories only; set `DISABLE_TELEMETRY=1` or `DO_NOT_TRACK=1` to disable them. See [security-audit details](docs/troubleshooting.md#security-audit).

## Related Links

- [Skills Directory](https://skills.sh)
- [Agent Skills Specification](https://agentskills.io)
- [Vercel Agent Skills](https://github.com/vercel-labs/agent-skills)

## License

[MIT License](LICENSE).

## Differences From the TypeScript Implementation

- Native Rust binary — no Node.js runtime, faster startup, single file to ship.
- No telemetry collection.
- CLI only — there is no programmatic/library API.
- Commands run as `skills …` directly (no `npx` prefix needed).

Everything else — commands, flags, lockfile format, agent handling, and
security-audit reporting — aims **always** for parity with upstream. Alignment
against the vendored upstream snapshot is verified by an automated
comparison harness; see [PROCESS.md](PROCESS.md).

## Development

```bash
mise install                              # pinned toolchain (rust, node, pnpm)
mise exec -- cargo test -- --test-threads=2
mise exec -- cargo build --release
mise exec -- node --test tests/node/alignment.mjs   # Rust vs vendored TS comparison
```

## Contributing

Feature requests and pull requests are genuinely welcome — bring them, please 💖.
Every proposal gets a substantive review: if something is declined, you get a
concrete reason, the trade-offs considered, and a viable path forward. No
drive-by dismissals, no brush-offs.

Good contributions of any size, from typo fixes to new agent definitions to
new features, are merged on their merits ✨.
