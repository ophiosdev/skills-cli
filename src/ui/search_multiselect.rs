use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchItem {
    pub value: String,
    pub label: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchEntry {
    pub item: SearchItem,
    pub left: String,
    pub right: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockedSection {
    pub title: String,
    pub items: Vec<SearchItem>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchMultiselectOptions {
    pub message: String,
    pub initial_values: Vec<String>,
    pub locked: Option<LockedSection>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectAllState {
    pub all_selected: bool,
    pub some_selected: bool,
}

pub const CANCEL_SYMBOL: &str = "";
pub fn approx_string_width(_plain: &str) -> usize {
    todo!("port: ui::search_multiselect::approx_string_width")
}
pub fn visual_rows_for_line(_line: &str, _columns: usize) -> usize {
    todo!("port: ui::search_multiselect::visual_rows_for_line")
}
pub fn count_visual_rows_for_lines(_lines: &[String], _columns: Option<usize>) -> usize {
    todo!("port: ui::search_multiselect::count_visual_rows_for_lines")
}
pub fn format_detail_lines(_detail: Option<&str>, _width: usize, _max_lines: usize) -> Vec<String> {
    todo!("port: ui::search_multiselect::format_detail_lines")
}
pub fn build_search_entries(_items: &[SearchItem]) -> Vec<SearchEntry> {
    todo!("port: ui::search_multiselect::build_search_entries")
}
pub fn filter_search_items(_items: &[SearchItem], _query: &str) -> Vec<SearchItem> {
    todo!("port: ui::search_multiselect::filter_search_items")
}
pub fn toggle_search_entry(_entries: &mut [SearchEntry], _index: usize) {
    todo!("port: ui::search_multiselect::toggle_search_entry")
}
pub fn get_select_all_state(_items: &[SearchItem], _selected: &HashSet<String>) -> SelectAllState {
    todo!("port: ui::search_multiselect::get_select_all_state")
}
pub fn toggle_all_items(_items: &[SearchItem], _selected: &HashSet<String>) -> HashSet<String> {
    todo!("port: ui::search_multiselect::toggle_all_items")
}
pub fn search_multiselect(_options: &SearchMultiselectOptions) -> Option<Vec<String>> {
    todo!("port: ui::search_multiselect::search_multiselect")
}
