# AGENTS.md

Rust port of the `skills` CLI (`referenences/vendor/skills/`, v1.10.1).
Pure Rust, CLI only — no JS/TS API. See `PORTING.md` for status and mapping.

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
sudo apt-get update && sudo apt-get install -y build-essential binutils libc6-dev pkg-config git-lfs perl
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
mise exec -- cargo test            # full suite (red until step 2 lands)
mise exec -- cargo test --test sanitize-name
mise exec -- cargo fmt
```

State: all 133 test files ported and compiling; lib functions in `src/`
are `todo!()` stubs, so most tests fail by design until implemented.
Details and the step-2 plan: `PORTING.md`.
