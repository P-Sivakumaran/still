//! Web links in messages: finding them, and opening them in the browser.

use anyhow::{bail, Result};

/// Each web link in `text`, in order, once. A bare `www.` gets `https://` in front.
pub fn find(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')) {
        let start = ["https://", "http://", "www."].iter().filter_map(|mark| word.to_ascii_lowercase().find(mark)).min();
        let Some(link) = start.map(|at| trim(&word[at..])) else { continue };
        let link = if link.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("www.")) { format!("https://{link}") } else { link.to_string() };
        if host(&link).is_some_and(|host| host.contains('.')) && link.len() <= 2048 && !found.contains(&link) {
            found.push(link);
        }
    }
    found
}

/// Punctuation that ends a sentence is not part of the link. A closing bracket is, when it has its pair.
pub fn trim(mut link: &str) -> &str {
    loop {
        let Some(last) = link.chars().last() else { return link };
        let paired = |open: char| link.matches(open).count() >= link.matches(last).count();
        let keep = match last {
            ')' => paired('('),
            ']' => paired('['),
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '}' => false,
            _ => true,
        };
        if keep {
            return link;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
}

/// The site, as the status line names it: `youtube.com`, not the whole address.
pub fn host(link: &str) -> Option<&str> {
    let rest = link.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split(':').next()?;
    (!host.is_empty() && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))).then(|| host.trim_start_matches("www."))
}

/// Opens a web link in the browser. Nothing but http and https is opened, so a message cannot start a program.
pub fn open(link: &str) -> Result<()> {
    let lower = link.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) || host(link).is_none() || link.chars().any(char::is_control) {
        bail!("still only opens web links");
    }
    if cfg!(test) {
        return Ok(());
    }
    if !std::process::Command::new("/usr/bin/open").arg("--").arg(link).status()?.success() {
        bail!("the browser did not open");
    }
    Ok(())
}

/// Which link a piece of a line belongs to. A long link is wrapped over lines, so a piece
/// counts when it starts a link, or begins a line and is the rest of one.
pub fn under<'a>(links: &'a [String], piece: &str, starts_line: bool) -> Option<&'a String> {
    let bare = |link: &'a String| link.strip_prefix("https://").filter(|rest| rest.starts_with("www.")).unwrap_or(link);
    links.iter().find(|link| {
        let forms = [link.as_str(), bare(link)];
        let piece_bare = trim(piece);
        let starts = forms.iter().any(|form| piece.starts_with(form) || piece_bare.len() >= 8 && form.starts_with(piece_bare));
        let rest = starts_line && piece_bare.len() >= 3 && link.contains(piece_bare);
        starts || rest
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_without_the_sentence_around_them() {
        let text = "watch https://www.youtube.com/watch?v=dQw4w9WgXcQ. and (see https://en.wikipedia.org/wiki/Rust_(language)), \
            or www.example.com/a, but not https://localhost or ftp://x.org. again https://youtu.be/abc?t=1";
        assert_eq!(
            find(text),
            [
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                "https://en.wikipedia.org/wiki/Rust_(language)",
                "https://www.example.com/a",
                "https://youtu.be/abc?t=1"
            ]
        );
        assert_eq!(host("https://www.youtube.com/watch?v=1"), Some("youtube.com"));
        assert_eq!(host("https://user@evil.example:8/x"), Some("evil.example"));
        assert!(find("no links here. e.g. this").is_empty());
    }

    #[test]
    fn only_web_links_open() {
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "-a Calculator", "https://", "https://a b", "https://x.org/\n-a"] {
            assert!(open(bad).is_err(), "{bad}");
        }
        assert!(open("https://www.youtube.com/watch?v=1").is_ok());
    }

    #[test]
    fn a_wrapped_link_is_found_from_each_piece() {
        let links = vec!["https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string()];
        assert!(under(&links, "https://www.youtube.c", false).is_some());
        assert!(under(&links, "om/watch?v=dQw4w9WgXcQ.", true).is_some());
        assert!(under(&links, "watch", false).is_none(), "the same word elsewhere in the message");
        assert!(under(&links, "www.youtube.com/watch?v=dQw4w9WgXcQ", false).is_some());
    }
}
