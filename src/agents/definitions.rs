//! Agent definitions ported from `src/agents/definitions`.
//!
//! Lazy: `SPECS` is static data only. No filesystem, env, or homedir access at
//! module scope; paths and detection resolve on each call (env-dependent
//! `global_skills_dir` in upstream is a getter, here it is computed in `get_agent`).

use crate::diagnostics::Result;
use crate::types::{AgentConfig, AgentType};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const UNIVERSAL_AGENT_ID: &str = "universal";
pub const DEFAULT_SELECTED_AGENTS: &[AgentType] = &[
    AgentType::ClaudeCode,
    AgentType::Opencode,
    AgentType::Codex,
    AgentType::Grok,
];
pub const EVE_SUBAGENTS_DIR: &str = "agent/subagents";

/// Project skill dirs searched during discovery (unique specs dirs + legacy,
/// excluding `skills`), sorted. Computed from the upstream tree; verified by script.
pub const AGENT_PROJECT_SKILL_DIRS: &[&str] = &[
    ".adal/skills",
    ".agents/skills",
    ".aider-desk/skills",
    ".augment/skills",
    ".autohand/skills",
    ".bob/skills",
    ".claude/skills",
    ".cline/skills",
    ".codeartsdoer/skills",
    ".codebuddy/skills",
    ".codemaker/skills",
    ".codestudio/skills",
    ".codex/skills",
    ".commandcode/skills",
    ".continue/skills",
    ".cortex/skills",
    ".crush/skills",
    ".devin/skills",
    ".factory/skills",
    ".forge/skills",
    ".github/skills",
    ".goose/skills",
    ".grok/skills",
    ".hermes/skills",
    ".inferencesh/skills",
    ".jazz/skills",
    ".junie/skills",
    ".kilo/skills",
    ".kilocode/skills",
    ".kimchi/skills",
    ".kiro/skills",
    ".kode/skills",
    ".lingma/skills",
    ".mcpjam/skills",
    ".minimax/skills",
    ".moxby/skills",
    ".mux/skills",
    ".neovate/skills",
    ".ona/skills",
    ".opencode/skills",
    ".openhands/skills",
    ".pi/skills",
    ".pochi/skills",
    ".posit/assistant/skills",
    ".qoder/skills",
    ".qwen/skills",
    ".reasonix/skills",
    ".roo/skills",
    ".rovodev/skills",
    ".tabnine/agent/skills",
    ".terramind/skills",
    ".tinycloud/skills",
    ".trae/skills",
    ".vibe/skills",
    ".windsurf/skills",
    ".zcode/skills",
    ".zencoder/skills",
    "agent/skills",
    "data/skills",
];

