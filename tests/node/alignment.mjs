#!/usr/bin/env node
// Rust <-> TypeScript CLI alignment (offline lane).
//
// Runs identical command scripts against both binaries in twin temp
// dirs and diffs exit codes, normalized stdout/stderr, file trees, and
// lockfiles (semantically). The reference is a persistent local clone
// (SKILLS_SNAPSHOT_DIR) checked out at the pinned commit
// (SKILLS_TS_REPO + SKILLS_TS_VERSION in repo-root .mise.toml) and run from
// source (`node src/cli.ts`). The published npm tarball for the same
// version string is NOT equivalent (snapshot is ahead) — never use it.
//
// Usage:
//   mise exec -- cargo build --release
//   mise exec -- node --test tests/node/alignment.mjs [--keep]
//   filter: mise exec -- node --test --test-name-pattern=<substr> tests/node/alignment.mjs
// Env: SKILLS_BIN (rust binary), SKILLS_SNAPSHOT_DIR (required: local clone
//      of SKILLS_TS_REPO, checked out at tag v<SKILLS_TS_VERSION>).
// See PROCESS.md for rationale and allowlist policy.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const keep = process.argv.includes("--keep");

function readPin() {
  if (process.env.SKILLS_TS_VERSION) return process.env.SKILLS_TS_VERSION;
  const toml = fs.readFileSync(path.join(repoRoot, ".mise.toml"), "utf8");
  const m = toml.match(/SKILLS_TS_VERSION\s*=\s*"([^"]+)"/);
  if (!m) throw new Error("SKILLS_TS_VERSION pin not found in .mise.toml");
  return m[1];
}

const TS_VERSION = readPin();

function rustBin() {
  const env = process.env.SKILLS_BIN;
  if (env) return env;
  const name = process.platform === "win32" ? "skills.exe" : "skills";
  return path.join(repoRoot, "target", "release", name);
}

function readPinVar(name) {
  if (process.env[name]) return process.env[name];
  const toml = fs.readFileSync(path.join(repoRoot, ".mise.toml"), "utf8");
  const m = toml.match(new RegExp(`${name}\\s*=\\s*"([^"]+)"`));
  if (!m) throw new Error(`${name} pin not found in .mise.toml (see PROCESS.md)`);
  return m[1];
}

// Reference = persistent local clone at SKILLS_SNAPSHOT_DIR, checked out
// by the operator at the pinned release tag (see PROCESS.md bump step 1)
// and run from source. No tarballs, no SHA pin: the clone persists across
// bumps (fetch + checkout tag). The published npm tarball for the same
// version string is NOT equivalent (snapshot is ahead of the release)
// — never use it as reference.
function ensureReference() {
  const dir = process.env.SKILLS_SNAPSHOT_DIR;
  if (!dir) {
    throw new Error(
      `SKILLS_SNAPSHOT_DIR is not set; clone https://github.com/${TS_REPO} somewhere local, ` +
      `check out tag v${TS_VERSION}, and point SKILLS_SNAPSHOT_DIR at it (see PROCESS.md, "Pinning")`,
    );
  }
  const entry = path.join(dir, "src", "cli.ts");
  if (!fs.existsSync(entry)) {
    throw new Error(
      `reference cli.ts not found under SKILLS_SNAPSHOT_DIR=${dir}; ` +
      `clone https://github.com/${TS_REPO} there first (see PROCESS.md)`,
    );
  }
  const pkg = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8"));
  if (pkg.version !== TS_VERSION) {
    throw new Error(
      `pin mismatch: SKILLS_TS_VERSION=${TS_VERSION} but snapshot clone is ${pkg.version}; ` +
      `check out tag v${TS_VERSION} in the clone (see PROCESS.md)`,
    );
  }
  if (!fs.existsSync(path.join(dir, "node_modules"))) {
    // Full install (devDeps included): source-run imports picocolors etc.
    // pnpm resolved via mise in the repo tree; bare shims cannot resolve
    // versions outside it. npm hangs behind some proxies; pnpm not.
    const which = spawnSync("mise", ["which", "pnpm"], { cwd: repoRoot, encoding: "utf8" });
    const pnpmBin = which.status === 0 && which.stdout.trim() ? which.stdout.trim() : "pnpm";
    const inst = spawnSync(pnpmBin, ["install", "--ignore-scripts"], {
      cwd: dir,
      encoding: "utf8",
      timeout: 600_000,
    });
    if (inst.status !== 0) throw new Error(`reference dep install failed: ${inst.stdout}\n${inst.stderr}`);
  }
  return { entry, dir };
}

