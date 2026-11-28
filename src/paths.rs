use anyhow::{Result, bail};
use std::path::PathBuf;

pub fn stux_home() -> Result<PathBuf> {
    if let Some(h) = std::env::var_os("STUX_HOME").filter(|h| !h.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    match std::env::var_os("HOME") {
        Some(h) => Ok(PathBuf::from(h).join(".stux")),
        None => bail!("neither STUX_HOME nor HOME is set"),
    }
}

pub fn expand_tilde(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => PathBuf::from(h).join(rest),
        _ => PathBuf::from(p),
    }
}

/// Lowercase, `[a-z0-9-]` only, no leading/trailing/double dashes.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// `base`, or `base-2`, `base-3`, ... — the first candidate for which `taken` is false.
pub fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken(c))
        .expect("infinite iterator")
}

const ADJECTIVES: &[&str] = &[
    "amber", "brisk", "calm", "deft", "eager", "fuzzy", "gentle", "hardy", "ivory", "jolly",
    "keen", "lucid", "mellow", "nimble", "olive", "plucky", "quiet", "rapid", "sunny", "tidy",
];
const NOUNS: &[&str] = &[
    "otter", "falcon", "maple", "comet", "harbor", "lynx", "pebble", "cedar", "badger", "willow",
    "ember", "heron", "quartz", "fjord", "meadow", "raven", "tulip", "walrus", "yak", "zephyr",
];

/// Random `<adjective>-<noun>` name.
pub fn generated_name() -> String {
    let b = uuid::Uuid::new_v4().into_bytes();
    format!(
        "{}-{}",
        ADJECTIVES[b[0] as usize % ADJECTIVES.len()],
        NOUNS[b[1] as usize % NOUNS.len()]
    )
}

/// Random 4-hex-digit session id.
pub fn short_id() -> String {
    let b = uuid::Uuid::new_v4().into_bytes();
    format!("{:02x}{:02x}", b[0], b[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_sanitizes() {
        assert_eq!(slugify("Fix Login!"), "fix-login");
        assert_eq!(slugify("  --a__b--  "), "a-b");
        assert_eq!(slugify("stux/foo"), "stux-foo");
        assert_eq!(slugify("ÄBC 12"), "bc-12");
        assert_eq!(slugify("!!!"), "");
    }

    #[test]
    fn unique_name_appends_suffix() {
        assert_eq!(unique_name("foo", |_| false), "foo");
        assert_eq!(unique_name("foo", |n| n == "foo"), "foo-2");
        assert_eq!(
            unique_name("foo", |n| ["foo", "foo-2", "foo-3"].contains(&n)),
            "foo-4"
        );
    }

    #[test]
    fn generated_names_are_slugs() {
        for _ in 0..20 {
            let n = generated_name();
            assert_eq!(slugify(&n), n);
            assert_eq!(short_id().len(), 4);
        }
    }
}
