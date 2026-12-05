use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::PathBuf;

use crate::paths;

/// User config from `$STUX_HOME/config.toml`; every field is optional.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub leader: String,
    pub claude_bin: String,
    pub claude_args: Vec<String>,
    pub worktree_root: Option<String>,
    /// What a new session starts with when nothing else says (a prompt or `--resume` mean
    /// Claude): a plain shell in the worktree, or Claude.
    pub default_mode: StartMode,
}

/// The two kinds of pane a session window can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartMode {
    Shell,
    Claude,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            leader: "C-]".into(),
            claude_bin: "claude".into(),
            claude_args: Vec::new(),
            worktree_root: None,
            default_mode: StartMode::Shell,
        }
    }
}

/// Everything a command needs to know about the environment.
pub struct Ctx {
    pub home: PathBuf,
    pub cfg: Config,
    /// tmux socket name (`tmux -L <socket>`); `STUX_TMUX_SOCKET` overrides "stux".
    pub socket: String,
}

impl Ctx {
    /// Load config; a malformed file or invalid value is an error.
    pub fn load() -> Result<Ctx> {
        let home = paths::stux_home()?;
        let cfg = load_config(&home.join("config.toml"))?;
        Ok(Ctx::with(home, cfg))
    }

    /// Like `load`, but falls back to defaults on a bad config. Used by `_run`,
    /// which must never die because of config.toml.
    pub fn load_lenient() -> Result<Ctx> {
        let home = paths::stux_home()?;
        let cfg = load_config(&home.join("config.toml")).unwrap_or_else(|e| {
            eprintln!("stux: warning: {e:#}; using default config");
            Config::default()
        });
        Ok(Ctx::with(home, cfg))
    }

    fn with(home: PathBuf, cfg: Config) -> Ctx {
        let socket = std::env::var("STUX_TMUX_SOCKET")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "stux".into());
        Ctx { home, cfg, socket }
    }

    pub fn worktree_root(&self) -> PathBuf {
        match &self.cfg.worktree_root {
            Some(r) => paths::expand_tilde(r),
            None => self.home.join("worktrees"),
        }
    }
}

/// Keys this version reads.
const KNOWN: &[&str] = &[
    "leader",
    "claude_bin",
    "claude_args",
    "worktree_root",
    "default_mode",
];
/// Keys from SPEC §4 that later milestones will read; accepted silently.
const RESERVED: &[&str] = &["alt_bindings", "spec_viewer", "spec_globs", "projects"];

fn load_config(file: &std::path::Path) -> Result<Config> {
    let text = match std::fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let cfg = parse(&text).with_context(|| format!("in {}", file.display()))?;
    Ok(cfg)
}

fn parse(text: &str) -> Result<Config> {
    let table: toml::Table = toml::from_str(text)?;
    let unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|k| !KNOWN.contains(k) && !RESERVED.contains(k))
        .collect();
    if !unknown.is_empty() {
        eprintln!(
            "stux: warning: ignoring unknown config keys: {}",
            unknown.join(", ")
        );
    }
    let cfg: Config = table.try_into()?;
    validate_leader(&cfg.leader)?;
    Ok(cfg)
}

/// tmux key names: letters, digits, dashes and a few brackets/punctuation
/// (e.g. `C-]`, `C-a`, `C-Space`, `M-x`, `F12`). Nothing tmux.conf would parse specially.
fn validate_leader(k: &str) -> Result<()> {
    // C-[ is Escape, which Claude needs (SPEC §5.2).
    if ["c-[", "escape", "esc"].contains(&k.to_ascii_lowercase().as_str()) {
        bail!("invalid leader {k:?}: that is the Escape key, which Claude needs");
    }
    let ok = |c: char| c.is_ascii_alphanumeric() || "-[]/^_.,".contains(c);
    if k.is_empty() || !k.chars().all(ok) {
        bail!("invalid leader {k:?}: use a tmux key name like \"C-]\" or \"C-a\"");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_are_ignored_and_leader_validated() {
        let c = parse("bogus = 1\nspec_globs = [\"x\"]\nleader = \"C-a\"").unwrap();
        assert_eq!(c.leader, "C-a");
        for bad in [
            "",
            "C-a; kill-server",
            "C a",
            "\"x\"",
            "C-[",
            "c-[",
            "Escape",
        ] {
            assert!(parse(&format!("leader = {bad:?}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn partial_config_uses_defaults() {
        let c: Config = toml::from_str("claude_bin = \"/x/claude\"").unwrap();
        assert_eq!(c.claude_bin, "/x/claude");
        assert_eq!(c.leader, "C-]");
        assert!(c.claude_args.is_empty());
        assert_eq!(c.default_mode, StartMode::Shell);
        assert_eq!(
            parse("default_mode = \"claude\"").unwrap().default_mode,
            StartMode::Claude
        );
        assert!(parse("default_mode = \"vim\"").is_err());
    }
}
