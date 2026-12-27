//! Shared types mirroring `src/types`.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AgentType {
    AiderDesk,
    Amp,
    Antigravity,
    AntigravityCli,
    Astrbot,
    AutohandCode,
    Augment,
    Bob,
    ClaudeCode,
    Openclaw,
    Cline,
    CodeartsAgent,
    Codebuddy,
    Codemaker,
    Codestudio,
    Codex,
    CommandCode,
    Continue,
    Cortex,
    Crush,
    Cursor,
    Deepagents,
    Devin,
    Dexto,
    Droid,
    Eve,
    Firebender,
    Forgecode,
    Fx,
    GeminiCli,
    GithubCopilot,
    Goose,
    Grok,
    HermesAgent,
    InferenceSh,
    Jazz,
    Junie,
    Kilo,
    Kimchi,
    KimiCodeCli,
    KiroCli,
    Kode,
    Lingma,
    Loaf,
    Mcpjam,
    MinimaxCode,
    MistralVibe,
    Moxby,
    Mux,
    Neovate,
    Opencode,
    Openhands,
    Ona,
    Pi,
    PositAssistant,
    Qoder,
    QoderCn,
    QwenCode,
    Replit,
    Reasonix,
    Roo,
    Rovodev,
    SarvamCode,
    TabnineCli,
    Terramind,
    Tinycloud,
    Trae,
    TraeCn,
    Warp,
    Windsurf,
    Zed,
    Zcode,
    Zencoder,
    Zenflow,
    Pochi,
    Promptscript,
    Adal,
    #[default]
    Universal,
}

