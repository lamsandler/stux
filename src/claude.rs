//! The only place that builds claude's argv (SPEC §7.2).

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Launch<'a> {
    /// Absolute path of the claude binary (argv[0]).
    pub claude: &'a str,
    pub uuid: Uuid,
    /// Display name, `<project>/<name>`.
    pub name: &'a str,
    /// `--resume <uuid>` instead of a fresh `--session-id <uuid>` launch.
    pub resume: bool,
    /// With `resume`: fork this conversation into `uuid`
    /// (`--resume <fork_from> --fork-session --session-id <uuid>`), leaving the original untouched.
    pub fork_from: Option<Uuid>,
    pub append_system_prompt: Option<&'a str>,
    pub allowed_tools: Option<&'a str>,
    pub extra_args: &'a [String],
    /// Initial prompt; only used for fresh launches.
    pub prompt: Option<&'a str>,
}

/// Claude's config dir: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".claude")))
}

/// Whether claude has written a transcript for `uuid`, i.e. the conversation can be resumed.
/// Transcripts live at `<config dir>/projects/<encoded cwd>/<uuid>.jsonl`; we scan every
/// project dir, since a conversation resumed elsewhere may live under another cwd.
pub fn transcript_exists(uuid: Uuid) -> bool {
    config_dir().is_some_and(|base| !find_transcripts(&base, &uuid.to_string()).is_empty())
}

/// Claude's project-dir name for a cwd: every non-alphanumeric char becomes `-`.
/// `/Users/x/a.b/c` → `-Users-x-a-b-c`.
pub fn encode_cwd(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Transcripts (any project dir) whose uuid starts with `prefix`, deduplicated by uuid.
pub fn find_transcripts(base: &Path, prefix: &str) -> Vec<Uuid> {
    let prefix = prefix.to_ascii_lowercase();
    let mut found: Vec<Uuid> = Vec::new();
    let Ok(dirs) = std::fs::read_dir(base.join("projects")) else {
        return found;
    };
    for dir in dirs.flatten() {
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "jsonl")
                && let Some(u) = p
                    .file_stem()
                    .and_then(|s| Uuid::parse_str(&s.to_string_lossy()).ok())
                && u.to_string().starts_with(&prefix)
                && !found.contains(&u)
            {
                found.push(u);
            }
        }
    }
    found
}

/// Most recently modified transcript recorded for one of `cwds` (first dir that has any).
pub fn latest_transcript(base: &Path, cwds: &[PathBuf]) -> Option<(Uuid, PathBuf)> {
    cwds.iter().find_map(|cwd| {
        let dir = base.join("projects").join(encode_cwd(cwd));
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|f| {
                let p = f.path();
                let u = Uuid::parse_str(&p.file_stem()?.to_string_lossy()).ok()?;
                (p.extension()? == "jsonl").then_some(())?;
                let modified = f.metadata().ok()?.modified().ok()?;
                Some((modified, u, p))
            })
            .max_by_key(|(m, _, _)| *m)
            .map(|(_, u, p)| (u, p))
    })
}

