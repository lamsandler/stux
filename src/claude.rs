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

/// A recorded conversation that can be resumed.
#[derive(Debug, Clone)]
pub struct Conversation {
    pub uuid: Uuid,
    pub modified: std::time::SystemTime,
    pub path: PathBuf,
}

/// How much of a transcript's head and tail we read for titles and cwd checks.
const PEEK_BYTES: u64 = 64 * 1024;

/// First and last `PEEK_BYTES` of a file (one string when the file is small).
fn peek(path: &Path) -> (String, String) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return (String::new(), String::new());
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = Vec::new();
    let _ = (&mut f).take(PEEK_BYTES).read_to_end(&mut head);
    let mut tail = Vec::new();
    if len > PEEK_BYTES * 2 && f.seek(SeekFrom::Start(len - PEEK_BYTES)).is_ok() {
        let _ = f.take(PEEK_BYTES).read_to_end(&mut tail);
    } else if len > PEEK_BYTES {
        let _ = f.read_to_end(&mut tail);
    }
    (
        String::from_utf8_lossy(&head).into_owned(),
        String::from_utf8_lossy(&tail).into_owned(),
    )
}

/// The `cwd` claude recorded in a transcript (first line that has one).
fn recorded_cwd(head: &str) -> Option<PathBuf> {
    head.lines().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        v.get("cwd")?.as_str().map(PathBuf::from)
    })
}

/// Conversations recorded for a repo: transcripts in the encoded dirs of `cwds` (the main
/// checkout), plus those whose recorded cwd lies under `worktrees` (`<worktree_root>/<project>`).
/// Most recent first, deduplicated by uuid.
pub fn list_conversations(
    base: &Path,
    cwds: &[PathBuf],
    worktrees: Option<&Path>,
) -> Vec<Conversation> {
    let projects = base.join("projects");
    let exact: Vec<String> = cwds.iter().map(|c| encode_cwd(c)).collect();
    let wt_prefix = worktrees.map(|w| format!("{}-", encode_cwd(w)));
    let mut out: Vec<Conversation> = Vec::new();
    let Ok(dirs) = std::fs::read_dir(&projects) else {
        return out;
    };
    for dir in dirs.flatten() {
        let name = dir.file_name().to_string_lossy().into_owned();
        let is_exact = exact.contains(&name);
        // Encoded names lose separators (`repo-2` vs `repo/2`): confirm via the recorded cwd.
        let maybe_wt = wt_prefix.as_ref().is_some_and(|p| name.starts_with(p));
        if !is_exact && !maybe_wt {
            continue;
        }
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            let Some(uuid) = p
                .file_stem()
                .and_then(|s| Uuid::parse_str(&s.to_string_lossy()).ok())
                .filter(|_| p.extension().is_some_and(|e| e == "jsonl"))
            else {
                continue;
            };
            if !is_exact {
                let cwd = recorded_cwd(&peek(&p).0);
                if !cwd.is_some_and(|c| worktrees.is_some_and(|w| c.starts_with(w))) {
                    continue;
                }
            }
            let Ok(modified) = f.metadata().and_then(|m| m.modified()) else {
                continue;
            };
            match out.iter_mut().find(|c| c.uuid == uuid) {
                Some(c) if c.modified >= modified => {}
                Some(c) => {
                    *c = Conversation {
                        uuid,
                        modified,
                        path: p,
                    }
                }
                None => out.push(Conversation {
                    uuid,
                    modified,
                    path: p,
                }),
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.modified));
    out
}

/// One-line title for a transcript: its custom title, else claude's generated title, else the
/// first real user message (no meta lines, tool results or `<command…>` wrappers).
pub fn conversation_title(path: &Path) -> Option<String> {
    let (head, tail) = peek(path);
    title_from_lines(head.lines().chain(tail.lines()))
}

/// See [`conversation_title`]. Later title lines win (a rename is appended).
pub fn title_from_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Option<String> {
    let (mut custom, mut ai, mut first_user) = (None, None, None);
    for l in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
            continue; // includes lines cut off by the head/tail window
        };
        let text = |k: &str| v.get(k).and_then(|t| t.as_str()).map(str::to_string);
        match v.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") => custom = text("customTitle").or(custom),
            Some("ai-title") => ai = text("aiTitle").or(ai),
            Some("user") if first_user.is_none() => {
                let meta = v.get("isMeta").and_then(|m| m.as_bool()).unwrap_or(false)
                    || v.get("isSidechain")
                        .and_then(|m| m.as_bool())
                        .unwrap_or(false);
                if !meta {
                    first_user = user_text(v.get("message").and_then(|m| m.get("content")));
                }
            }
            _ => {}
        }
    }
    [custom, ai, first_user]
        .into_iter()
        .flatten()
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|t| !t.is_empty())
}

/// Text a human typed: a string, or the first `text` block; skips tool results and
/// `<…>`-wrapped command/system content.
fn user_text(content: Option<&serde_json::Value>) -> Option<String> {
    let real = |t: &str| {
        let t = t.trim();
        (!t.is_empty() && !t.starts_with('<')).then(|| t.to_string())
    };
    match content? {
        serde_json::Value::String(s) => real(s),
        serde_json::Value::Array(items) => items.iter().find_map(|i| {
            (i.get("type")?.as_str()? == "text")
                .then(|| real(i.get("text")?.as_str()?))
                .flatten()
        }),
        _ => None,
    }
}

