# Troubleshooting and configuration

[Back to the README](../README.md)

## Troubleshooting

### "No skills found"

Ensure the repository contains valid `SKILL.md` files with both `name` and `description` in the frontmatter.

### Skill not loading in agent

- Verify the skill was installed to the correct path
- Check the agent's documentation for skill loading requirements
- Ensure the `SKILL.md` frontmatter is valid YAML

### Permission errors

Ensure you have write access to the target directory.

### Well-known index too large

Well-known `index.json` responses are capped at 1 MiB by default. To raise the limit (up to 64 MiB), set `wellKnown.maxIndexSize` in local or global YAML config:

```bash
skills config set wellKnown.maxIndexSize 8MiB
```

### Git submodules are skipped

Git submodules on other hosts are skipped by default. To trust cross-host submodules for all Git sources, set this global-only option:

```bash
skills config set -g git.submodules all
```

## Environment Variables

| Variable                  | Description                                                                |
| ------------------------- | -------------------------------------------------------------------------- |
| `INSTALL_INTERNAL_SKILLS` | Set to `1` or `true` to show and install skills marked as `internal: true` |
| `SKILLS_CONFIG`           | Load a single explicit YAML config file instead of local/global discovery  |
| `SKILLS_NO_CONFIG`        | Set to `1` or `true` to ignore local and global YAML config files          |
| `DO_NOT_TRACK`            | Alternative way to disable security-audit lookups                          |
| `GITHUB_TOKEN`            | Optional explicit token for authenticated GitHub API requests              |
| `GH_TOKEN`                | Fallback explicit token for authenticated GitHub API requests              |

```bash
# Install internal skills
INSTALL_INTERNAL_SKILLS=1 skills add vercel-labs/agent-skills --list
```

## Security-audit

GitHub repository and skill identifiers are sent only for repositories that GitHub positively confirms are public.
Disable audits with `--bypass-audit`, the `audit` config key, or `DO_NOT_TRACK=1`.
