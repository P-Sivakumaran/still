//! Takes an Instagram or Facebook login out of a request copied from the browser.

use crate::files;
use crate::whatsapp::Net;
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// What to know before linking Messenger.
pub const ENCRYPTED: [&str; 3] = [
    concat!("This ", word!(computer), " becomes a new device on your account. Contacts may be told."),
    "Encrypted chats start empty. Older messages stay on your phone.",
    "What you send from here may be missing from Messenger's backup.",
];

pub fn steps(net: Net) -> [String; 7] {
    if !matches!(net, Net::Instagram | Net::Messenger) {
        return ["This network links with a code on your phone.", "", "", "", "", "", ""].map(str::to_string);
    }
    let site = if net == Net::Messenger { "facebook.com" } else { "instagram.com" };
    [
        &format!("1  Open a private browser window and log in to {site}."),
        "2  Open the developer tools, then the Network tab.",
        "3  Go to your messages there.",
        "4  Right-click the first line of the list. Copy, Copy as cURL.",
        "5  Come back here and press enter.",
        "",
        "Then close that window. Do not log out in it.",
    ]
    .map(str::to_string)
}

/// The cookies a login needs, and those that are kept if they are there.
fn wanted(net: Net) -> ([&'static str; 3], &'static [&'static str]) {
    match net {
        Net::Messenger => (["xs", "c_user", "datr"], &["sb", "fr"]),
        Net::Instagram => (["sessionid", "csrftoken", "ds_user_id"], &["mid", "ig_did", "datr"]),
        // A code, not cookies. An empty name never matches a copied login.
        Net::WhatsApp | Net::Signal | Net::SimpleX => (["", "", ""], &[]),
    }
}

/// Reads the copied request, keeps only the login, and empties the clipboard.
pub fn from_clipboard(net: Net) -> Result<Value> {
    let Some(login) = find(net, &files::pasted()?) else {
        let name = if net == Net::Messenger { "Facebook" } else { net.name() };
        bail!("The clipboard has no {name} login. Try step 4 again");
    };
    files::copy("")?;
    Ok(login)
}

/// The cookies in a copied request. The address and the other headers can hold the same names.
fn cookies(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let start = ["-b '", "-b $'", "'cookie: ", "$'cookie: "].iter().find_map(|mark| lower.find(mark).map(|at| at + mark.len()))?;
    text[start..].split('\'').next()
}

fn find(net: Net, text: &str) -> Option<Value> {
    let all: Vec<_> = cookies(text)?.split(';').filter_map(|cookie| cookie.trim().split_once('=')).collect();
    pick(net, &all)
}

/// Only the cookies a login needs, or none if one is missing.
pub fn pick<T: AsRef<str>>(net: Net, all: &[(T, T)]) -> Option<Value> {
    let value = |name: &str| {
        let value = all.iter().find(|(named, _)| named.as_ref() == name)?.1.as_ref();
        let plain = |b: u8| b.is_ascii_graphic() && !b"\"\\^&;".contains(&b);
        (!value.is_empty() && value.len() < 512 && value.bytes().all(plain)).then(|| value.to_string())
    };
    let (needed, useful) = wanted(net);
    let mut login = json!({});
    for name in needed {
        login[name] = json!(value(name)?);
    }
    for name in useful {
        if let Some(value) = value(name) {
            login[*name] = json!(value);
        }
    }
    Some(login)
}

/// The browser name the bridge sends Facebook, if it looks like one. The sign-in window uses it,
/// so the login and the bridge look like one browser.
pub fn agent(name: &str) -> Option<String> {
    (name.starts_with("Mozilla/5.0 (") && name.len() <= 300 && name.bytes().all(|b| (b' '..=b'~').contains(&b))).then(|| name.to_string())
}

/// The line the sign-in window prints. It is checked again here.
pub fn from_window(net: Net, line: &str) -> Option<Value> {
    let login: Value = serde_json::from_str(line).ok()?;
    let all: Vec<_> = login.as_object()?.iter().filter_map(|(name, value)| Some((name.as_str(), value.as_str()?))).collect();
    pick(net, &all)
}

/// Whether a host is the site or a part of it. `notinstagram.com` is not.
pub fn belongs(site: &str, host: &str) -> bool {
    host == site || host.strip_suffix(site).is_some_and(|rest| rest.ends_with('.'))
}

/// Whether the page is the network's own and no longer asks for a password, a code, or a check.
pub fn past_questions(site: &str, host: &str, path: &str) -> bool {
    let asks = ["login", "challenge", "checkpoint", "two_factor", "two_step", "auth_platform", "recover", "consent", "suspended"];
    // Instagram's page for saving the login comes after its questions.
    belongs(site, host) && (path.starts_with("/accounts/onetap") || !asks.iter().any(|word| path.contains(word)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_is_found_in_a_copied_request_and_nothing_else_is_kept() {
        let curl = "curl 'https://www.instagram.com/direct/inbox/?xmid=no' \\\n  -H 'accept: text/html' \\\n  -b 'datr=D1; ig_did=ABC-1; mid=M1; csrftoken=T1; \
            ds_user_id=42; sessionid=42%3Aabc%3A7; rur=\"CLN\\05442\"; other=SECRET' \\\n  -H 'user-agent: x'";
        let login = find(Net::Instagram, curl).unwrap();
        assert_eq!(login, json!({"sessionid": "42%3Aabc%3A7", "csrftoken": "T1", "ds_user_id": "42", "mid": "M1", "ig_did": "ABC-1", "datr": "D1"}));
        for bad in ["-b 'csrftoken=T1; ds_user_id=42'", "", "-b 'sessionid=; csrftoken=a; ds_user_id=1'", "sessionid=a; csrftoken=a; ds_user_id=1"] {
            assert!(find(Net::Instagram, bad).is_none(), "{bad}");
        }
        let curl = "curl 'https://www.facebook.com/messages/?xs=no&c_user=1' -H 'Cookie: sb=S; datr=D; c_user=42; xs=7%3Aab%3A2; presence=P'";
        assert_eq!(find(Net::Messenger, curl).unwrap(), json!({"xs": "7%3Aab%3A2", "c_user": "42", "datr": "D", "sb": "S"}));
        assert!(find(Net::Instagram, curl).is_none(), "a Facebook login is not an Instagram one");
    }

    #[test]
    fn only_a_plain_browser_name_reaches_the_window() {
        let chrome = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36";
        assert_eq!(agent(chrome).as_deref(), Some(chrome));
        for bad in ["", "curl/8", "Mozilla/5.0 (X)\nCookie: x", &format!("Mozilla/5.0 ({})", "a".repeat(300)), "Mozilla/5.0 (é)"] {
            assert!(agent(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_window_is_done_only_past_the_questions_and_on_the_real_site() {
        for (host, path) in [("www.instagram.com", "/"), ("www.instagram.com", "/accounts/onetap/"), ("instagram.com", "/direct/inbox/")] {
            assert!(past_questions("instagram.com", host, path), "{host}{path}");
        }
        for (host, path) in [
            ("www.instagram.com", "/accounts/login/two_factor"),
            ("www.instagram.com", "/challenge/1/"),
            ("www.instagram.com", "/auth_platform/codeentry/"),
            ("notinstagram.com", "/"),
            ("instagram.com.example", "/"),
            ("www.facebook.com", "/"),
        ] {
            assert!(!past_questions("instagram.com", host, path), "{host}{path}");
        }
        assert!(!past_questions("facebook.com", "www.facebook.com", "/two_step_verification/authentication/"));
        let line = r#"{"xs":"7%3Aab","c_user":"42","datr":"D","other":"SECRET"}"#;
        assert_eq!(from_window(Net::Messenger, line).unwrap(), json!({"xs": "7%3Aab", "c_user": "42", "datr": "D"}));
        assert!(from_window(Net::Instagram, line).is_none() && from_window(Net::Messenger, "").is_none());
    }
}
