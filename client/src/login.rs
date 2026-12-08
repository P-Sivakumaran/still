//! Takes an Instagram or Facebook login out of a request copied from the browser.

use crate::files;
use crate::whatsapp::Net;
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// What to know before linking Messenger.
pub const ENCRYPTED: [&str; 3] = [
    "This Mac becomes a new device on your account. Contacts may be told.",
    "Encrypted chats start empty. Older messages stay on your phone.",
    "What you send from here may be missing from Messenger's backup.",
];

pub fn steps(net: Net) -> [String; 7] {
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
        _ => (["sessionid", "csrftoken", "ds_user_id"], &["mid", "ig_did", "datr"]),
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
    let cookies = cookies(text)?;
    let value = |name: &str| {
        let value = cookies.split(';').find_map(|cookie| cookie.trim().strip_prefix(name)?.strip_prefix('='))?;
        let plain = |b: u8| b.is_ascii_graphic() && !b"\"\\^&".contains(&b);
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
}
