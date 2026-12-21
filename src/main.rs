fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = skills::cli::run(&args);
    // Belt-and-braces: every prompt guard already dropped by unwind here,
    // but a missed restore must never strand the shell in raw mode.
    skills::ui::prompts::restore_terminal();
    std::process::exit(code);
}
