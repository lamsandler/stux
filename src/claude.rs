//! The only place that builds claude's argv (SPEC §7.2).

use uuid::Uuid;

pub struct Launch<'a> {
    /// Absolute path of the claude binary (argv[0]).
    pub claude: &'a str,
    pub uuid: Uuid,
    /// Display name, `<project>/<name>`.
    pub name: &'a str,
    /// `--resume <uuid>` instead of a fresh `--session-id <uuid>` launch.
    pub resume: bool,
    pub append_system_prompt: Option<&'a str>,
    pub allowed_tools: Option<&'a str>,
    pub extra_args: &'a [String],
    /// Initial prompt; only used for fresh launches.
    pub prompt: Option<&'a str>,
}

/// Whether claude has written a transcript for `uuid`, i.e. the conversation can be resumed.
/// Transcripts live at `<config dir>/projects/<encoded cwd>/<uuid>.jsonl`; we scan every
/// project dir rather than depend on claude's cwd-encoding scheme.
pub fn transcript_exists(uuid: Uuid) -> bool {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".claude")));
    let Some(base) = base else { return false };
    let file = format!("{uuid}.jsonl");
    std::fs::read_dir(base.join("projects"))
        .map(|dirs| dirs.flatten().any(|d| d.path().join(&file).is_file()))
        .unwrap_or(false)
}

pub fn argv(l: &Launch) -> Vec<String> {
    let mut a = vec![l.claude.to_string()];
    if l.resume {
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
}
