use crate::diagnostics::{Diagnostic, Result};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub const DEFAULT_MAX_INDEX_BYTES: u64 = 1048576;
pub const MAX_WELLKNOWN_INDEX_BYTES: u64 = 67108864;
pub const WELLKNOWN_MAX_INDEX_EXPECTED: &str = "";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteSkill {
    pub name: String,
    pub description: String,
    pub content: String,
    pub install_name: String,
    pub source_url: String,
    pub metadata: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProviderMatch {
    pub matches: bool,
    pub source_identifier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownSkillEntry {
    pub source: Option<serde_json::Value>,
    pub name: String,
    pub description: String,
    pub url: Option<String>,
    pub digest: Option<String>,
    pub ty: Option<String>,
}

pub type WellKnownIndex = Vec<WellKnownSkillEntry>;
pub type WellKnownIndexV1 = Vec<WellKnownSkillEntry>;
pub type WellKnownIndexV2 = Vec<WellKnownSkillEntry>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownFileContent {
    pub content: String,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NormalizedWellKnownEntry {
    pub name: String,
    pub description: String,
    pub source_url: String,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownSkill {
    pub files: HashMap<String, WellKnownFileContent>,
    pub executables: HashSet<String>,
    pub index_entry: WellKnownSkillEntry,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoveredWellKnownSkill {
    pub file_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchAllSkillsOptions {
    pub include_internal: bool,
    pub max_index_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HostProvider;

#[derive(Debug)]
pub struct WellKnownProvider;

pub const WELL_KNOWN_PROVIDER: WellKnownProvider = WellKnownProvider;
pub fn parse_well_known_max_index_bytes(_value: &Value) -> u64 {
    todo!("port: sources::wellknown::parse_well_known_max_index_bytes")
}
pub fn set_well_known_max_index_bytes(_bytes: Option<u64>) {
    todo!("port: sources::wellknown::set_well_known_max_index_bytes")
}
pub fn get_well_known_max_index_bytes() -> u64 {
    todo!("port: sources::wellknown::get_well_known_max_index_bytes")
}
pub fn well_known_entry_source_url(_entry: &NormalizedWellKnownEntry) -> String {
    todo!("port: sources::wellknown::well_known_entry_source_url")
}
pub fn compute_well_known_skill_digest(_skill: &WellKnownSkill) -> String {
    todo!("port: sources::wellknown::compute_well_known_skill_digest")
}

impl WellKnownProvider {
    pub fn fetch_all_skills(
        &self,
        _base_url: &str,
        _options: &FetchAllSkillsOptions,
    ) -> Result<Vec<RemoteSkill>> {
        todo!("port: sources::wellknown::WellKnownProvider::fetch_all_skills")
    }
    pub fn discover_skills(&self, _base_url: &str) -> Result<Vec<DiscoveredWellKnownSkill>> {
        todo!("port: sources::wellknown::WellKnownProvider::discover_skills")
    }
}

impl WellKnownProvider {
    pub fn matches(&self, _url: &str) -> ProviderMatch {
        todo!("port: sources::wellknown::WellKnownProvider::matches")
    }
    pub fn source_identifier(&self, _url: &str) -> Option<String> {
        todo!("port: sources::wellknown::WellKnownProvider::source_identifier")
    }
    pub fn to_raw_url(&self, _base_url: &str, _path: &str) -> String {
        todo!("port: sources::wellknown::WellKnownProvider::to_raw_url")
    }
    pub fn fetch_skill(
        &self,
        _base_url: &str,
        _entry: &NormalizedWellKnownEntry,
    ) -> Result<RemoteSkill> {
        todo!("port: sources::wellknown::WellKnownProvider::fetch_skill")
    }
    pub fn fetch_skill_by_entry(
        &self,
        _base_url: &str,
        _entry: &WellKnownSkillEntry,
    ) -> Result<WellKnownSkill> {
        todo!("port: sources::wellknown::WellKnownProvider::fetch_skill_by_entry")
    }
    pub fn fetch_index(&self, _base_url: &str) -> Result<Vec<NormalizedWellKnownEntry>> {
        todo!("port: sources::wellknown::WellKnownProvider::fetch_index")
    }
    pub fn extract_tar_gz(&self, _bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
        todo!("port: sources::wellknown::WellKnownProvider::extract_tar_gz")
    }
}
