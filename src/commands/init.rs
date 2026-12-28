use crate::diagnostics::{Diagnostic, Result};
use crate::ui::color::PC;
use crate::utils::args::{verify_cli_args, ParseCliArgsOptions};
use crate::utils::paths::resolve_path;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InitOptions {
    pub name: Option<String>,
}
pub fn parse_init_options(args: &[String]) -> Result<InitOptions> {
    let parsed = verify_cli_args(args, &[], &ParseCliArgsOptions::default())?;
    Ok(InitOptions {
        name: parsed.positionals.into_iter().next(),
    })
}

/// Upstream `path.basename` (platform-native separators).
fn basename(cwd: &Path) -> String {
    cwd.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `stringifyYaml(name).trimEnd()` for a plain string scalar.
fn yaml_scalar(value: &str) -> String {
    match serde_yaml::to_string(&serde_json::json!(value)) {
        Ok(y) => y.trim_end().to_string(),
        Err(_) => value.to_string(),
    }
}

pub fn run_init(args: &[String]) -> Result<i32> {
    let parsed = parse_init_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let name_arg = parsed.name.filter(|n| !n.is_empty());
    let has_name = name_arg.is_some();
    let skill_dir = resolve_path(&cwd, Path::new(name_arg.as_deref().unwrap_or("")));
    let skill_name = basename(&skill_dir);
    if skill_name.is_empty() {
        return Err(Diagnostic::new(
            "SKILLS_INVALID_OPTION_VALUE",
            "name must be a directory path with a skill name",
        ));
    }
    let skill_file = skill_dir.join("SKILL.md");
    let (display_path, example_url_path) = match skill_file.strip_prefix(&cwd) {
        Ok(relative) => {
            let shown = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            (shown.clone(), shown)
        }
        Err(_) => (
            skill_file.to_string_lossy().into_owned(),
            format!("{skill_name}/SKILL.md"),
        ),
    };

    if skill_file.exists() {
        println!("Skill already exists at {}", PC.dim(&display_path));
        return Ok(0);
    }

    if has_name {
        std::fs::create_dir_all(&skill_dir)
            .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    }

    let skill_content = format!(
        "---\nname: {}\ndescription: A brief description of what this skill does\n---\n\n# {}\n\nInstructions for the agent to follow when this skill is activated.\n\n## When to use\n\nDescribe when this skill should be used.\n\n## Instructions\n\n1. First step\n2. Second step\n3. Additional steps as needed\n",
        yaml_scalar(&skill_name),
        skill_name
    );

    std::fs::write(&skill_file, skill_content)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;

    let indent = "  ";
    println!(
        "Initialized skill: {}\n\nCreated:\n{}{}\n\nNext steps:\n{}1. Edit {} to define your skill instructions\n{}2. Update the name and description in the frontmatter\n\nPublishing:\n{}GitHub:  Push to a repo, then skills add <owner>/<repo>\n{}URL:     Host the file, then skills add https://example.com/{}\n\nBrowse existing skills for inspiration at https://skills.sh/\n",
        PC.dim(&skill_name),
        indent,
        display_path,
        indent,
        display_path,
        indent,
        indent,
        indent,
        example_url_path
    );
    Ok(0)
}
