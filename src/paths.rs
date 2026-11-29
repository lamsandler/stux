use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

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

/// Resolve a path typed into the board: `~/…` and bare relative paths are relative to `home`
/// (the board's own cwd is arbitrary), absolute paths stay as they are.
pub fn resolve_input(input: &str, home: &Path) -> PathBuf {
    let input = input.trim();
    if input == "~" {
        home.to_path_buf()
    } else if let Some(rest) = input.strip_prefix("~/") {
        home.join(rest)
    } else if input.starts_with('/') {
        PathBuf::from(input)
    } else {
        home.join(input)
    }
}

/// Tab completion of directories for the board's path input (same rules as `resolve_input`).
/// Returns the new input and, when ambiguous, the candidate names. A unique match gets a
/// trailing `/`; several matches extend the input to their longest common prefix. Hidden
/// directories are offered only when the typed prefix starts with `.`.
pub fn complete_dir(input: &str, home: &Path) -> (String, Vec<String>) {
    if input == "~" {
        return ("~/".into(), Vec::new());
    }
    let (dir_text, prefix) = match input.rfind('/') {
        Some(i) => (&input[..=i], &input[i + 1..]),
        None => ("", input),
    };
    let dir = if dir_text.is_empty() {
        home.to_path_buf()
    } else {
        resolve_input(dir_text, home)
    };
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| {
                    n.starts_with(prefix) && (prefix.starts_with('.') || !n.starts_with('.'))
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    match names.as_slice() {
        [] => (input.to_string(), Vec::new()),
        [one] => (format!("{dir_text}{one}/"), Vec::new()),
        many => {
            let first = &many[0];
            let lcp = (0..=first.len())
                .rev()
                .filter(|&n| first.is_char_boundary(n))
                .find(|&n| many.iter().all(|m| m.starts_with(&first[..n])))
                .unwrap_or(0);
            (format!("{dir_text}{}", &first[..lcp]), names)
        }
    }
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

    #[test]
    fn complete_dir_unique_common_prefix_hidden_and_tilde() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        for d in [
            "code/alpha",
            "code/alps",
            "code/beta",
            "code/.hidden",
            "docs",
        ] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        std::fs::write(home.join("code/alpine.txt"), "").unwrap(); // files are ignored
        assert_eq!(complete_dir("~", home), ("~/".into(), vec![]));
        assert_eq!(complete_dir("~/co", home), ("~/code/".into(), vec![]));
        assert_eq!(
            complete_dir("co", home),
            ("code/".into(), vec![]),
            "relative to home"
        );
        let (s, c) = complete_dir("~/code/al", home);
        assert_eq!(s, "~/code/alp");
        assert_eq!(c, ["alpha", "alps"]);
        assert_eq!(complete_dir("~/code/b", home).0, "~/code/beta/");
        let (s, c) = complete_dir("~/code/", home);
        assert_eq!(s, "~/code/");
        assert_eq!(c, ["alpha", "alps", "beta"], "hidden dirs skipped");
        assert_eq!(complete_dir("~/code/.h", home).0, "~/code/.hidden/");
        let abs = format!("{}/do", home.display());
        assert_eq!(
            complete_dir(&abs, home).0,
            format!("{}/docs/", home.display())
        );
        assert_eq!(complete_dir("~/nope/x", home), ("~/nope/x".into(), vec![]));
        assert_eq!(
            resolve_input("~/code/alpha/", home),
            home.join("code/alpha/")
        );
        assert_eq!(resolve_input("/abs", home), PathBuf::from("/abs"));
        assert_eq!(resolve_input("rel", home), home.join("rel"));
    }
}
