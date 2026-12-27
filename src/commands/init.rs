use crate::commands::args::{verify_cli_args, ParseCliArgsOptions};
use crate::diagnostics::Result;
use crate::ui::color::PC;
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

/// `Path.relative(cwd, file)` with `/` separators.
fn display_relative(cwd: &Path, file: &Path) -> String {
    use std::path::Component;
    let base: Vec<Component<'_>> = cwd.components().collect();
    let target: Vec<Component<'_>> = file.components().collect();
    let mut common = 0;
    while common < base.len() && common < target.len() && base[common] == target[common] {
        common += 1;
    }
    let mut parts: Vec<String> = vec!["..".to_string(); base.len() - common];
    for c in &target[common..] {
        parts.push(match c {
            Component::Normal(s) => s.to_string_lossy().into_owned(),
            Component::ParentDir => "..".to_string(),
            Component::CurDir => ".".to_string(),
            Component::RootDir => "/".to_string(),
            Component::Prefix(p) => p.as_os_str().to_string_lossy().into_owned(),
        });
    }
    let joined = parts.join("/");
    if joined.is_empty() {
        "SKILL.md".to_string()
    } else {
        joined
    }
}

pub fn run_init(args: &[String]) -> Result<i32> {
    let parsed = parse_init_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let name_arg = parsed.name.filter(|n| !n.is_empty());
    let has_name = name_arg.is_some();
    let skill_dir = match &name_arg {
        Some(name) => cwd.join(name),
        None => cwd.clone(),
    };
    let skill_name = basename(&skill_dir);
    let skill_file = skill_dir.join("SKILL.md");
    let display_path = display_relative(&cwd, &skill_file);

    if skill_file.exists() {
        println!("Skill already exists at {}", PC.dim(&display_path));
        return Ok(0);
    }

    if has_name {
        std::fs::create_dir_all(&skill_dir)
            .map_err(|e| crate::diagnostics::Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    }

    let skill_content = format!(
        "---\nname: {}\ndescription: A brief description of what this skill does\n---\n\n# {}\n\nInstructions for the agent to follow when this skill is activated.\n\n## When to use\n\nDescribe when this skill should be used.\n\n## Instructions\n\n1. First step\n2. Second step\n3. Additional steps as needed\n",
        yaml_scalar(&skill_name),
        skill_name
    );

    std::fs::write(&skill_file, skill_content)
        .map_err(|e| crate::diagnostics::Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;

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
        display_path
    );
    Ok(0)
}
