use std::path::PathBuf;
pub const SKILLS_SH_CONFIG_FILE: &str = "skills.sh.json";
pub fn get_skills_sh_pack_path(_hostname: &str, _pathname: &str) -> Option<String> {
    todo!("port: sources::skills_sh::get_skills_sh_pack_path")
}
pub fn parse_skills_sh_paths(_content: &str) -> Vec<String> {
    todo!("port: sources::skills_sh::parse_skills_sh_paths")
}
pub fn get_skills_sh_search_dirs(_base_path: &std::path::Path) -> Vec<PathBuf> {
    todo!("port: sources::skills_sh::get_skills_sh_search_dirs")
}
pub fn collect_skills_sh_files(_dir: &std::path::Path) -> Vec<PathBuf> {
    todo!("port: sources::skills_sh::collect_skills_sh_files")
}
pub fn compute_skills_sh_tree_hash(_files: &[(String, String)]) -> String {
    todo!("port: sources::skills_sh::compute_skills_sh_tree_hash")
}