/// Resolve `stux new --resume [<uuid-or-prefix>]`: a prefix must match exactly one transcript;
/// no value picks the latest conversation recorded for one of `cwds`.
pub fn resolve_conversation(
    base: &Path,
    arg: Option<&str>,
    cwds: &[PathBuf],
    worktrees: Option<&Path>,
) -> Result<Uuid> {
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
        None => match list_conversations(base, cwds, worktrees).first() {
            Some(c) => Ok(c.uuid),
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

        let u = resolve_conversation(base, Some("bbbb"), &[], None).unwrap();
        assert_eq!(u.to_string(), "bbbb3333-3333-4333-8333-333333333333");
        assert_eq!(
            resolve_conversation(base, Some("AAAA1"), &[], None)
                .unwrap()
                .to_string(),
            "aaaa1111-1111-4111-8111-111111111111"
        );
        let e = resolve_conversation(base, Some("aaaa"), &[], None).unwrap_err();
        assert!(e.to_string().contains("matches 2"), "{e}");
        let e = resolve_conversation(base, Some("cccc"), &[], None).unwrap_err();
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
            resolve_conversation(base, None, &cwds, None)
                .unwrap()
                .to_string(),
            "bbbb3333-3333-4333-8333-333333333333"
        );
        let e = resolve_conversation(base, None, &[PathBuf::from("/empty")], None).unwrap_err();
        assert!(e.to_string().contains("-empty"), "{e}");
    }

    // Synthetic lines shaped like real transcripts (keys/types only; no real content).
    const META: &str = r#"{"type":"mode","mode":"default","sessionId":"s"}"#;
    const CAVEAT: &str = r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>Caveat: x</local-command-caveat>"}}"#;
    const COMMAND: &str = r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#;
    const TOOL_RESULT: &str = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"output"}]}}"#;
    const SIDECHAIN: &str =
        r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"subagent task"}}"#;
    const FIRST: &str = r#"{"type":"user","cwd":"/r","message":{"role":"user","content":"  Fix the login\n redirect   please "}}"#;
    const BLOCKS: &str = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"<system-reminder>x</system-reminder>"},{"type":"text","text":"Add a board"}]}}"#;
    const AI: &str = r#"{"type":"ai-title","aiTitle":"Login redirect fix","sessionId":"s"}"#;
    const CUSTOM: &str = r#"{"type":"custom-title","customTitle":"my login work","sessionId":"s"}"#;
    const ASSISTANT: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Sure"}]}}"#;

    #[test]
    fn title_prefers_custom_then_ai_then_first_user_message() {
        let t = |ls: &[&str]| title_from_lines(ls.iter().copied());
        let base = [
            META,
            CAVEAT,
            COMMAND,
            TOOL_RESULT,
            SIDECHAIN,
            FIRST,
            ASSISTANT,
        ];
        assert_eq!(t(&base).as_deref(), Some("Fix the login redirect please"));
        let mut with_ai = base.to_vec();
        with_ai.push(AI);
        assert_eq!(t(&with_ai).as_deref(), Some("Login redirect fix"));
        with_ai.insert(1, CUSTOM);
        assert_eq!(t(&with_ai).as_deref(), Some("my login work"));
        // Text blocks: skip wrapped system content, take the first real text.
        assert_eq!(t(&[META, BLOCKS]).as_deref(), Some("Add a board"));
        // Nothing usable; truncated/garbage lines are ignored.
        assert_eq!(
            t(&[META, CAVEAT, TOOL_RESULT, "{\"type\":\"user\",\"mess"]),
            None
        );
    }

    #[test]
    fn title_reads_head_and_tail_of_large_files() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("t.jsonl");
        let filler = format!("{ASSISTANT}\n").repeat(3000); // > 2 × 64 KB
        std::fs::write(&p, format!("{FIRST}\n{filler}{CUSTOM}\n")).unwrap();
        assert_eq!(conversation_title(&p).as_deref(), Some("my login work"));
    }

    #[test]
    fn list_includes_stux_worktrees_by_recorded_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        transcript(base, "/r", "aaaa1111-1111-4111-8111-111111111111");
        // A worktree of project "p" and one of project "p-2" (same encoded prefix).
        for (cwd, uuid) in [
            ("/wt/p/feat", "bbbb2222-2222-4222-8222-222222222222"),
            ("/wt/p-2/x", "cccc3333-3333-4333-8333-333333333333"),
        ] {
            let dir = base.join("projects").join(encode_cwd(Path::new(cwd)));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("{uuid}.jsonl")),
                format!("{{\"type\":\"user\",\"cwd\":\"{cwd}\"}}\n"),
            )
            .unwrap();
        }
        let got: Vec<String> =
            list_conversations(base, &[PathBuf::from("/r")], Some(Path::new("/wt/p")))
                .iter()
                .map(|c| c.uuid.to_string()[..4].to_string())
                .collect();
        assert!(
            got.contains(&"aaaa".into()) && got.contains(&"bbbb".into()),
            "{got:?}"
        );
        assert!(
            !got.contains(&"cccc".into()),
            "p-2's worktree is not p's: {got:?}"
        );
    }
}
