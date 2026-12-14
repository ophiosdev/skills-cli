use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct NotionPack {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version_id: String,
    #[serde(
        rename = "skillCount",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub skill_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotionDownloadRoot {
    pub url: String,
    pub root_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreparedNotionSkillSource {
    pub root_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub downloads: Vec<NotionDownloadRoot>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreparedNotionPackSource {
    pub pack_count: usize,
    pub skill_count: usize,
    pub downloads: Vec<NotionDownloadRoot>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotionPackSelectorOptions {
    pub yes: bool,
    pub list: bool,
    pub skill: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NtnApiOptions {
    pub timeout_ms: Option<u64>,
}
pub fn run_ntn_api(_args: &[String]) -> Result<Vec<serde_json::Value>> {
    todo!("port: commands::notion_test::run_ntn_api")
}
pub fn fetch_notion_packs(_options: &NtnApiOptions) -> Result<Vec<NotionPack>> {
    todo!("port: commands::notion_test::fetch_notion_packs")
}
pub fn fetch_notion_pack_directory(
    _pack: &NotionPack,
    _options: &NtnApiOptions,
) -> Result<Vec<String>> {
    todo!("port: commands::notion_test::fetch_notion_pack_directory")
}
pub fn fetch_notion_workspace_name(_options: &NtnApiOptions) -> Result<Option<String>> {
    todo!("port: commands::notion_test::fetch_notion_workspace_name")
}
pub fn is_notion_source(_source: &str) -> bool {
    todo!("port: commands::notion_test::is_notion_source")
}
pub fn notion_pack_url(_pack_id: &str) -> String {
    todo!("port: commands::notion_test::notion_pack_url")
}
pub fn notion_page_url(_page_id: &str) -> String {
    todo!("port: commands::notion_test::notion_page_url")
}
pub fn is_notion_pack_url(_url: &str) -> bool {
    todo!("port: commands::notion_test::is_notion_pack_url")
}
pub fn parse_notion_skill_url(_source: &str) -> Option<serde_json::Value> {
    todo!("port: commands::notion_test::parse_notion_skill_url")
}
pub fn download_notion_url(_url: &str) -> Result<PathBuf> {
    todo!("port: commands::notion_test::download_notion_url")
}
pub fn fetch_notion_skill_directory(_page_id: &str) -> Result<PreparedNotionSkillSource> {
    todo!("port: commands::notion_test::fetch_notion_skill_directory")
}
pub fn prepare_notion_skill_source(_page_id: &str) -> Result<PreparedNotionSkillSource> {
    todo!("port: commands::notion_test::prepare_notion_skill_source")
}
pub fn prepare_notion_pack_source() -> Result<PreparedNotionPackSource> {
    todo!("port: commands::notion_test::prepare_notion_pack_source")
}