#[derive(Clone, Copy)]
enum GlobalDir {
    None,
    HomeRel(&'static str),
    ConfigHome(&'static str),
    EnvHome {
        env: &'static str,
        fallback: &'static str,
    },
    OpenClaw,
    Reasonix,
    Hermes,
    Qwen,
}

#[derive(Clone, Copy)]
enum Detect {
    Home(&'static str),
    HomeAny(&'static [&'static str]),
    ConfigHome(&'static str),
    CwdOrHome(&'static str),
    Cwd(&'static str),
    CwdAny(&'static [&'static str]),
    EnvHome {
        env: &'static str,
        fallback: &'static str,
    },
    Codex,
    AstrBot,
    Eve,
    Zed,
    MiniMax,
    ZCode,
    Reasonix,
    OpenClaw,
    Hermes,
    Qwen,
    Never,
}

use Detect::*;

struct Spec {
    ty: AgentType,
    display_name: &'static str,
    skills_dir: &'static str,
    global: GlobalDir,
    detect: Detect,
    legacy_skills_dirs: &'static [&'static str],
    legacy_global_skills_dirs: &'static [GlobalDir],
    show_in_universal_list: Option<bool>,
    show_in_universal_prompt: Option<bool>,
    global_reads_canonical: Option<bool>,
    create_project_skills_dir_by_default: Option<bool>,
    use_command: Option<&'static str>,
    exclude_from_find_skills: Option<bool>,
    owns_canonical_dir: Option<bool>,
    supports_flat_markdown_skill: Option<bool>,
    has_subagents: bool,
}

/// upstream `AGENT_SPECS` order (insertion order of the record).
static SPECS: &[Spec] = &[
    Spec {
        ty: AgentType::AiderDesk,
        display_name: "AiderDesk",
        skills_dir: ".aider-desk/skills",
        global: GlobalDir::HomeRel(".aider-desk/skills"),
        detect: Home(".aider-desk"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // aider-desk
    Spec {
        ty: AgentType::Amp,
        display_name: "Amp",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: ConfigHome("amp"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::ConfigHome("agents/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // amp
    Spec {
        ty: AgentType::Antigravity,
        display_name: "Antigravity",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".gemini/config/skills"),
        detect: HomeAny(&[
            ".gemini/antigravity",
            ".gemini/antigravity-ide",
            ".gemini/config/skills",
            ".gemini/config/config.json",
        ]),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // antigravity
    Spec {
        ty: AgentType::AntigravityCli,
        display_name: "Antigravity CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".gemini/antigravity-cli"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".gemini/config/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // antigravity-cli
    Spec {
        ty: AgentType::Astrbot,
        display_name: "AstrBot",
        skills_dir: "data/skills",
        global: GlobalDir::HomeRel(".astrbot/data/skills"),
        detect: AstrBot,
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // astrbot
    Spec {
        ty: AgentType::AutohandCode,
        display_name: "Autohand Code CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: EnvHome {
            env: "AUTOHAND_HOME",
            fallback: ".autohand",
        },
        legacy_skills_dirs: &[".autohand/skills"],
        legacy_global_skills_dirs: &[GlobalDir::EnvHome {
            env: "AUTOHAND_HOME",
            fallback: ".autohand",
        }],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // autohand-code
    Spec {
        ty: AgentType::Augment,
        display_name: "Augment",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".augment"),
        legacy_skills_dirs: &[".augment/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".augment/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // augment
    Spec {
        ty: AgentType::Bob,
        display_name: "IBM Bob",
        skills_dir: ".bob/skills",
        global: GlobalDir::HomeRel(".bob/skills"),
        detect: Home(".bob"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // bob
    Spec {
        ty: AgentType::ClaudeCode,
        display_name: "Claude Code",
        skills_dir: ".claude/skills",
        global: GlobalDir::EnvHome {
            env: "CLAUDE_CONFIG_DIR",
            fallback: ".claude",
        },
        detect: EnvHome {
            env: "CLAUDE_CONFIG_DIR",
            fallback: ".claude",
        },
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: Some(true),
        use_command: Some("claude"),
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // claude-code
    Spec {
        ty: AgentType::Openclaw,
        display_name: "OpenClaw",
        skills_dir: ".agents/skills",
        global: GlobalDir::OpenClaw,
        detect: OpenClaw,
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // openclaw
    Spec {
        ty: AgentType::Cline,
        display_name: "Cline",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".cline"),
        legacy_skills_dirs: &[".cline/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".cline/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // cline
    Spec {
        ty: AgentType::CodeartsAgent,
        display_name: "CodeArts Agent",
        skills_dir: ".codeartsdoer/skills",
        global: GlobalDir::HomeRel(".codeartsdoer/skills"),
        detect: Home(".codeartsdoer"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // codearts-agent
    Spec {
        ty: AgentType::Codebuddy,
        display_name: "CodeBuddy",
        skills_dir: ".codebuddy/skills",
        global: GlobalDir::HomeRel(".codebuddy/skills"),
        detect: CwdOrHome(".codebuddy"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // codebuddy
    Spec {
        ty: AgentType::Codemaker,
        display_name: "Codemaker",
        skills_dir: ".codemaker/skills",
        global: GlobalDir::HomeRel(".codemaker/skills"),
        detect: Home(".codemaker"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // codemaker
    Spec {
        ty: AgentType::Codestudio,
        display_name: "Code Studio",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".codestudio"),
        legacy_skills_dirs: &[".codestudio/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".codestudio/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // codestudio
    Spec {
        ty: AgentType::Codex,
        display_name: "Codex",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Codex,
        legacy_skills_dirs: &[".codex/skills"],
        legacy_global_skills_dirs: &[GlobalDir::EnvHome {
            env: "CODEX_HOME",
            fallback: ".codex",
        }],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: Some("codex"),
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // codex
    Spec {
        ty: AgentType::CommandCode,
        display_name: "Command Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".commandcode"),
        legacy_skills_dirs: &[".commandcode/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".commandcode/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // command-code
    Spec {
        ty: AgentType::Continue,
        display_name: "Continue",
        skills_dir: ".continue/skills",
        global: GlobalDir::HomeRel(".continue/skills"),
        detect: CwdOrHome(".continue"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // continue
    Spec {
        ty: AgentType::Cortex,
        display_name: "Cortex Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".snowflake/cortex/skills"),
        detect: Home(".snowflake/cortex"),
        legacy_skills_dirs: &[".cortex/skills"],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // cortex
    Spec {
        ty: AgentType::Crush,
        display_name: "Crush",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".config/crush"),
        legacy_skills_dirs: &[".crush/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".config/crush/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // crush
    Spec {
        ty: AgentType::Cursor,
        display_name: "Cursor",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".cursor"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".cursor/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // cursor
    Spec {
        ty: AgentType::Deepagents,
        display_name: "Deep Agents",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".deepagents"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".deepagents/agent/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // deepagents
    Spec {
        ty: AgentType::Devin,
        display_name: "Devin for Terminal",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: ConfigHome("devin"),
        legacy_skills_dirs: &[".devin/skills"],
        legacy_global_skills_dirs: &[GlobalDir::ConfigHome("devin/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // devin
    Spec {
        ty: AgentType::Dexto,
        display_name: "Dexto",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".dexto"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // dexto
    Spec {
        ty: AgentType::Droid,
        display_name: "Droid",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".factory"),
        legacy_skills_dirs: &[".factory/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".factory/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // droid
    Spec {
        ty: AgentType::Eve,
        display_name: "Eve",
        skills_dir: "agent/skills",
        global: GlobalDir::None,
        detect: Eve,
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: Some(true),
        supports_flat_markdown_skill: Some(true),
        has_subagents: true,
    }, // eve
    Spec {
        ty: AgentType::Firebender,
        display_name: "Firebender",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".firebender"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".firebender/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // firebender
    Spec {
        ty: AgentType::Forgecode,
        display_name: "ForgeCode",
        skills_dir: ".forge/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".forge"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".forge/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // forgecode
    Spec {
        ty: AgentType::Fx,
        display_name: "fx",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".fx"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // fx
    Spec {
        ty: AgentType::GeminiCli,
        display_name: "Gemini CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".gemini"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".gemini/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // gemini-cli
    Spec {
        ty: AgentType::GithubCopilot,
        display_name: "GitHub Copilot",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".copilot"),
        legacy_skills_dirs: &[".github/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".copilot/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // github-copilot
    Spec {
        ty: AgentType::Goose,
        display_name: "Goose",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: ConfigHome("goose"),
        legacy_skills_dirs: &[".goose/skills"],
        legacy_global_skills_dirs: &[GlobalDir::ConfigHome("goose/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // goose
    Spec {
        ty: AgentType::Grok,
        display_name: "Grok Build",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: EnvHome {
            env: "GROK_HOME",
            fallback: ".grok",
        },
        legacy_skills_dirs: &[".grok/skills"],
        legacy_global_skills_dirs: &[GlobalDir::EnvHome {
            env: "GROK_HOME",
            fallback: ".grok",
        }],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // grok
    Spec {
        ty: AgentType::HermesAgent,
        display_name: "Hermes Agent",
        skills_dir: ".agents/skills",
        global: GlobalDir::Hermes,
        detect: Hermes,
        legacy_skills_dirs: &[".hermes/skills"],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // hermes-agent
    Spec {
        ty: AgentType::InferenceSh,
        display_name: "inference.sh",
        skills_dir: ".inferencesh/skills",
        global: GlobalDir::HomeRel(".inferencesh/skills"),
        detect: Home(".inferencesh"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // inference-sh
    Spec {
        ty: AgentType::Jazz,
        display_name: "Jazz",
        skills_dir: ".jazz/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: CwdOrHome(".jazz"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".jazz/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // jazz
    Spec {
        ty: AgentType::Junie,
        display_name: "Junie",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".junie"),
        legacy_skills_dirs: &[".junie/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".junie/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // junie
    Spec {
        ty: AgentType::Kilo,
        display_name: "Kilo Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: HomeAny(&[".kilo", ".kilocode"]),
        legacy_skills_dirs: &[".kilo/skills", ".kilocode/skills"],
        legacy_global_skills_dirs: &[
            GlobalDir::HomeRel(".kilo/skills"),
            GlobalDir::HomeRel(".kilocode/skills"),
        ],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // kilo
    Spec {
        ty: AgentType::Kimchi,
        display_name: "Kimchi",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".config/kimchi"),
        legacy_skills_dirs: &[".kimchi/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".config/kimchi/harness/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // kimchi
    Spec {
        ty: AgentType::KimiCodeCli,
        display_name: "Kimi Code CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: HomeAny(&[".kimi-code", ".kimi"]),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // kimi-code-cli
    Spec {
        ty: AgentType::KiroCli,
        display_name: "Kiro CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".kiro"),
        legacy_skills_dirs: &[".kiro/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".kiro/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // kiro-cli
    Spec {
        ty: AgentType::Kode,
        display_name: "Kode",
        skills_dir: ".kode/skills",
        global: GlobalDir::HomeRel(".kode/skills"),
        detect: Home(".kode"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // kode
    Spec {
        ty: AgentType::Lingma,
        display_name: "Lingma",
        skills_dir: ".lingma/skills",
        global: GlobalDir::HomeRel(".lingma/skills"),
        detect: Home(".lingma"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // lingma
    Spec {
        ty: AgentType::Loaf,
        display_name: "Loaf",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".loaf"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // loaf
    Spec {
        ty: AgentType::Mcpjam,
        display_name: "MCPJam",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".mcpjam"),
        legacy_skills_dirs: &[".mcpjam/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".mcpjam/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // mcpjam
    Spec {
        ty: AgentType::MinimaxCode,
        display_name: "MiniMax Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: MiniMax,
        legacy_skills_dirs: &[".minimax/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".minimax/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // minimax-code
    Spec {
        ty: AgentType::MistralVibe,
        display_name: "Mistral Vibe",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: EnvHome {
            env: "VIBE_HOME",
            fallback: ".vibe",
        },
        legacy_skills_dirs: &[".vibe/skills"],
        legacy_global_skills_dirs: &[GlobalDir::EnvHome {
            env: "VIBE_HOME",
            fallback: ".vibe",
        }],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // mistral-vibe
    Spec {
        ty: AgentType::Moxby,
        display_name: "Moxby",
        skills_dir: ".moxby/skills",
        global: GlobalDir::HomeRel(".moxby/skills"),
        detect: Home(".moxby"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // moxby
    Spec {
        ty: AgentType::Mux,
        display_name: "Mux",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".mux"),
        legacy_skills_dirs: &[".mux/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".mux/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // mux
    Spec {
        ty: AgentType::Opencode,
        display_name: "OpenCode",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: ConfigHome("opencode"),
        legacy_skills_dirs: &[".opencode/skills"],
        legacy_global_skills_dirs: &[GlobalDir::ConfigHome("opencode/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // opencode
    Spec {
        ty: AgentType::Openhands,
        display_name: "OpenHands",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".openhands"),
        legacy_skills_dirs: &[".openhands/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".openhands/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // openhands
    Spec {
        ty: AgentType::Ona,
        display_name: "Ona",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".ona/skills"),
        detect: Home(".ona"),
        legacy_skills_dirs: &[".ona/skills"],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // ona
    Spec {
        ty: AgentType::Pi,
        display_name: "Pi",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".pi/agent"),
        legacy_skills_dirs: &[".pi/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".pi/agent/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // pi
    Spec {
        ty: AgentType::PositAssistant,
        display_name: "Posit Assistant",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: HomeAny(&[".posit/assistant", ".positai"]),
        legacy_skills_dirs: &[".posit/assistant/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".posit/assistant/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // posit-assistant
    Spec {
        ty: AgentType::Qoder,
        display_name: "Qoder",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".qoder"),
        legacy_skills_dirs: &[".qoder/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".qoder/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // qoder
    Spec {
        ty: AgentType::QoderCn,
        display_name: "Qoder CN",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".qoder-cn"),
        legacy_skills_dirs: &[".qoder/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".qoder-cn/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // qoder-cn
    Spec {
        ty: AgentType::QwenCode,
        display_name: "Qwen Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Qwen,
        legacy_skills_dirs: &[".qwen/skills"],
        legacy_global_skills_dirs: &[GlobalDir::Qwen],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // qwen-code
    Spec {
        ty: AgentType::Replit,
        display_name: "Replit",
        skills_dir: ".agents/skills",
        global: GlobalDir::None,
        detect: Cwd(".replit"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[GlobalDir::ConfigHome("agents/skills")],
        show_in_universal_list: Some(false),
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: Some(true),
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // replit
    Spec {
        ty: AgentType::Reasonix,
        display_name: "Reasonix",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Reasonix,
        legacy_skills_dirs: &[".reasonix/skills"],
        legacy_global_skills_dirs: &[GlobalDir::Reasonix],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // reasonix
    Spec {
        ty: AgentType::Rovodev,
        display_name: "Rovo Dev",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: HomeAny(&[".rovo", ".rovodev"]),
        legacy_skills_dirs: &[".rovodev/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".rovodev/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // rovodev
    Spec {
        ty: AgentType::Roo,
        display_name: "Roo Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".roo"),
        legacy_skills_dirs: &[".roo/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".roo/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // roo
    Spec {
        ty: AgentType::SarvamCode,
        display_name: "Sarvam Code",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: EnvHome {
            env: "SARVAM_HOME",
            fallback: ".sarvam",
        },
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: Some("sarvam-code"),
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // sarvam-code
    Spec {
        ty: AgentType::TabnineCli,
        display_name: "Tabnine CLI",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".tabnine"),
        legacy_skills_dirs: &[".tabnine/agent/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".tabnine/agent/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // tabnine-cli
    Spec {
        ty: AgentType::Terramind,
        display_name: "Terramind",
        skills_dir: ".terramind/skills",
        global: GlobalDir::HomeRel(".terramind/skills"),
        detect: Home(".terramind"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // terramind
    Spec {
        ty: AgentType::Tinycloud,
        display_name: "Tinycloud",
        skills_dir: ".tinycloud/skills",
        global: GlobalDir::HomeRel(".tinycloud/skills"),
        detect: Home(".tinycloud"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // tinycloud
    Spec {
        ty: AgentType::Trae,
        display_name: "Trae",
        skills_dir: ".trae/skills",
        global: GlobalDir::HomeRel(".trae/skills"),
        detect: Home(".trae"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // trae
    Spec {
        ty: AgentType::TraeCn,
        display_name: "Trae CN",
        skills_dir: ".trae/skills",
        global: GlobalDir::HomeRel(".trae-cn/skills"),
        detect: Home(".trae-cn"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // trae-cn
    Spec {
        ty: AgentType::Warp,
        display_name: "Warp",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".warp"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // warp
    Spec {
        ty: AgentType::Windsurf,
        display_name: "Windsurf",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".codeium/windsurf"),
        legacy_skills_dirs: &[".windsurf/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".codeium/windsurf/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // windsurf
    Spec {
        ty: AgentType::Zed,
        display_name: "Zed",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Zed,
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // zed
    Spec {
        ty: AgentType::Zcode,
        display_name: "ZCode",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: ZCode,
        legacy_skills_dirs: &[".zcode/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".zcode/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // zcode
    Spec {
        ty: AgentType::Zencoder,
        display_name: "Zencoder",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".zencoder"),
        legacy_skills_dirs: &[".zencoder/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".zencoder/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // zencoder
    Spec {
        ty: AgentType::Zenflow,
        display_name: "Zenflow",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".zencoder"),
        legacy_skills_dirs: &[".zencoder/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".zencoder/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // zenflow
    Spec {
        ty: AgentType::Neovate,
        display_name: "Neovate",
        skills_dir: ".neovate/skills",
        global: GlobalDir::HomeRel(".neovate/skills"),
        detect: Home(".neovate"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // neovate
    Spec {
        ty: AgentType::Pochi,
        display_name: "Pochi",
        skills_dir: ".agents/skills",
        global: GlobalDir::HomeRel(".agents/skills"),
        detect: Home(".pochi"),
        legacy_skills_dirs: &[".pochi/skills"],
        legacy_global_skills_dirs: &[GlobalDir::HomeRel(".pochi/skills")],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // pochi
    Spec {
        ty: AgentType::Promptscript,
        display_name: "PromptScript",
        skills_dir: ".agents/skills",
        global: GlobalDir::None,
        detect: CwdAny(&[".promptscript", "promptscript.yaml"]),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // promptscript
    Spec {
        ty: AgentType::Adal,
        display_name: "AdaL",
        skills_dir: ".adal/skills",
        global: GlobalDir::HomeRel(".adal/skills"),
        detect: Home(".adal"),
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // adal
    Spec {
        ty: AgentType::Universal,
        display_name: "Universal",
        skills_dir: ".agents/skills",
        global: GlobalDir::ConfigHome("agents/skills"),
        detect: Never,
        legacy_skills_dirs: &[],
        legacy_global_skills_dirs: &[],
        show_in_universal_list: Some(false),
        show_in_universal_prompt: None,
        global_reads_canonical: None,
        create_project_skills_dir_by_default: None,
        use_command: None,
        exclude_from_find_skills: None,
        owns_canonical_dir: None,
        supports_flat_markdown_skill: None,
        has_subagents: false,
    }, // universal
];

fn spec(ty: AgentType) -> &'static Spec {
    // Invariant: SPECS has one entry per AgentType variant; a miss is a bug here, not user input.
    SPECS
        .iter()
        .find(|s| s.ty == ty)
        .expect("every AgentType has a spec")
}

// --- path/env helpers (called on access only) ---

fn env_nonempty(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_trimmed(name: &str) -> Option<String> {
    let v = std::env::var_os(name)?.to_string_lossy().into_owned();
    let t = v.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

pub(crate) fn default_home_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(v) = env_nonempty("USERPROFILE").or_else(|| env_nonempty("HOME")) {
        return v;
    }
    #[cfg(not(windows))]
    if let Some(v) = env_nonempty("HOME") {
        return v;
    }
    #[cfg(windows)]
    if let (Some(d), Some(p)) = (env_nonempty("HOMEDRIVE"), env_nonempty("HOMEPATH")) {
        return PathBuf::from(format!("{}{}", d.display(), p.display()));
    }
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_default()
}

fn get_config_home(home: &Path) -> PathBuf {
    // xdg-basedir, matching upstream on all platforms.
    env_trimmed("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
}

fn env_home(env_var: &str, fallback_dir: &str, home: &Path) -> PathBuf {
    env_trimmed(env_var)
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(fallback_dir))
}

fn reasonix_home(home: &Path) -> PathBuf {
    if let Some(v) = env_trimmed("REASONIX_HOME") {
        return PathBuf::from(v);
    }
    if cfg!(windows) {
        let base = env_trimmed("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        base.join("reasonix")
    } else {
        home.join(".reasonix")
    }
}

fn cwd_or_current(cwd: Option<&Path>) -> PathBuf {
    cwd.map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Join a `/`-separated relative spec path component-wise so rendered
/// global dirs use native separators on Windows.
fn join_rel(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|c| !c.is_empty())
        .fold(base.to_path_buf(), |b, c| b.join(c))
}

// --- exported present-checks ---

/// Only expand a standalone home prefix; `~other-user` stays literal.
fn expand_home_prefix(value: &str, home: &Path) -> PathBuf {
    if value == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        let mut out = home.to_path_buf();
        for seg in rest.split(['/', '\\']) {
            if !seg.is_empty() {
                out.push(seg);
            }
        }
        return out;
    }
    PathBuf::from(value)
}

/// Lexical `path.resolve`: absolutize against cwd, drop `.`, fold `..`.
pub(crate) fn resolve_path(p: &Path) -> PathBuf {
    use std::path::Component;
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::RootDir => out.push("/"),
            Component::Prefix(pr) => out.push(pr.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn get_hermes_home(home: &Path) -> PathBuf {
    if let Some(override_v) = env_trimmed("HERMES_HOME") {
        // expandvars before expanduser; undefined variables stay literal.
        let expanded = expand_env_dollar_vars(&override_v);
        #[cfg(windows)]
        let expanded = expand_env_percent_vars(&expanded);
        return expand_home_prefix(&expanded, home);
    }
    let suffix = std::env::var_os("HERMES_DATA_DIR_SUFFIX")
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    #[cfg(windows)]
    {
        let base = env_trimmed("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        return base.join(format!("hermes{suffix}"));
    }
    #[cfg(not(windows))]
    home.join(format!(".hermes{suffix}"))
}

fn expand_env_dollar_vars(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(end) = (i + 2..chars.len()).find(|&j| chars[j] == '}') {
                    let name: String = chars[i + 2..end].iter().collect();
                    match std::env::var_os(&name) {
                        Some(v) => out.push_str(&v.to_string_lossy()),
                        None => out.extend(&chars[i..=end]),
                    }
                    i = end + 1;
                    continue;
                }
            } else if chars[i + 1].is_ascii_alphanumeric() || chars[i + 1] == '_' {
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let name: String = chars[i + 1..j].iter().collect();
                match std::env::var_os(&name) {
                    Some(v) => out.push_str(&v.to_string_lossy()),
                    None => out.extend(&chars[i..j]),
                }
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(windows)]
fn expand_env_percent_vars(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end) = (i + 1..chars.len()).find(|&j| chars[j] == '%') {
                let name: String = chars[i + 1..end].iter().collect();
                match std::env::var_os(&name) {
                    Some(v) => out.push_str(&v.to_string_lossy()),
                    None => out.extend(&chars[i..=end]),
                }
                i = end + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn get_qwen_home(home: &Path) -> PathBuf {
    // Qwen resolves QWEN_HOME against cwd, without trimming or expansion.
    match std::env::var_os("QWEN_HOME") {
        Some(v) if !v.is_empty() => resolve_path(&expand_home_prefix(&v.to_string_lossy(), home)),
        _ => home.join(".qwen"),
    }
}

pub fn get_openclaw_global_skills_dir(home_dir: Option<&Path>) -> PathBuf {
    let mut home = home_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_home_dir);
    if let Some(v) = env_trimmed("OPENCLAW_HOME") {
        if v != "undefined" && v != "null" {
            home = resolve_path(&expand_home_prefix(&v, &home));
        }
    }
    if let Some(state) = env_trimmed("OPENCLAW_STATE_DIR") {
        return resolve_path(&expand_home_prefix(&state, &home)).join("skills");
    }
    // Legacy discovery only when no explicit state directory was selected.
    for dir in [".openclaw", ".clawdbot", ".moltbot"] {
        if home.join(dir).exists() {
            return home.join(dir).join("skills");
        }
    }
    home.join(".openclaw/skills")
}

fn is_zcode_installed_at(home: &Path) -> bool {
    // upstream also checks the macOS bundle at /Applications; the home-relative
    // ~/Applications form is kept for the Rust tests' temp-home arrangement.
    home.join(".zcode").exists()
        || Path::new("/Applications/ZCode.app").exists()
        || home.join("Applications/ZCode.app").exists()
}

pub fn is_zcode_installed(home_dir: Option<&Path>) -> bool {
    let home = home_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_home_dir);
    is_zcode_installed_at(&home)
}

pub fn is_kimchi_installed(home_dir: Option<&Path>) -> bool {
    let home = home_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_home_dir);
    home.join(".config/kimchi").exists()
}

fn is_minimax_installed_at(home: &Path) -> bool {
    home.join(".minimax").exists()
        || Path::new("/Applications/MiniMax Code.app").exists()
        || home.join("Applications/MiniMax Code.app").exists()
}

pub fn is_minimax_code_installed(home_dir: Option<&Path>) -> bool {
    let home = home_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_home_dir);
    is_minimax_installed_at(&home)
}

pub fn is_posit_assistant_installed(home_dir: Option<&Path>) -> bool {
    let home = home_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_home_dir);
    // ~/.positai is the pre-rename config dir, kept for older installs.
    home.join(".posit/assistant").exists() || home.join(".positai").exists()
}

fn is_astrbot_project_installed_at(cwd: &Path) -> bool {
    // Project-local markers only — not ASTRBOT_ROOT, ~/.astrbot, or bare data/.
    cwd.join("astrbot").exists() || cwd.join("data/plugins").exists()
}

pub fn is_astrbot_project_installed(cwd: Option<&Path>) -> bool {
    is_astrbot_project_installed_at(&cwd_or_current(cwd))
}

fn is_astrbot_installed_at(cwd: &Path, home: &Path) -> bool {
    if env_trimmed("ASTRBOT_ROOT").is_some() {
        return true;
    }
    home.join(".astrbot").exists() || is_astrbot_project_installed_at(cwd)
}

pub fn is_astrbot_installed(cwd: Option<&Path>) -> bool {
    is_astrbot_installed_at(&cwd_or_current(cwd), &default_home_dir())
}

/// Whether symlink installs keep the canonical copy in the agent's own directory.
pub fn owns_canonical_dir(agent_type: AgentType) -> bool {
    get_agent(agent_type)
        .and_then(|a| a.owns_canonical_dir)
        .unwrap_or(false)
}

/// A bare `agent/` directory is not enough: the project must depend on `eve`.
pub fn is_eve_project_installed(cwd: Option<&Path>) -> bool {
    let cwd = cwd_or_current(cwd);
    cwd.join("agent").exists() && package_json_has_eve(&cwd.join("package.json"))
}

// --- Eve subagents ---

pub fn get_eve_subagents(cwd: Option<&Path>) -> Vec<String> {
    let dir = cwd_or_current(cwd).join(EVE_SUBAGENTS_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Local copy of the ASCII branch of upstream `sanitizeName` (skills::sanitize is
/// another batch's module): lowercase, non-[a-z0-9._] runs to `-`, trim
/// leading/trailing `.`/`-`. Non-ASCII names keep alphanumeric runs.
fn sanitize_subagent_name(name: &str) -> String {
    let normalized = name.to_lowercase();
    let mut out = String::new();
    let mut in_sep = false;
    for c in normalized.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c.is_alphanumeric() {
            out.push(c);
            in_sep = false;
        } else if !in_sep {
            out.push('-');
            in_sep = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == '-');
    let truncated: String = trimmed.chars().take(255).collect();
    let truncated = truncated.trim_end_matches('-');
    if truncated.is_empty() {
        "unnamed-skill".to_string()
    } else {
        truncated.to_string()
    }
}

pub fn get_eve_subagent_skills_dir(subagent: &str, cwd: Option<&Path>) -> PathBuf {
    cwd_or_current(cwd)
        .join(EVE_SUBAGENTS_DIR)
        .join(sanitize_subagent_name(subagent))
        .join("skills")
}

// --- detection ---

fn package_json_has_eve(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let truthy = |v: &serde_json::Value| match v {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        serde_json::Value::String(s) => !s.is_empty(),
        _ => true,
    };
    ["dependencies", "devDependencies"].iter().any(|key| {
        json.get(*key)
            .and_then(|m| m.get("eve"))
            .map(truthy)
            .unwrap_or(false)
    })
}

fn run_detect(detect: &Detect, cwd: &Path, home: &Path, config_home: &Path) -> bool {
    match detect {
        Detect::Never => false,
        Detect::Home(rel) => home.join(rel).exists(),
        Detect::HomeAny(rels) => rels.iter().any(|r| home.join(r).exists()),
        Detect::ConfigHome(rel) => config_home.join(rel).exists(),
        Detect::CwdOrHome(rel) => cwd.join(rel).exists() || home.join(rel).exists(),
        Detect::Cwd(rel) => cwd.join(rel).exists(),
        Detect::CwdAny(rels) => rels.iter().any(|r| cwd.join(r).exists()),
        Detect::EnvHome { env, fallback } => env_home(env, fallback, home).exists(),
        Detect::Codex => {
            env_home("CODEX_HOME", ".codex", home).exists() || Path::new("/etc/codex").exists()
        }
        Detect::AstrBot => is_astrbot_installed_at(cwd, home),
        Detect::Eve => is_eve_project_installed(Some(cwd)),
        Detect::Zed => {
            config_home.join("zed").exists()
                || env_trimmed("APPDATA")
                    .map(|v| Path::new(&v).join("Zed").exists())
                    .unwrap_or(false)
                || env_trimmed("FLATPAK_XDG_CONFIG_HOME")
                    .map(|v| Path::new(&v).join("zed").exists())
                    .unwrap_or(false)
        }
        Detect::MiniMax => is_minimax_installed_at(home),
        Detect::ZCode => is_zcode_installed_at(home),
        Detect::Reasonix => reasonix_home(home).exists(),
        Detect::OpenClaw => get_openclaw_global_skills_dir(Some(home))
            .parent()
            .map(|p| p.exists())
            .unwrap_or(false),
        Detect::Hermes => get_hermes_home(home).exists(),
        Detect::Qwen => get_qwen_home(home).exists(),
    }
}

pub fn detect_installed_agents(cwd: Option<&Path>) -> Result<Vec<AgentType>> {
    let cwd = cwd_or_current(cwd);
    let home = default_home_dir();
    let config_home = get_config_home(&home);
    Ok(SPECS
        .iter()
        .filter(|s| run_detect(&s.detect, &cwd, &home, &config_home))
        .map(|s| s.ty)
        .collect())
}

// --- registry ---

fn resolve_global_dir(global: &GlobalDir, home: &Path, config_home: &Path) -> Option<String> {
    match *global {
        GlobalDir::None => None,
        GlobalDir::HomeRel(rel) => Some(lossy(&join_rel(home, rel))),
        GlobalDir::ConfigHome(rel) => Some(lossy(&join_rel(config_home, rel))),
        GlobalDir::EnvHome { env, fallback } => {
            Some(lossy(&env_home(env, fallback, home).join("skills")))
        }
        GlobalDir::OpenClaw => Some(lossy(&get_openclaw_global_skills_dir(Some(home)))),
        GlobalDir::Reasonix => Some(lossy(&reasonix_home(home).join("skills"))),
        GlobalDir::Hermes => Some(lossy(&get_hermes_home(home).join("skills"))),
        GlobalDir::Qwen => Some(lossy(&get_qwen_home(home).join("skills"))),
    }
}

fn resolve_global(s: &Spec, home: &Path, config_home: &Path) -> Option<String> {
    resolve_global_dir(&s.global, home, config_home)
}

pub fn is_valid_agent_id(id: &str) -> bool {
    SPECS.iter().any(|s| s.ty.as_str() == id)
}

pub fn get_agent_ids() -> Vec<AgentType> {
    SPECS.iter().map(|s| s.ty).collect()
}

pub fn get_agent(ty: AgentType) -> Option<AgentConfig> {
    let s = spec(ty);
    let home = default_home_dir();
    let config_home = get_config_home(&home);
    Some(AgentConfig {
        name: ty.as_str().to_string(),
        display_name: s.display_name.to_string(),
        skills_dir: s.skills_dir.to_string(),
        global_skills_dir: resolve_global(s, &home, &config_home),
        show_in_universal_list: s.show_in_universal_list,
        show_in_universal_prompt: s.show_in_universal_prompt,
        global_reads_canonical: s.global_reads_canonical,
        create_project_skills_dir_by_default: s.create_project_skills_dir_by_default,
        use_command: s.use_command.map(|u| u.to_string()),
        exclude_from_find_skills: s.exclude_from_find_skills,
        owns_canonical_dir: s.owns_canonical_dir,
        supports_flat_markdown_skill: s.supports_flat_markdown_skill,
    })
}

pub fn agents() -> Vec<AgentConfig> {
    get_agent_ids().into_iter().filter_map(get_agent).collect()
}

pub(crate) fn agent_display_name(agent: AgentType) -> String {
    get_agent(agent)
        .map(|c| c.display_name)
        .unwrap_or_else(|| agent.as_str().to_string())
}

pub fn get_universal_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| s.skills_dir == ".agents/skills" && s.show_in_universal_list != Some(false))
        .map(|s| s.ty)
        .collect()
}

pub fn get_visible_universal_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| {
            s.skills_dir == ".agents/skills"
                && s.show_in_universal_list != Some(false)
                && s.show_in_universal_prompt != Some(false)
        })
        .map(|s| s.ty)
        .collect()
}

pub fn get_non_universal_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| s.skills_dir != ".agents/skills")
        .map(|s| s.ty)
        .collect()
}

pub fn is_universal_agent(ty: AgentType) -> bool {
    spec(ty).skills_dir == ".agents/skills"
}

pub fn reads_canonical_globally(ty: AgentType) -> bool {
    let s = spec(ty);
    if matches!(s.global, GlobalDir::None) || s.global_reads_canonical == Some(false) {
        return false;
    }
    s.skills_dir == ".agents/skills" || matches!(s.global, GlobalDir::HomeRel(".agents/skills"))
}

/// Resolve unique legacy skill directories eligible for migration (excludes the
/// canonical dir and any still-active agent dir), sorted.
pub fn get_migratable_legacy_skills_dirs(is_global: bool, cwd: Option<&Path>) -> Vec<PathBuf> {
    use std::collections::HashSet;
    let mut active: HashSet<PathBuf> = HashSet::new();
    let mut legacy: HashSet<PathBuf> = HashSet::new();
    if is_global {
        let home = default_home_dir();
        let config_home = get_config_home(&home);
        active.insert(resolve_path(&home.join(".agents/skills")));
        for s in SPECS {
            if !reads_canonical_globally(s.ty) {
                if let Some(dir) = resolve_global(s, &home, &config_home) {
                    active.insert(resolve_path(Path::new(&dir)));
                }
            }
            for entry in s.legacy_global_skills_dirs {
                if let Some(dir) = resolve_global_dir(entry, &home, &config_home) {
                    legacy.insert(resolve_path(Path::new(&dir)));
                }
            }
        }
    } else {
        let cwd = cwd_or_current(cwd);
        active.insert(resolve_path(&cwd.join(".agents/skills")));
        for s in SPECS {
            active.insert(resolve_path(&cwd.join(s.skills_dir)));
            for entry in s.legacy_skills_dirs {
                if *entry == "skills" {
                    continue;
                }
                legacy.insert(resolve_path(&cwd.join(entry)));
            }
        }
    }
    let mut out: Vec<PathBuf> = legacy.into_iter().filter(|d| !active.contains(d)).collect();
    out.sort_by_key(|p| p.to_string_lossy().into_owned());
    out
}

pub fn supports_global_install(ty: AgentType) -> bool {
    !matches!(spec(ty).global, GlobalDir::None)
}

pub fn get_agent_skills_dir_map(
    is_global: bool,
    cwd: Option<&Path>,
) -> std::collections::HashMap<AgentType, String> {
    let mut dirs = HashMap::new();
    if is_global {
        let home = default_home_dir();
        let config_home = get_config_home(&home);
        for s in SPECS {
            if let Some(dir) = resolve_global(s, &home, &config_home) {
                dirs.insert(s.ty, dir);
            }
        }
    } else {
        let cwd = cwd_or_current(cwd);
        for s in SPECS {
            dirs.insert(s.ty, lossy(&join_rel(&cwd, s.skills_dir)));
        }
    }
    dirs
}

pub fn get_subagent_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| s.has_subagents)
        .map(|s| s.ty)
        .collect()
}

pub fn get_own_canonical_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| s.owns_canonical_dir == Some(true))
        .map(|s| s.ty)
        .collect()
}

pub fn get_use_supported_agents() -> Vec<AgentType> {
    SPECS
        .iter()
        .filter(|s| s.use_command.is_some())
        .map(|s| s.ty)
        .collect()
}

pub fn get_all_subagent_skills_dirs(cwd: Option<&Path>) -> Vec<(AgentType, PathBuf)> {
    let mut dirs = Vec::new();
    for s in SPECS.iter().filter(|s| s.has_subagents) {
        for name in get_eve_subagents(cwd) {
            dirs.push((s.ty, get_eve_subagent_skills_dir(&name, cwd)));
        }
    }
    dirs
}
