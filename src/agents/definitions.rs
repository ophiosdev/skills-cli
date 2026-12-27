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
        global: GlobalDir::ConfigHome("agents/skills"),
        detect: ConfigHome("amp"),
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
        global: GlobalDir::HomeRel(".gemini/config/skills"),
        detect: Home(".gemini/antigravity-cli"),
        show_in_universal_list: None,
        show_in_universal_prompt: Some(false),
        global_reads_canonical: Some(false),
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
        skills_dir: ".autohand/skills",
        global: GlobalDir::EnvHome {
            env: "AUTOHAND_HOME",
            fallback: ".autohand",
        },
        detect: EnvHome {
            env: "AUTOHAND_HOME",
            fallback: ".autohand",
        },
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".augment/skills",
        global: GlobalDir::HomeRel(".augment/skills"),
        detect: Home(".augment"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: "skills",
        global: GlobalDir::OpenClaw,
        detect: OpenClaw,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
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
        skills_dir: ".codestudio/skills",
        global: GlobalDir::HomeRel(".codestudio/skills"),
        detect: Home(".codestudio"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".commandcode/skills",
        global: GlobalDir::HomeRel(".commandcode/skills"),
        detect: Home(".commandcode"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".cortex/skills",
        global: GlobalDir::HomeRel(".snowflake/cortex/skills"),
        detect: Home(".snowflake/cortex"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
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
        skills_dir: ".crush/skills",
        global: GlobalDir::HomeRel(".config/crush/skills"),
        detect: Home(".config/crush"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        global: GlobalDir::HomeRel(".cursor/skills"),
        detect: Home(".cursor"),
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
        global: GlobalDir::HomeRel(".deepagents/agent/skills"),
        detect: Home(".deepagents"),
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
        skills_dir: ".devin/skills",
        global: GlobalDir::ConfigHome("devin/skills"),
        detect: ConfigHome("devin"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        global: GlobalDir::HomeRel(".factory/skills"),
        detect: Home(".factory"),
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
        global: GlobalDir::HomeRel(".firebender/skills"),
        detect: Home(".firebender"),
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
        global: GlobalDir::HomeRel(".forge/skills"),
        detect: Home(".forge"),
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
        global: GlobalDir::HomeRel(".gemini/skills"),
        detect: Home(".gemini"),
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
        global: GlobalDir::HomeRel(".copilot/skills"),
        detect: Home(".copilot"),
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
        global: GlobalDir::ConfigHome("goose/skills"),
        detect: ConfigHome("goose"),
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
        skills_dir: ".grok/skills",
        global: GlobalDir::EnvHome {
            env: "GROK_HOME",
            fallback: ".grok",
        },
        detect: EnvHome {
            env: "GROK_HOME",
            fallback: ".grok",
        },
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".hermes/skills",
        global: GlobalDir::Hermes,
        detect: Hermes,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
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
        global: GlobalDir::HomeRel(".jazz/skills"),
        detect: CwdOrHome(".jazz"),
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
        skills_dir: ".junie/skills",
        global: GlobalDir::HomeRel(".junie/skills"),
        detect: Home(".junie"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        global: GlobalDir::HomeRel(".kilo/skills"),
        detect: HomeAny(&[".kilo", ".kilocode"]),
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
        skills_dir: ".kimchi/skills",
        global: GlobalDir::HomeRel(".config/kimchi/harness/skills"),
        detect: Home(".config/kimchi"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".kiro/skills",
        global: GlobalDir::HomeRel(".kiro/skills"),
        detect: Home(".kiro"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".mcpjam/skills",
        global: GlobalDir::HomeRel(".mcpjam/skills"),
        detect: Home(".mcpjam"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".minimax/skills",
        global: GlobalDir::HomeRel(".minimax/skills"),
        detect: MiniMax,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".vibe/skills",
        global: GlobalDir::EnvHome {
            env: "VIBE_HOME",
            fallback: ".vibe",
        },
        detect: EnvHome {
            env: "VIBE_HOME",
            fallback: ".vibe",
        },
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".mux/skills",
        global: GlobalDir::HomeRel(".mux/skills"),
        detect: Home(".mux"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        global: GlobalDir::ConfigHome("opencode/skills"),
        detect: ConfigHome("opencode"),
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
        skills_dir: ".openhands/skills",
        global: GlobalDir::HomeRel(".openhands/skills"),
        detect: Home(".openhands"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".ona/skills",
        global: GlobalDir::HomeRel(".ona/skills"),
        detect: Home(".ona"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
        global_reads_canonical: None,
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
        skills_dir: ".posit/assistant/skills",
        global: GlobalDir::HomeRel(".posit/assistant/skills"),
        detect: HomeAny(&[".posit/assistant", ".positai"]),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".qoder/skills",
        global: GlobalDir::HomeRel(".qoder/skills"),
        detect: Home(".qoder"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".qoder/skills",
        global: GlobalDir::HomeRel(".qoder-cn/skills"),
        detect: Home(".qoder-cn"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".qwen/skills",
        global: GlobalDir::HomeRel(".qwen/skills"),
        detect: Qwen,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        global: GlobalDir::ConfigHome("agents/skills"),
        detect: Cwd(".replit"),
        show_in_universal_list: Some(false),
        show_in_universal_prompt: None,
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
        skills_dir: ".reasonix/skills",
        global: GlobalDir::Reasonix,
        detect: Reasonix,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".rovodev/skills",
        global: GlobalDir::HomeRel(".rovodev/skills"),
        detect: HomeAny(&[".rovo", ".rovodev"]),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".roo/skills",
        global: GlobalDir::HomeRel(".roo/skills"),
        detect: Home(".roo"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".tabnine/agent/skills",
        global: GlobalDir::HomeRel(".tabnine/agent/skills"),
        detect: Home(".tabnine"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".windsurf/skills",
        global: GlobalDir::HomeRel(".codeium/windsurf/skills"),
        detect: Home(".codeium/windsurf"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".zcode/skills",
        global: GlobalDir::HomeRel(".zcode/skills"),
        detect: ZCode,
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".zencoder/skills",
        global: GlobalDir::HomeRel(".zencoder/skills"),
        detect: Home(".zencoder"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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
        skills_dir: ".pochi/skills",
        global: GlobalDir::HomeRel(".pochi/skills"),
        detect: Home(".pochi"),
        show_in_universal_list: None,
        show_in_universal_prompt: None,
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

fn default_home_dir() -> PathBuf {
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
fn resolve_path(p: &Path) -> PathBuf {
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
        Detect::Eve => {
            cwd.join("agent").exists() && package_json_has_eve(&cwd.join("package.json"))
        }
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

fn resolve_global(s: &Spec, home: &Path, config_home: &Path) -> Option<String> {
    match s.global {
        GlobalDir::None => None,
        GlobalDir::HomeRel(rel) => Some(lossy(&home.join(rel))),
        GlobalDir::ConfigHome(rel) => Some(lossy(&config_home.join(rel))),
        GlobalDir::EnvHome { env, fallback } => {
            Some(lossy(&env_home(env, fallback, home).join("skills")))
        }
        GlobalDir::OpenClaw => Some(lossy(&get_openclaw_global_skills_dir(Some(home)))),
        GlobalDir::Reasonix => Some(lossy(&reasonix_home(home).join("skills"))),
        GlobalDir::Hermes => Some(lossy(&get_hermes_home(home).join("skills"))),
    }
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
    is_universal_agent(ty) && spec(ty).global_reads_canonical != Some(false)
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
            dirs.insert(s.ty, lossy(&cwd.join(s.skills_dir)));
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
