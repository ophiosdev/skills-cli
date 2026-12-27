# Troubleshooting and configuration

[README](../README.md)

## Troubleshooting

### "No skills found"

Verify the repository contains `SKILL.md` files with both `name` and `description` in YAML frontmatter.

### Skill not loading in agent

- Verify the installed path matches the agent's skill directory.
- Check the agent's skill-loading documentation.
- Validate the `SKILL.md` YAML frontmatter.

### Permission errors

Confirm write access to the target directory.

### Well-known index too large

`skills` caps well-known `index.json` responses at 1 MiB by default. Raise the limit up to 64 MiB with `wellKnown.maxIndexSize` in local or global YAML config:

```bash
skills config set wellKnown.maxIndexSize 8MiB
```

## Environment Variables

| Variable | Description |
| --- | --- |
| `INSTALL_INTERNAL_SKILLS` | Set to `1` or `true` to show and install `internal: true` skills |
| `SKILLS_CONFIG` | Load one YAML config file instead of local/global discovery |
| `SKILLS_NO_CONFIG` | Set to `1` or `true` to ignore all YAML config files |
| `DISABLE_TELEMETRY` | Disable security-audit requests |
| `DO_NOT_TRACK` | Alternative flag to disable security-audit requests |
| `GITHUB_TOKEN` | Optional token for authenticated GitHub API requests and HTTPS clones |
| `GH_TOKEN` | Fallback token for authenticated GitHub API requests and HTTPS clones |
| `GITLAB_TOKEN` | Optional token for authenticated GitLab HTTPS clones (`gitlab.com` or `CI_SERVER_URL`) |
| `CI_JOB_TOKEN` | Fallback GitLab CI job token for authenticated HTTPS clones (`gitlab.com` or `CI_SERVER_URL`) |

```bash
INSTALL_INTERNAL_SKILLS=1 skills add vercel-labs/agent-skills --list
```

## Git Submodules

`skills` initializes submodules in a cloned repository on the same host only. It skips cross-host submodules with a `SKILLS_SUBMODULE_OTHER_HOST` warning so an untrusted `.gitmodules` cannot send your SSH keys or Git credentials to another host.

To allow cross-host submodules from trusted repositories, set `git.submodules: all` in global config (`~/.config/skills/config.yaml`):

```bash
skills config set -g git.submodules all
```

`skills` ignores `git` keys in project `skills.config.yaml`.

## Security-audit

GitHub repository and skill identifiers are sent only for repositories that GitHub positively confirms are public. Sources on other Git hosts are not reported, because their visibility cannot be verified. Set `DISABLE_TELEMETRY=1` or `DO_NOT_TRACK=1` to disable security-audit requests.