/// Resolve `stux new --resume [<uuid-or-prefix>]`: a prefix must match exactly one transcript;
/// no value picks the latest conversation recorded for one of `cwds`.
pub fn resolve_conversation(base: &Path, arg: Option<&str>, cwds: &[PathBuf]) -> Result<Uuid> {
    match arg.map(str::trim).filter(|a| !a.is_empty()) {
        Some(prefix) => match find_transcripts(base, prefix).as_slice() {
            [u] => Ok(*u),
            [] => bail!(
                "no Claude conversation matches '{prefix}' (looked in {})",
                base.join("projects").display()
            ),
            many => bail!(
                "'{prefix}' matches {} conversations: {}; use a longer prefix",
                many.len(),
                many.iter()
                    .map(|u| u.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        },
        None => match latest_transcript(base, cwds) {
            Some((u, _)) => Ok(u),
            None => bail!(
                "no Claude conversations recorded for {} (looked in {})",
                cwds.first()
                    .map_or(String::new(), |c| c.display().to_string()),
                cwds.first().map_or(String::new(), |c| base
                    .join("projects")
                    .join(encode_cwd(c))
                    .display()
                    .to_string())
            ),
        },
    }
}

pub fn argv(l: &Launch) -> Vec<String> {
    let mut a = vec![l.claude.to_string()];
    if let (true, Some(orig)) = (l.resume, l.fork_from) {
        a.extend([
            "--resume".into(),
            orig.to_string(),
            "--fork-session".into(),
            "--session-id".into(),
            l.uuid.to_string(),
            "--name".into(),
            l.name.to_string(),
        ]);
    } else if l.resume {
        a.extend(["--resume".into(), l.uuid.to_string()]);
    } else {
        a.extend([
            "--session-id".into(),
            l.uuid.to_string(),
            "--name".into(),
            l.name.to_string(),
        ]);
    }
    // Repeated on resume on purpose: one uniform builder; snapshot mode reuses the recorded prompt.
    if let Some(p) = l.append_system_prompt {
        a.extend(["--append-system-prompt".into(), p.to_string()]);
    }
    if let Some(t) = l.allowed_tools {
        a.extend(["--allowedTools".into(), t.to_string()]);
    }
    a.extend(l.extra_args.iter().cloned());
    if !l.resume
        && let Some(p) = l.prompt
    {
        // `--` stops variadic options (--allowedTools, --add-dir, ...) from swallowing the prompt
        // and protects prompts that start with `-`.
        a.extend(["--".into(), p.to_string()]);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch<'a>(prompt: Option<&'a str>, extra: &'a [String]) -> Launch<'a> {
        Launch {
            claude: "/bin/claude",
            uuid: Uuid::nil(),
            name: "proj/foo",
            resume: false,
            fork_from: None,
            append_system_prompt: None,
            allowed_tools: Some("Bash(stux *)"),
            extra_args: extra,
            prompt,
        }
    }

    #[test]
    fn dashdash_is_second_to_last_with_prompt() {
        let extra = vec!["--add-dir".to_string(), "/tmp".to_string()];
        for p in [
            "fix it",
            "fix the bug;",
            "multi\nline; x",
            "-starts-with-dash",
            ";",
        ] {
            let a = argv(&launch(Some(p), &extra));
            assert_eq!(a[a.len() - 2], "--");
            assert_eq!(a[a.len() - 1], p, "prompt passed through untouched");
            assert_eq!(a.iter().filter(|x| *x == "--").count(), 1);
        }
    }

    #[test]
    fn fresh_launch_flags() {
        let a = argv(&launch(None, &[]));
        assert_eq!(
            a,
            [
                "/bin/claude",
                "--session-id",
                "00000000-0000-0000-0000-000000000000",
                "--name",
                "proj/foo",
                "--allowedTools",
                "Bash(stux *)",
            ]
        );
    }

    #[test]
    fn resume_has_no_prompt() {
        let mut l = launch(Some("hello"), &[]);
        l.resume = true;
        let a = argv(&l);
        assert_eq!(
            &a[1..3],
            ["--resume", "00000000-0000-0000-0000-000000000000"]
        );
        assert!(!a.contains(&"--".to_string()));
        assert!(!a.contains(&"hello".to_string()));
        assert!(!a.contains(&"--session-id".to_string()));
    }

    #[test]
    fn fork_argv() {
        let orig = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let mut l = launch(Some("ignored"), &[]);
        l.resume = true;
        l.fork_from = Some(orig);
        l.allowed_tools = None;
        assert_eq!(
            argv(&l),
            [
                "/bin/claude",
                "--resume",
                "11111111-1111-4111-8111-111111111111",
                "--fork-session",
                "--session-id",
                "00000000-0000-0000-0000-000000000000",
                "--name",
                "proj/foo",
            ]
        );
    }

    #[test]
    fn encode_cwd_matches_claude() {
        assert_eq!(encode_cwd(Path::new("/Users/x/a.b/c")), "-Users-x-a-b-c");
        assert_eq!(
            encode_cwd(Path::new("/Users/x/.stux/worktrees/p_q")),
            "-Users-x--stux-worktrees-p-q"
        );
    }

    fn transcript(base: &Path, cwd: &str, uuid: &str) {
        let dir = base.join("projects").join(encode_cwd(Path::new(cwd)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{uuid}.jsonl")), "{}\n").unwrap();
    }

    #[test]
    fn resolve_by_prefix_unique_ambiguous_none() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        transcript(base, "/r", "aaaa1111-1111-4111-8111-111111111111");
        transcript(base, "/r", "aaaa2222-2222-4222-8222-222222222222");
        transcript(base, "/r", "bbbb3333-3333-4333-8333-333333333333");
        // Same conversation recorded under a second cwd counts once.
        transcript(base, "/other", "bbbb3333-3333-4333-8333-333333333333");
        std::fs::write(base.join("projects/-r/notes.jsonl"), "").unwrap();

        let u = resolve_conversation(base, Some("bbbb"), &[]).unwrap();
        assert_eq!(u.to_string(), "bbbb3333-3333-4333-8333-333333333333");
        assert_eq!(
            resolve_conversation(base, Some("AAAA1"), &[])
                .unwrap()
                .to_string(),
            "aaaa1111-1111-4111-8111-111111111111"
        );
        let e = resolve_conversation(base, Some("aaaa"), &[]).unwrap_err();
        assert!(e.to_string().contains("matches 2"), "{e}");
        let e = resolve_conversation(base, Some("cccc"), &[]).unwrap_err();
        assert!(
            e.to_string().contains("no Claude conversation matches"),
            "{e}"
        );
    }

    #[test]
    fn resolve_latest_for_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        transcript(base, "/r", "aaaa1111-1111-4111-8111-111111111111");
        std::thread::sleep(std::time::Duration::from_millis(20));
        transcript(base, "/r", "bbbb3333-3333-4333-8333-333333333333");
        transcript(base, "/elsewhere", "cccc4444-4444-4444-8444-444444444444");
        let cwds = [PathBuf::from("/nope"), PathBuf::from("/r")];
        assert_eq!(
            resolve_conversation(base, None, &cwds).unwrap().to_string(),
            "bbbb3333-3333-4333-8333-333333333333"
        );
        let e = resolve_conversation(base, None, &[PathBuf::from("/empty")]).unwrap_err();
        assert!(e.to_string().contains("-empty"), "{e}");
    }
}