impl AgentType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AiderDesk => "aider-desk",
            Self::Amp => "amp",
            Self::Antigravity => "antigravity",
            Self::AntigravityCli => "antigravity-cli",
            Self::Astrbot => "astrbot",
            Self::AutohandCode => "autohand-code",
            Self::Augment => "augment",
            Self::Bob => "bob",
            Self::ClaudeCode => "claude-code",
            Self::Openclaw => "openclaw",
            Self::Cline => "cline",
            Self::CodeartsAgent => "codearts-agent",
            Self::Codebuddy => "codebuddy",
            Self::Codemaker => "codemaker",
            Self::Codestudio => "codestudio",
            Self::Codex => "codex",
            Self::CommandCode => "command-code",
            Self::Continue => "continue",
            Self::Cortex => "cortex",
            Self::Crush => "crush",
            Self::Cursor => "cursor",
            Self::Deepagents => "deepagents",
            Self::Devin => "devin",
            Self::Dexto => "dexto",
            Self::Droid => "droid",
            Self::Eve => "eve",
            Self::Firebender => "firebender",
            Self::Forgecode => "forgecode",
            Self::Fx => "fx",
            Self::GeminiCli => "gemini-cli",
            Self::GithubCopilot => "github-copilot",
            Self::Goose => "goose",
            Self::Grok => "grok",
            Self::HermesAgent => "hermes-agent",
            Self::InferenceSh => "inference-sh",
            Self::Jazz => "jazz",
            Self::Junie => "junie",
            Self::Kilo => "kilo",
            Self::Kimchi => "kimchi",
            Self::KimiCodeCli => "kimi-code-cli",
            Self::KiroCli => "kiro-cli",
            Self::Kode => "kode",
            Self::Lingma => "lingma",
            Self::Loaf => "loaf",
            Self::Mcpjam => "mcpjam",
            Self::MinimaxCode => "minimax-code",
            Self::MistralVibe => "mistral-vibe",
            Self::Moxby => "moxby",
            Self::Mux => "mux",
            Self::Neovate => "neovate",
            Self::Opencode => "opencode",
            Self::Openhands => "openhands",
            Self::Ona => "ona",
            Self::Pi => "pi",
            Self::PositAssistant => "posit-assistant",
            Self::Qoder => "qoder",
            Self::QoderCn => "qoder-cn",
            Self::QwenCode => "qwen-code",
            Self::Replit => "replit",
            Self::Reasonix => "reasonix",
            Self::Roo => "roo",
            Self::Rovodev => "rovodev",
            Self::SarvamCode => "sarvam-code",
            Self::TabnineCli => "tabnine-cli",
            Self::Terramind => "terramind",
            Self::Tinycloud => "tinycloud",
            Self::Trae => "trae",
            Self::TraeCn => "trae-cn",
            Self::Warp => "warp",
            Self::Windsurf => "windsurf",
            Self::Zed => "zed",
            Self::Zcode => "zcode",
            Self::Zencoder => "zencoder",
            Self::Zenflow => "zenflow",
            Self::Pochi => "pochi",
            Self::Promptscript => "promptscript",
            Self::Adal => "adal",
            Self::Universal => "universal",
        }
    }
    pub fn from_str_id(id: &str) -> Option<Self> {
        match id {
            "aider-desk" => Some(Self::AiderDesk),
            "amp" => Some(Self::Amp),
            "antigravity" => Some(Self::Antigravity),
            "antigravity-cli" => Some(Self::AntigravityCli),
            "astrbot" => Some(Self::Astrbot),
            "autohand-code" => Some(Self::AutohandCode),
            "augment" => Some(Self::Augment),
            "bob" => Some(Self::Bob),
            "claude-code" => Some(Self::ClaudeCode),
            "openclaw" => Some(Self::Openclaw),
            "cline" => Some(Self::Cline),
            "codearts-agent" => Some(Self::CodeartsAgent),
            "codebuddy" => Some(Self::Codebuddy),
            "codemaker" => Some(Self::Codemaker),
            "codestudio" => Some(Self::Codestudio),
            "codex" => Some(Self::Codex),
            "command-code" => Some(Self::CommandCode),
            "continue" => Some(Self::Continue),
            "cortex" => Some(Self::Cortex),
            "crush" => Some(Self::Crush),
            "cursor" => Some(Self::Cursor),
            "deepagents" => Some(Self::Deepagents),
            "devin" => Some(Self::Devin),
            "dexto" => Some(Self::Dexto),
            "droid" => Some(Self::Droid),
            "eve" => Some(Self::Eve),
            "firebender" => Some(Self::Firebender),
            "forgecode" => Some(Self::Forgecode),
            "fx" => Some(Self::Fx),
            "gemini-cli" => Some(Self::GeminiCli),
            "github-copilot" => Some(Self::GithubCopilot),
            "goose" => Some(Self::Goose),
            "grok" => Some(Self::Grok),
            "hermes-agent" => Some(Self::HermesAgent),
            "inference-sh" => Some(Self::InferenceSh),
            "jazz" => Some(Self::Jazz),
            "junie" => Some(Self::Junie),
            "kilo" => Some(Self::Kilo),
            "kimchi" => Some(Self::Kimchi),
            "kimi-code-cli" => Some(Self::KimiCodeCli),
            "kiro-cli" => Some(Self::KiroCli),
            "kode" => Some(Self::Kode),
            "lingma" => Some(Self::Lingma),
            "loaf" => Some(Self::Loaf),
            "mcpjam" => Some(Self::Mcpjam),
            "minimax-code" => Some(Self::MinimaxCode),
            "mistral-vibe" => Some(Self::MistralVibe),
            "moxby" => Some(Self::Moxby),
            "mux" => Some(Self::Mux),
            "neovate" => Some(Self::Neovate),
            "opencode" => Some(Self::Opencode),
            "openhands" => Some(Self::Openhands),
            "ona" => Some(Self::Ona),
            "pi" => Some(Self::Pi),
            "posit-assistant" => Some(Self::PositAssistant),
            "qoder" => Some(Self::Qoder),
            "qoder-cn" => Some(Self::QoderCn),
            "qwen-code" => Some(Self::QwenCode),
            "replit" => Some(Self::Replit),
            "reasonix" => Some(Self::Reasonix),
            "roo" => Some(Self::Roo),
            "rovodev" => Some(Self::Rovodev),
            "sarvam-code" => Some(Self::SarvamCode),
            "tabnine-cli" => Some(Self::TabnineCli),
            "terramind" => Some(Self::Terramind),
            "tinycloud" => Some(Self::Tinycloud),
            "trae" => Some(Self::Trae),
            "trae-cn" => Some(Self::TraeCn),
            "warp" => Some(Self::Warp),
            "windsurf" => Some(Self::Windsurf),
            "zed" => Some(Self::Zed),
            "zcode" => Some(Self::Zcode),
            "zencoder" => Some(Self::Zencoder),
            "zenflow" => Some(Self::Zenflow),
            "pochi" => Some(Self::Pochi),
            "promptscript" => Some(Self::Promptscript),
            "adal" => Some(Self::Adal),
            "universal" => Some(Self::Universal),
            _ => None,
        }
    }
    /// Independent constructor used by tests after `todo!()` stubs are replaced.
    pub const ALL: &'static [Self] = &[
        Self::AiderDesk,
        Self::Amp,
        Self::Antigravity,
        Self::AntigravityCli,
        Self::Astrbot,
        Self::AutohandCode,
        Self::Augment,
        Self::Bob,
        Self::ClaudeCode,
        Self::Openclaw,
        Self::Cline,
        Self::CodeartsAgent,
        Self::Codebuddy,
        Self::Codemaker,
        Self::Codestudio,
        Self::Codex,
        Self::CommandCode,
        Self::Continue,
        Self::Cortex,
        Self::Crush,
        Self::Cursor,
        Self::Deepagents,
        Self::Devin,
        Self::Dexto,
        Self::Droid,
        Self::Eve,
        Self::Firebender,
        Self::Forgecode,
        Self::Fx,
        Self::GeminiCli,
        Self::GithubCopilot,
        Self::Goose,
        Self::Grok,
        Self::HermesAgent,
        Self::InferenceSh,
        Self::Jazz,
        Self::Junie,
        Self::Kilo,
        Self::Kimchi,
        Self::KimiCodeCli,
        Self::KiroCli,
        Self::Kode,
        Self::Lingma,
        Self::Loaf,
        Self::Mcpjam,
        Self::MinimaxCode,
        Self::MistralVibe,
        Self::Moxby,
        Self::Mux,
        Self::Neovate,
        Self::Opencode,
        Self::Openhands,
        Self::Ona,
        Self::Pi,
        Self::PositAssistant,
        Self::Qoder,
        Self::QoderCn,
        Self::QwenCode,
        Self::Replit,
        Self::Reasonix,
        Self::Roo,
        Self::Rovodev,
        Self::SarvamCode,
        Self::TabnineCli,
        Self::Terramind,
        Self::Tinycloud,
        Self::Trae,
        Self::TraeCn,
        Self::Warp,
        Self::Windsurf,
        Self::Zed,
        Self::Zcode,
        Self::Zencoder,
        Self::Zenflow,
        Self::Pochi,
        Self::Promptscript,
        Self::Adal,
        Self::Universal,
    ];
}

