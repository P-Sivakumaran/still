//! Which image protocol a named terminal can actually show.

/// Kitty graphics, iTerm2 inline images, Sixel, or unicode half-blocks.
///
/// `tmux`, Alacritty, Apple Terminal, and GNOME Terminal stay on half-blocks:
/// tmux drops graphics unless passthrough is configured, and it will not
/// animate. Unknown names do the same.
pub fn image_protocol(terminal: &str) -> &'static str {
    match normalize(terminal).as_str() {
        "kitty" | "ghostty" => "kitty",
        "wezterm" | "iterm2" | "iterm" | "rio" => "iterm2",
        "foot" | "contour" | "konsole" | "mlterm" | "windows-terminal"
        | "windowsterminal" | "windows terminal" => "sixel",
        _ => "halfblocks",
    }
}

pub fn detect_terminal() -> String {
    if let Ok(program) = std::env::var("TERM_PROGRAM") {
        let program = program.trim();
        if !program.is_empty() {
            return program.to_string();
        }
    }
    if let Ok(term) = std::env::var("TERM") {
        let term = term.to_ascii_lowercase();
        if term.contains("ghostty") {
            return "ghostty".to_string();
        }
        if term.contains("kitty") {
            return "kitty".to_string();
        }
    }
    "halfblocks".to_string()
}

fn normalize(terminal: &str) -> String {
    terminal.trim().to_ascii_lowercase().replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::image_protocol;

    #[test]
    fn known_terminals_map_to_the_protocol_they_implement() {
        assert_eq!(image_protocol("ghostty"), "kitty");
        assert_eq!(image_protocol("Kitty"), "kitty");
        assert_eq!(image_protocol("wezterm"), "iterm2");
        assert_eq!(image_protocol("iTerm2"), "iterm2");
        assert_eq!(image_protocol("foot"), "sixel");
        assert_eq!(image_protocol("Windows Terminal"), "sixel");
        assert_eq!(image_protocol("Alacritty"), "halfblocks");
        assert_eq!(image_protocol("Apple_Terminal"), "halfblocks");
        assert_eq!(image_protocol("tmux"), "halfblocks");
        assert_eq!(image_protocol("gnome-terminal"), "halfblocks");
        assert_eq!(image_protocol(""), "halfblocks");
    }
}