const REF = ensureReference();
const RUST_BIN = rustBin();
if (!fs.existsSync(RUST_BIN)) {
  console.error(`rust binary not found at ${RUST_BIN}\nbuild it first: mise exec -- cargo build --release`);
  process.exit(2);
}

const BLOCKED_ENV = ["OPENCODE", "AI_AGENT", "CURSOR", "CLAUDE", "CODEX", "WINDSURF", "CONTINUE", "AIDER"];
function childEnv(home) {
  const env = {};
  for (const [k, v] of Object.entries(process.env)) {
    if (BLOCKED_ENV.some((b) => k.toUpperCase().includes(b))) continue;
    if (["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "SKILLS_GITHUB_API_URL", "SKILLS_AUDIT_URL", "SKILLS_API_URL", "SKILLS_DOWNLOAD_URL", "SKILLS_RAW_URL", "SKILLS_GITHUB_RAW_URL"].includes(k)) continue;
    env[k] = v;
  }
  env.HOME = home;
  env.XDG_CONFIG_HOME = path.join(home, ".config");
  env.XDG_STATE_HOME = path.join(home, ".local", "state");
  env.TERM = "dumb";
  env.NO_COLOR = "1";
  // Automation context: clack spinners stay silent under CI on both CLIs.
  env.CI = "true";
  return env;
}

function runBin(side, args, cwd, env, stdin) {
  const cmd = side === "ts" ? [process.execPath, REF.entry] : [RUST_BIN];
  const r = spawnSync(cmd[0], [...cmd.slice(1), ...args], {
    cwd,
    env,
    input: stdin ?? "",
    encoding: "utf8",
    timeout: 180_000,
  });
  return { code: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

// ---------- normalization (deliberate divergences only) ----------

function stripEmptyYamlDocument(text) {
  const trailing = text.match(/(\r\n|\n)(?:\r\n|\n)*\{\}(?:\r\n|\n)?$/);
  return trailing ? text.slice(0, trailing.index + trailing[1].length) : text;
}

function normalizeText(s, ctx) {
  let out = s;
  out = out.split(ctx.proj).join("$PROJ");
  out = out.split(ctx.root).join("$ROOT");
  out = out.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "").replace(/\x1b\][^\x07]*\x07/g, "");
  out = out.replaceAll("npx skills", "skills");
  // Deliberate divergence: Rust sync spinner wording.
  out = out.replaceAll("No skills found in node_modules", "No skills found");
  // Deliberate divergence: --metadata help drops the telemetry mention.
  out = out.replaceAll(
    "Attach valid JSON to the install telemetry event",
    "Attach valid JSON metadata to the install",
  );
  // Deliberate divergence: help example keyword scrubbed of the TS name.
  out = out.replaceAll("skills find upstream", "skills find typescript");
  out = out.replace(/(skills find typescript) +#/g, "$1 #");
  // JSON parser detail wording differs (serde vs V8); keep diagnostic + path.
  out = out.replace(/Invalid \$PROJ\/skills-lock\.json:.*\. Fix or delete/g, "Invalid $PROJ/skills-lock.json: <parse-error>. Fix or delete");
  // Collapse consecutive duplicate lines (spinner frame counts are timing-dependent).
  // Blank lines carry no semantics here (spinner-frame removal leaves
  // stray blanks/guide lines on the TS side only): drop blanks both
  // sides, then collapse consecutive duplicates.
  // Spinner animation frames are timing-dependent (even TS vs TS runs
  // differ in frame count); drop whole spinner-frame lines.
  // Deliberate divergence: Rust help omits the --no-telemetry line.
  // Deliberate divergence: Rust sync hint line in lock-only case.
  // Keep every surviving line's original delimiter.
  const lines = (out.match(/[^\r\n]*(?:\r\n|[\r\n]|$)/g) ?? [])
    .filter((l) => !/^[◒◐◓◑]/.test(l.trimStart()))
    .filter((l) => !l.includes("--no-telemetry"))
    .filter((l) => !l.includes("restored with `skills install`, not sync"))
    .filter((l) => l.trim() !== "");
  return lines.filter((l, i) => i === 0 || l !== lines[i - 1]).join("");
}

function sortDeep(v) {
  if (Array.isArray(v)) return v.map(sortDeep);
  if (v && typeof v === "object") {
    return Object.fromEntries(Object.keys(v).sort().map((k) => [k, sortDeep(v[k])]));
  }
  return v;
}

function normalizeValue(v, ctx) {
  if (typeof v === "string") {
    let s = v.split(ctx.proj).join("$PROJ").split(ctx.root).join("$ROOT");
    s = s.replaceAll("npx skills", "skills");
    return s;
  }
  if (Array.isArray(v)) return v.map((x) => normalizeValue(x, ctx));
  if (v && typeof v === "object") {
    const out = {};
    for (const [k, val] of Object.entries(v)) out[k] = normalizeValue(val, ctx);
    return out;
  }
  return v;
}

function normalizeLock(lock, ctx) {
  const copy = JSON.parse(JSON.stringify(lock));
  for (const entry of Object.values(copy.skills ?? {})) {
    if (entry && typeof entry.source === "string" && !path.isAbsolute(entry.source)) {
      entry.source = path.resolve(ctx.proj, entry.source);
    }
  }
  return JSON.stringify(sortDeep(normalizeValue(copy, ctx)), null, 2);
}

// ---------- fixtures ----------

function writeSkill(dir, name) {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "SKILL.md"), `---\nname: ${name}\ndescription: ${name} skill\n---\n# ${name}\n`);
}

const SETUPS = {
  none() {},
  fixture(ctx) {
    for (const name of ["alpha", "beta", "gamma", "delta"]) {
      writeSkill(path.join(ctx.root, "fixture", "skills", name), name);
    }
  },
  syncpkg(ctx) {
    const pkg = path.join(ctx.proj, "node_modules", "my-pkg");
    writeSkill(path.join(pkg, "skills", "helper"), "helper");
    fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify({ name: "my-pkg", version: "1.0.0" }));
    fs.writeFileSync(path.join(ctx.proj, "package.json"), JSON.stringify({ name: "t", dependencies: { "my-pkg": "*" } }));
  },
  syncpkgGitignoreBrackets(ctx) {
    const pkg = path.join(ctx.proj, "node_modules", "my-pkg");
    writeSkill(path.join(pkg, "skills", "helper"), "helper");
    fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify({ name: "my-pkg", version: "1.0.0" }));
    fs.writeFileSync(path.join(ctx.proj, "package.json"), JSON.stringify({ name: "t", dependencies: { "my-pkg": "*" } }));
    fs.writeFileSync(path.join(ctx.proj, ".gitignore"), ".agents/skills/[[:alpha:]]*\n");
  },
  lockonly(ctx) {
    const lock = {
      version: 2,
      skills: {
        "rust-skills": {
          commit: "0e94a9e517cb2539bfd30694f5d785f610c27374",
          computedHash: "eb4cf75480d31d48bd1ff4f4ac7d9eabe19b50e294d3166fc558b9d8adf526c4",
          skillPath: "SKILL.md",
          source: "leonardomso/rust-skills",
          sourceType: "github",
        },
      },
    };
    fs.writeFileSync(path.join(ctx.proj, "skills-lock.json"), JSON.stringify(lock, null, 2));
  },
  malformed(ctx) {
    fs.writeFileSync(path.join(ctx.proj, "skills-lock.json"), "{invalid json");
  },
  legacy(ctx) {
    // Universal agents' legacy dirs (windsurf/augment -> .agents/skills).
    writeSkill(path.join(ctx.proj, ".windsurf", "skills", "alpha"), "alpha");
    writeSkill(path.join(ctx.proj, ".augment", "skills", "beta"), "beta");
  },
};

