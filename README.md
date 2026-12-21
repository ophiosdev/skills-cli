# skills

The CLI for the open agent skills ecosystem — implemented in Rust.

Agent skills are reusable instructions that teach coding agents how to perform tasks,
from reviewing code to working with a library. Discover skills at [skills.sh](https://skills.sh).

Supports **OpenCode**, **Claude Code**, **Codex**, **Cursor**, and [75 more](docs/agents.md) — 79 agents total.

> **Rust edition.** This is a native Rust port of the TypeScript `skills` CLI
> feature-par with the original:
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

Download a prebuilt binary from this repository's GitHub Releases page:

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

## Install a Skill

Run this from your project:

```bash
skills add vercel-labs/agent-skills
```

Choose the skills and coding agents to install to. Skills are installed to the current
project by default; add `-g` to make them available across projects.

```bash
# Choose one skill and agent
skills add vercel-labs/agent-skills --skill web-design-guidelines -a claude-code

# Browse available skills
skills find
```

See `skills add --help` for source formats, private repositories, and all options.

## Other Commands

| Command                       | Description                      |
| ----------------------------- | -------------------------------- |
| `skills find [query]`         | Search for skills                |
| `skills install`              | Restore skills from the lock     |
| `skills sync`                 | Sync skills from npm packages    |
| `skills list`                 | List installed skills            |
| `skills use <source>@<skill>` | Use one skill without installing |
| `skills check`                | Check for available updates      |
| `skills update [skills...]`   | Update installed skills          |
| `skills remove [skills...]`   | Remove installed skills          |
| `skills init [name]`          | Create a skill template          |

Run `skills --help` for examples and options.

## Use a Skill Without Installing

Generate a prompt for a skill, or launch a supported coding agent with it:

```bash
skills use vercel-labs/agent-skills@web-design-guidelines --agent claude-code
```

Omit `--agent` to print the prompt instead.

## Sync Skills From npm Packages

Some npm packages bundle instructions for your agent alongside their code. Sync links them into your project so they update with the dependency, and also installs skill packs declared in `package.json`:

```bash
npm install -D skills agent-browser
skills sync -y
```

## Restore Project Skills

Project installs are recorded in `skills-lock.json`. Commit it, then restore the skills on another machine or in CI:

```bash
skills install
```

## Lock File Content Hash

`skills-lock.json` (version 2) records a `computedHash` for each project skill. The hash covers the files the CLI installs into `.agents/skills/<name>`, so `list`, `check`, and `install --frozen-lockfile` can compare it with what is on disk. Tools that check skills themselves can compute the same value:

1. Collect every file in the skill folder. Leave out `metadata.json` files and the `.git`, `__pycache__`, and `__pypackages__` folders, because the installer does not copy them. A symlink counts as the file or folder it points to. Leave out a symlink that is broken, loops, points into a `.git` folder, or points outside the limit. For a skill from a Git source (`github`, `gitlab`, or `git`), the limit is the root of the repository. For a skill from a local path, the limit is the skill folder.
2. Give each file a path relative to the skill folder, with `/` as the separator.
3. For a text file (a file that contains no NUL byte), replace each CRLF with LF. Do not change binary files.
4. Sort the files by the UTF-8 bytes of their paths. Do not use a locale-aware sort.
5. For each file in that order, feed `path`, a NUL byte, the content length in bytes as decimal ASCII, a NUL byte, and the content into one SHA-256. The content length is counted after step 3.
6. The hash is the lowercase hex digest.

Test vectors:

| Files                                   | `computedHash`                                                     |
| --------------------------------------- | ------------------------------------------------------------------ |
| none                                    | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` |
| `SKILL.md` = `# hi\n`                   | `93c36952d8843b33e68ae970ebabcc03e1687c9bb0dd1ecaf357060318952f55` |
| `SKILL.md` = `a\n`, `docs/b.md` = `b\n` | `b22c4d22aa319d2924312fa18fcbfedc88fa89c74dbd8f298c683e1caf7b7f24` |

The last vector equals `printf 'SKILL.md\0002\000a\ndocs/b.md\0002\000b\n' | sha256sum`.

For a Git source, the entry also records the `commit` the skill came from. `skills install` (with or without `--frozen-lockfile`) and `skills sync --frozen-lockfile` fetch that commit, not the latest commit on `ref`, so a restore still matches `computedHash` after the source repository changes. `skills update` moves `commit` forward, and it adds a `commit` to an older entry that has none. The server must allow fetching a commit by its SHA. GitHub and GitLab allow this.

A skill installed with `--rename` is hashed as it is installed: its `SKILL.md` has the new `name` in the frontmatter, so the hash differs from the upstream folder's hash.

A version 1 lock is upgraded when it is read, without network access. An installed skill whose files still match its version 1 hash gets a new hash computed from those files. Any other entry gets an empty hash, because there is nothing trusted to check it against. `skills install` fetches those skills again and records new hashes, and `--frozen-lockfile` fails until that is done.

## Supported Agents

The CLI detects installed agents and lets you choose where skills are installed.
See [all supported agents, installation paths, and compatibility](docs/agents.md).

## Creating Skills

```bash
skills init my-skill
```

Edit the generated `SKILL.md` with instructions for your agent.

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

## License

This project is licensed under the [MIT License](LICENSE).
