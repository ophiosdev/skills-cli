use crate::diagnostics::{Diagnostic, Result};
use crate::skills::sanitize::sanitize_metadata;
use crate::utils::http;
use std::collections::{HashMap, HashSet};

const DEFAULT_SEARCH_API_BASE: &str = "https://skills.sh";
const MIN_EXACT_RESULTS: usize = 10;
const MAX_FALLBACK_TERMS: usize = 6;
const MAX_MERGED_RESULTS: usize = 25;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchSkill {
    pub name: String,
    pub slug: String,
    pub source: String,
    pub installs: u64,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RankedSearchResult {
    pub skills: Vec<SearchSkill>,
    pub exact_count: usize,
}

pub fn get_search_api_base() -> String {
    let raw = std::env::var("SKILLS_API_URL").unwrap_or_default();
    let base = sanitize_metadata(&raw);
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_SEARCH_API_BASE.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn normalize_search_owner(value: &str) -> Option<String> {
    let owner = value.trim().to_lowercase();
    let mut chars = owner.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let len = owner.chars().count();
    let rest_ok = owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if first_ok && rest_ok && (1..=39).contains(&len) {
        Some(owner)
    } else {
        None
    }
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn installs_of(skill: &serde_json::Value) -> u64 {
    let Some(value) = skill.get("installs") else {
        return 0;
    };
    if let Some(n) = value.as_u64() {
        return n;
    }
    if let Some(n) = value.as_i64() {
        return if n > 0 { n as u64 } else { 0 };
    }
    value
        .as_f64()
        .filter(|n| *n > 0.0)
        .map(|n| n as u64)
        .unwrap_or(0)
}

pub fn fetch_search_matches(query: &str, owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    let mut url = format!(
        "{}/api/search?q={}",
        get_search_api_base(),
        form_encode(query)
    );
    if let Some(owner) = owner.filter(|owner| !owner.is_empty()) {
        url.push_str(&format!("&owner={}", form_encode(owner)));
    }
    let response = http::get(&url).map_err(|error| {
        Diagnostic::new(
            "SKILLS_SEARCH_FAILED",
            format!("Could not search for skills: {}", error.message),
        )
    })?;
    if !(200..300).contains(&response.status) {
        return Err(Diagnostic::new(
            "SKILLS_SEARCH_FAILED",
            format!("Could not search for skills: HTTP {}", response.status),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&response.body).map_err(|error| {
        Diagnostic::new(
            "SKILLS_SEARCH_FAILED",
            format!("Could not search for skills: {error}"),
        )
    })?;
    let field = |skill: &serde_json::Value, key: &str| {
        sanitize_metadata(
            skill
                .get(key)
                .and_then(|value| value.as_str())
                .unwrap_or(""),
        )
    };
    Ok(value
        .get("skills")
        .and_then(|skills| skills.as_array())
        .map(|skills| {
            skills
                .iter()
                .map(|skill| {
                    let slug = field(skill, "id");
                    let source = field(skill, "source");
                    let source = if source.is_empty() {
                        // Derive the repository from the slug when source is absent.
                        match slug.rfind('/') {
                            Some(idx) => slug[..idx].to_string(),
                            None => String::new(),
                        }
                    } else {
                        source
                    };
                    SearchSkill {
                        name: field(skill, "name"),
                        slug,
                        source,
                        installs: installs_of(skill),
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

pub(crate) fn search_ranked_with<F>(query: &str, fetch: F) -> Result<RankedSearchResult>
where
    F: Fn(&str) -> Result<Vec<SearchSkill>>,
{
    let exact = fetch(query)?;
    let mut terms: Vec<&str> = Vec::new();
    let mut seen_terms: HashSet<&str> = HashSet::new();
    for term in query.split_whitespace() {
        if seen_terms.insert(term) {
            terms.push(term);
        }
    }
    if exact.len() >= MIN_EXACT_RESULTS || terms.len() < 2 || terms.len() > MAX_FALLBACK_TERMS {
        let exact_count = exact.len();
        return Ok(RankedSearchResult {
            skills: exact,
            exact_count,
        });
    }

    let seen_slugs: HashSet<&str> = exact.iter().map(|skill| skill.slug.as_str()).collect();
    struct Candidate {
        skill: SearchSkill,
        hits: usize,
        best_rank: usize,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut index_by_slug: HashMap<String, usize> = HashMap::new();
    for dropped in 0..terms.len() {
        let subquery = terms
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != dropped)
            .map(|(_, term)| *term)
            .collect::<Vec<_>>()
            .join(" ");
        let list = fetch(&subquery).unwrap_or_default();
        for (rank, skill) in list.into_iter().enumerate() {
            if seen_slugs.contains(skill.slug.as_str()) {
                continue;
            }
            if let Some(&index) = index_by_slug.get(&skill.slug) {
                let candidate = &mut candidates[index];
                candidate.hits += 1;
                candidate.best_rank = candidate.best_rank.min(rank);
            } else {
                index_by_slug.insert(skill.slug.clone(), candidates.len());
                candidates.push(Candidate {
                    skill,
                    hits: 1,
                    best_rank: rank,
                });
            }
        }
    }

    candidates.sort_by(|a, b| {
        b.hits
            .cmp(&a.hits)
            .then_with(|| a.best_rank.cmp(&b.best_rank))
            .then_with(|| b.skill.installs.cmp(&a.skill.installs))
    });
    let limit = MAX_MERGED_RESULTS.saturating_sub(exact.len());
    let exact_count = exact.len();
    let mut skills = exact;
    skills.extend(
        candidates
            .into_iter()
            .take(limit)
            .map(|candidate| candidate.skill),
    );
    Ok(RankedSearchResult {
        skills,
        exact_count,
    })
}

pub fn search_ranked_skills(query: &str) -> Result<RankedSearchResult> {
    search_ranked_with(query, |term| fetch_search_matches(term, None))
}