// ---------- cases ----------
// step: [args...] | {args, stdin, json} | {mutate(ctx)}

const CASES = [
  { name: "version", setup: "none", steps: [["--version"]] },
  { name: "help-root", setup: "none", steps: [["--help"]] },
  { name: "help-remove", setup: "none", steps: [["remove", "--help"]] },
  { name: "help-config", setup: "none", steps: [["config", "--help"]] },
  { name: "init-empty", setup: "none", steps: [["init"]] },
  { name: "init-named", setup: "none", steps: [["init", "my-skill"]] },
  {
    name: "add-local-all",
    setup: "fixture",
    steps: [["add", path.join("..", "fixture"), "-y"], ["list"], { args: ["list", "--json"], json: true }],
  },
  {
    name: "add-local-skill-copy",
    setup: "fixture",
    steps: [["add", path.join("..", "fixture"), "--skill", "alpha", "--copy", "-y"], ["list"]],
  },
  { name: "add-list-only", setup: "fixture", steps: [["add", path.join("..", "fixture"), "-l"]] },
  {
    name: "install-restore",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "-y"],
      { mutate: (ctx) => fs.rmSync(path.join(ctx.proj, ".agents"), { recursive: true, force: true }) },
      ["install", "--dry-run"],
      ["install"],
    ],
  },
  {
    name: "install-copy",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "-a", "claude-code", "-y"],
      ["install", "--copy", "-a", "claude-code", "--dry-run", "--force"],
      ["install", "--copy", "-a", "claude-code"],
      ["list"],
    ],
  },
  {
    name: "install-dryrun-installed",
    setup: "fixture",
    steps: [["add", path.join("..", "fixture"), "--skill", "alpha", "-y"], ["install", "--dry-run"]],
  },
  {
    name: "remove-named",
    setup: "fixture",
    steps: [["add", path.join("..", "fixture"), "--skill", "alpha", "-y"], ["remove", "alpha", "-y"], ["list"]],
  },
  {
    name: "remove-all",
    setup: "fixture",
    steps: [["add", path.join("..", "fixture"), "-y"], ["remove", "--all"], ["list"]],
  },
  {
    name: "migrate-legacy",
    setup: "legacy",
    steps: [
      { args: ["migrate", "--dry-run", "--all", "--json"], json: true },
      ["migrate", "--dry-run", "--all"],
      ["migrate", "--all", "-y"],
      ["list"],
    ],
  },
  { name: "sync-fixture", setup: "syncpkg", steps: [["sync", "-y"]] },
  { name: "sync-gitignore-bracket-parity", setup: "syncpkgGitignoreBrackets", steps: [["sync", "-y"]] },
  { name: "sync-lock-only", setup: "lockonly", steps: [["sync"]] },
  {
    name: "update-local",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "--skill", "alpha", "-y"],
      { mutate: (ctx) => writeSkill(path.join(ctx.root, "fixture", "skills", "alpha"), "alpha") },
      ["update", "alpha"],
      ["update"],
    ],
  },
  {
    name: "update-json",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "--skill", "alpha", "-y"],
      { args: ["update", "--json", "-y"], json: true },
      { args: ["update", "--json", "-y", "alpha"], json: true },
    ],
  },
  {
    name: "check-json-modified",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "--skill", "alpha", "-y"],
      { args: ["check", "-p", "--json"], json: true },
      {
        mutate: (ctx) =>
          fs.appendFileSync(path.join(ctx.proj, ".agents", "skills", "alpha", "SKILL.md"), "edited\n"),
      },
      { args: ["check", "-p", "--json"], json: true },
    ],
  },
  {
    name: "check-local",
    setup: "fixture",
    steps: [
      ["add", path.join("..", "fixture"), "--skill", "alpha", "-y"],
      {
        mutate: (ctx) =>
          fs.writeFileSync(
            path.join(ctx.root, "fixture", "skills", "alpha", "SKILL.md"),
            "---\nname: alpha\ndescription: alpha changed\n---\n# alpha\n",
          ),
      },
      ["check", "alpha"],
      ["check"],
    ],
  },
  {
    name: "use-local",
    setup: "fixture",
    steps: [["use", `${path.join("..", "fixture")}@alpha`]],
  },
  {
    name: "aliases",
    setup: "fixture",
    steps: [
      ["a", path.join("..", "fixture"), "--skill", "alpha", "-y"],
      ["ls"],
      ["i", "--dry-run"],
      ["upgrade", "alpha"],
      ["a", path.join("..", "fixture"), "--skill", "beta", "-y"],
      ["r", "beta", "-y"],
      ["ls"],
      ["rm", "alpha", "-y"],
      ["ls"],
      ["experimental_install", "--dry-run"],
      ["experimental_sync", "-y"],
    ],
  },
  {
    name: "config-roundtrip",
    setup: "none",
    steps: [
      ["config", "init"],
      ["config", "set", "mode", "copy"],
      ["config", "get", "mode"],
      ["config", "validate"],
      ["config", "unset", "mode"],
      ["config", "get", "mode"],
    ],
  },
  { name: "errors-bogus-command", setup: "none", steps: [["bogus-command"]] },
  { name: "errors-bad-path", setup: "none", steps: [["add", path.join("..", "nonexistent"), "-y"]] },
  { name: "errors-bad-agent", setup: "fixture", steps: [["add", path.join("..", "fixture"), "--agent", "bogus-agent", "-y"]] },
  { name: "errors-unknown-skill", setup: "fixture", steps: [["add", path.join("..", "fixture"), "--skill", "no-such-skill", "-y"]] },
  { name: "malformed-lock-list", setup: "malformed", steps: [["list"]] },
];

