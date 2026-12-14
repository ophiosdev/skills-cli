pub const RESET: &str = "\u{1b}[0m";
pub const BOLD: &str = "\u{1b}[1m";
pub const DIM: &str = "\u{1b}[2m";
pub const TEXT: &str = "";
pub const CYAN: &str = "\u{1b}[36m";
pub const YELLOW: &str = "\u{1b}[33m";
pub const GRAYS: &[&str] = &[];
pub const CLEAR_LINE: &str = "";

#[derive(Debug, Clone, Copy, Default)]
pub struct Pc;
impl Pc {
    pub fn red(&self, s: &str) -> String {
        s.to_string()
    }
    pub fn green(&self, s: &str) -> String {
        s.to_string()
    }
    pub fn yellow(&self, s: &str) -> String {
        s.to_string()
    }
    pub fn cyan(&self, s: &str) -> String {
        s.to_string()
    }
    pub fn dim(&self, s: &str) -> String {
        s.to_string()
    }
    pub fn bold(&self, s: &str) -> String {
        s.to_string()
    }
}
pub const PC: Pc = Pc;
pub fn color_enabled() -> bool {
    todo!("port: ui::color::color_enabled")
}
