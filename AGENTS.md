# AGENTS.md

Rust port of the `skills` CLI (upstream v1.10.1; reference snapshot
fetched by pin — see `PROCESS.md`).
Pure Rust, CLI only — no library API surface. See `PROCESS.md` for
alignment process and port contracts.

## Git rules (hard rule)

- Never commit, tag, push, reset, rebase, amend, stash-pop, or otherwise
  change git history or refs. Read-only git (`status`, `log`, `diff`) only.
- All changes stay in the working tree for the human to review and commit.
  The human owns commits, tags, and pushes — including GPG signing.

## 1. Check tools first (before any build/test work)

Run these checks and fix what is missing. Do not improvise toolchains
(no manual rustup/zig/gcc extraction, no downloaded tarballs).

System tools (check only):

```bash
for t in cc gcc ld as ar git git-lfs pkg-config perl; do
  command -v "$t" >/dev/null && echo "ok: $t" || echo "MISSING: $t"
done
cc --version | head -1
git --version
```

If any system tool is missing, stop and tell the user to install the
system packages (the agent usually has no sudo). Exact command (Debian):

```bash
apt-get update && apt-get install -y build-essential binutils libc6-dev pkg-config git-lfs perl
```

`build-essential` provides `gcc`/`cc` and `make`; `binutils` provides
`ld`/`as`/`ar`; `libc6-dev` provides the C runtime objects Rust links against.

Userland tools (Rust) are installed with mise, never by hand:

```bash
command -v mise >/dev/null && echo "ok: mise" || echo "MISSING: mise"
mise exec -- cargo --version || mise use -g rust@stable
mise exec -- rustc --version
```

If `cargo` is unavailable through mise, install it with
`mise use -g rust@stable` and re-check. Optional fallback linker:
`mise use -g zig@latest` (only if the system `cc` cannot link).

## 2. Build and test

```bash
mise exec -- cargo test --no-run   # compile all tests
mise exec -- cargo test -- --test-threads=2
mise exec -- cargo test --test sanitize-name -- --test-threads=2
mise exec -- cargo fmt
```