// ---------- tree snapshot ----------

function snapshot(proj, ctx) {
  const out = new Map();
  const walk = (dir, rel) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const p = path.join(dir, e.name);
      const r = rel ? `${rel}/${e.name}` : e.name;
      if (e.isSymbolicLink()) {
        const target = fs.readlinkSync(p);
        const resolved = path.resolve(path.dirname(p), target).split(ctx.root).join("$ROOT");
        out.set(r, `link->${resolved}`);
      } else if (e.isDirectory()) {
        out.set(r, "dir");
        walk(p, r);
      } else {
        let content = fs.readFileSync(p);
        if (e.name === "skills.config.yaml") {
          // Deliberate divergence: excised telemetry key mention in the
          // template note, and TS template's trailing empty "{}" doc.
          let text = content.toString("utf8");
          text = text.replace("global-only keys (scope, telemetry, audit, git)", "global-only keys (scope, audit, git)");
          text = stripEmptyYamlDocument(text);
          content = Buffer.from(text);
        }
        out.set(r, `sha256:${createHash("sha256").update(content).digest("hex")}`);
      }
    }
  };
  walk(proj, "");
  return out;
}

function compareTrees(tsProj, rsProj, tsCtx, rsCtx) {
  const diffs = [];
  const a = snapshot(tsProj, tsCtx);
  const b = snapshot(rsProj, rsCtx);
  // Lockfiles compared semantically (path representations may differ).
  const lockA = a.get("skills-lock.json");
  const lockB = b.get("skills-lock.json");
  if (lockA || lockB) {
    if (Boolean(lockA) !== Boolean(lockB)) {
      diffs.push("skills-lock.json presence differs");
      a.delete("skills-lock.json");
      b.delete("skills-lock.json");
    } else {
      let la = null;
      let lb = null;
      try { la = normalizeLock(JSON.parse(fs.readFileSync(path.join(tsProj, "skills-lock.json"), "utf8")), tsCtx); } catch { /* keep hash compare */ }
      try { lb = normalizeLock(JSON.parse(fs.readFileSync(path.join(rsProj, "skills-lock.json"), "utf8")), rsCtx); } catch { /* keep hash compare */ }
      if (la !== null && lb !== null) {
        a.delete("skills-lock.json");
        b.delete("skills-lock.json");
        if (la !== lb) diffs.push(`skills-lock.json differs:\nTS:\n${la}\nRUST:\n${lb}`);
      }
      // Unparseable on either side: fall back to content-hash comparison below.
    }
  }
  for (const k of [...new Set([...a.keys(), ...b.keys()])].sort()) {
    if (a.get(k) !== b.get(k)) diffs.push(`${k}: TS=${a.get(k) ?? "<missing>"} RUST=${b.get(k) ?? "<missing>"}`);
  }
  return diffs;
}