pub const UNIVERSAL_AGENT_ID: &str = "universal";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub raw_content: Option<String>,
    pub plugin_name: Option<String>,
    /// Names of the plugins listing this skill, in manifest order (first mirrors `plugin_name`).
    pub plugin_names: Vec<String>,
    pub metadata: Option<Map<String, Value>>,
    pub renamed_from: Option<String>,
    pub skill_md_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Github,
    Gitlab,
    Git,
    Local,
    #[serde(rename = "well-known")]
    WellKnown,
    Download,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSource {
    pub kind: SourceKind,
    pub url: String,
    pub subpath: Option<String>,
    pub local_path: Option<String>,
    pub r#ref: Option<String>,
    pub skill_filter: Option<String>,
}

impl Default for ParsedSource {
    fn default() -> Self {
        Self {
            kind: SourceKind::Github,
            url: String::new(),
            subpath: None,
            local_path: None,
            r#ref: None,
            skill_filter: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMode {
    #[default]
    Symlink,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    Project,
    Global,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillsConfig {
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub struct AgentsCfg {
    pub include: Option<Vec<String>>,
    pub exclude: Vec<String>,
    pub default: Vec<String>,
}

pub fn agents_cfg(config: &SkillsConfig) -> AgentsCfg {
    let get_list = |key: &str| -> Vec<String> {
        config
            .extra
            .get("agents")
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let include_raw = config
        .extra
        .get("agents")
        .and_then(|v| v.get("include"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        });
    AgentsCfg {
        include: include_raw,
        exclude: get_list("exclude"),
        default: get_list("default"),
    }
}

pub fn agent_allowed(id: &AgentType, cfg: &AgentsCfg) -> bool {
    let id_str = id.as_str();
    if let Some(include) = &cfg.include {
        if !include.iter().any(|a| a == id_str) {
            return false;
        }
    }
    !cfg.exclude.iter().any(|a| a == id_str)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentConfig {
    pub name: String,
    pub display_name: String,
    pub skills_dir: String,
    pub global_skills_dir: Option<String>,
    pub show_in_universal_list: Option<bool>,
    pub show_in_universal_prompt: Option<bool>,
    pub global_reads_canonical: Option<bool>,
    pub create_project_skills_dir_by_default: Option<bool>,
    pub use_command: Option<String>,
    pub exclude_from_find_skills: Option<bool>,
    pub owns_canonical_dir: Option<bool>,
    pub supports_flat_markdown_skill: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct Spinner;
impl Spinner {
    pub fn start(&mut self, _msg: Option<&str>) {}
    pub fn stop(&mut self, _msg: Option<&str>) {}
    pub fn message(&mut self, _msg: &str) {}
    pub fn clear(&mut self) {}
}

pub type StringMap = HashMap<String, String>;
pub type ValueMap = Map<String, Value>;
pub type StringSet = HashSet<String>;