function diffLines(aText, bText, labelA = "TS", labelB = "RUST", cap = 60) {
  const a = aText.split("\n");
  const b = bText.split("\n");
  const n = a.length;
  const m = b.length;
  const dp = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const ops = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) { ops.push([" ", a[i]]); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) { ops.push(["-", a[i]]); i++; }
    else { ops.push(["+", b[j]]); j++; }
  }
  while (i < n) ops.push(["-", a[i++]]);
  while (j < m) ops.push(["+", b[j++]]);
  const out = [`--- ${labelA}`, `+++ ${labelB}`];
  let shown = 0;
  for (let k = 0; k < ops.length && shown < cap; k++) {
    const [mark, line] = ops[k];
    if (mark === " ") {
      const prevChange = ops.slice(Math.max(0, k - 2), k).some(([t]) => t !== " ");
      const nextChange = ops.slice(k + 1, k + 3).some(([t]) => t !== " ");
      if (!prevChange && !nextChange) continue;
    }
    out.push(`${mark}${line}`);
    shown++;
  }
  if (shown >= cap) out.push("... (diff truncated)");
  return out.join("\n");
}

// ---------- runner ----------

function runCase(kase, workRoot) {
  const sides = {};
  for (const side of ["ts", "rs"]) {
    const root = path.join(workRoot, kase.name, side);
    const proj = path.join(root, "proj");
    const home = path.join(root, "home");
    fs.mkdirSync(proj, { recursive: true });
    fs.mkdirSync(home, { recursive: true });
    const ctx = { root, proj, home };
    SETUPS[kase.setup](ctx);
    const env = childEnv(home);
    const steps = [];
    for (const step of kase.steps) {
      if (step && typeof step === "object" && step.mutate) {
        step.mutate(ctx);
        continue;
      }
      const args = Array.isArray(step) ? step : step.args;
      const stdin = Array.isArray(step) ? "" : (step.stdin ?? "");
      const r = runBin(side, args, proj, env, stdin);
      steps.push({ args, json: !Array.isArray(step) && step.json === true, ...r });
    }
    sides[side] = { ctx, steps };
  }
  const diffs = [];
  const tsSteps = sides.ts.steps;
  const rsSteps = sides.rs.steps;
  if (tsSteps.length !== rsSteps.length) diffs.push(`step count differs TS=${tsSteps.length} RUST=${rsSteps.length}`);
  for (let i = 0; i < Math.min(tsSteps.length, rsSteps.length); i++) {
    const t = tsSteps[i];
    const r = rsSteps[i];
    const label = `${kase.name} step${i} [${t.args.join(" ")}]`;
    if (t.code !== r.code) diffs.push(`${label} exit TS=${t.code} RUST=${r.code}`);
    if (t.json) {
      let tv, rv;
      try { tv = JSON.stringify(sortDeep(normalizeValue(JSON.parse(t.stdout), sides.ts.ctx)), null, 2); } catch { tv = `<unparseable TS json>\n${t.stdout}`; }
      try { rv = JSON.stringify(sortDeep(normalizeValue(JSON.parse(r.stdout), sides.rs.ctx)), null, 2); } catch { rv = `<unparseable RUST json>\n${r.stdout}`; }
      if (tv !== rv) diffs.push(`${label} stdout(json) differs:\nTS:\n${tv}\nRUST:\n${rv}`);
    } else {
      const tsOut = normalizeText(t.stdout, sides.ts.ctx);
      const rsOut = normalizeText(r.stdout, sides.rs.ctx);
      if (tsOut !== rsOut) diffs.push(`${label} stdout differs:\n${diffLines(tsOut, rsOut)}`);
      const tsErr = normalizeText(t.stderr, sides.ts.ctx);
      const rsErr = normalizeText(r.stderr, sides.rs.ctx);
      if (tsErr !== rsErr) diffs.push(`${label} stderr differs:\n${diffLines(tsErr, rsErr)}`);
    }
  }
  diffs.push(...compareTrees(sides.ts.ctx.proj, sides.rs.ctx.proj, sides.ts.ctx, sides.rs.ctx));
  return { diffs, sides };
}

const workRoot = fs.mkdtempSync(path.join(os.tmpdir(), "skills-alignment-"));
console.log(`alignment: reference ${TS_VERSION} (${REF.entry})`);
console.log(`alignment: rust binary ${RUST_BIN}`);
console.log(`alignment: workdir ${workRoot}`);

test("output-line-endings", () => {
  const ctx = { proj: "__project__", root: "__root__" };
  for (const ending of ["\n", "\r\n"]) {
    const output = `alpha${ending}◒ pending${ending}beta${ending}`;
    assert.equal(normalizeText(output, ctx), `alpha${ending}beta${ending}`);
    const template = `scope: project${ending}`;
    assert.equal(stripEmptyYamlDocument(`${template}${ending}{}${ending}`), template);
    assert.equal(stripEmptyYamlDocument(template), template);
  }
  assert.equal(normalizeText("alpha\nbeta", ctx), "alpha\nbeta");
  assert.equal(normalizeText("◒ pending\ralpha\r\nbeta\n", ctx), "alpha\r\nbeta\n");
  assert.equal(normalizeText("alpha\r\nrestored with `skills install`, not sync\r\nbeta\n", ctx), "alpha\r\nbeta\n");
});

test("schema-sync", () => {
  // Top-level schema/config.json is a tracked byte-identical mirror of the
  // vendored snapshot's schema (see PROCESS.md, "Schema sync").
  const vendored = fs.readFileSync(
    path.join(REF.dir, "schema", "config.json"),
  );
  const local = fs.readFileSync(path.join(repoRoot, "schema", "config.json"));
  assert.deepEqual(
    local,
    vendored,
    "top-level schema/config.json differs from vendored snapshot; refresh it in the bump PR (see PROCESS.md)",
  );
});

for (const kase of CASES) {
  test(kase.name, { timeout: 300_000 }, () => {
    const { diffs } = runCase(kase, workRoot);
    const caseDir = path.join(workRoot, kase.name);
    if (diffs.length === 0 && !keep) {
      fs.rmSync(caseDir, { recursive: true, force: true });
    }
    assert.deepEqual(
      diffs,
      [],
      diffs.length ? `${diffs.join("\n\n")}\nkept: ${caseDir}/ts ${caseDir}/rs` : "",
    );
  });
}
