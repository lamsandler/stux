use clap::{Parser, Subcommand};

const ABOUT: &str = "Run Claude Code sessions side by side, each on its own git worktree, in a private tmux server.";

const LONG_ABOUT: &str = "\
Run Claude Code sessions side by side, each on its own git worktree, in a private tmux server.

`stux` with no arguments opens the board, which has two levels: projects (the repos stux knows)
and each project's sessions, shown as cards with live previews. Run it inside a registered repo
(or one of its worktrees) to land on that project's sessions; anywhere else you land on the
projects list. `stux <id>` jumps straight into one session.";

const AFTER_HELP: &str = "\
Examples:
  stux                                     open the board (this project, or the projects list)
  stux a3f9                                open session a3f9 (by id or name prefix)
  cd myrepo && stux new fix-login --prompt \"fix the login redirect\"
  stux ls --json                           machine-readable list
  stux rm fix-login                        remove a session's worktree (branch is kept)
  stux project add ~/code/api              register a repo (or start one: creates dir + git init)
  tmux -L stux kill-server                 stop everything (worktrees and branches stay)

Board, projects level:
  j / k, gg / G     move                    Enter / l  open the project's sessions
  n                 new session there       A          add a project (Tab completes paths)
  x                 unregister (no sessions left; the repo is untouched)

Board, sessions level:
  h j k l / arrows  move                    gg / G     first / last session
  Esc / - / h       up to projects (h only at the left edge)
  w / b             next / previous project Enter / i  open (detached sessions are resumed)
  r                 resume / reopen         n          new session (Tab: prompt <-> resume)
  x                 remove (asks first)     Tab / a    this project <-> all projects

Both levels: / filter (Esc clears) · ? help · q detach (everything keeps running)

Inside a session, press the leader, then:
  t / c  shell / Claude     o      toggle them      z  side by side
  b      board              h / l  prev / next tab  d  detach
  [      copy mode (vim)    ]      paste            ?  all keys

The leader defaults to C-]. Change it in ~/.stux/config.toml (or $STUX_HOME/config.toml):
  leader = \"C-a\"";

#[derive(Parser, Debug)]
#[command(
    name = "stux",
    version,
    about = ABOUT,
    long_about = LONG_ABOUT,
    after_help = "Run `stux --help` for examples, board keys and how to change the leader key.",
    after_long_help = AFTER_HELP,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// Session to open (id or unique name prefix). Without it, opens the board.
    pub id: Option<String>,

    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Start Claude on a new git worktree of the repo you're in.
    #[command(
        long_about = "\
Start Claude on a new git worktree of the repo you're in.

Creates branch stux/<name> and worktree ~/.stux/worktrees/<project>/<name> from the project's
base branch, opens a tmux window there, and attaches to it. The repo is registered as a project
the first time. Taken names get a -2, -3, ... suffix.

The window starts with a shell in the worktree; press the leader, then c to start Claude next
to it (t shows the shell again, o toggles). --prompt, --resume and --claude start Claude right
away; `default_mode = \"claude\"` in config.toml makes that the default.

With --resume, the session continues an existing Claude conversation (e.g. one you started
outside stux) in the new worktree instead of starting a fresh one. Without a value it picks the
most recent conversation recorded for this repo; with a value, the uuid or a unique prefix of it.
Don't run the same conversation in two places at once: exit the old one first, or use --fork to
continue a copy and leave the original untouched.",
        after_help = "\
Examples:
  stux new fix-login --prompt \"fix the login redirect\"
  stux new                       # generated name, e.g. brisk-otter; opens a shell
  stux new api-fix --claude      # start Claude right away
  stux new spike --base develop  # branch from develop instead of the base branch
  stux new docs --no-attach      # create it, stay where you are
  stux new my-feature --resume   # move this repo's latest conversation into a new worktree
  stux new try-b --resume 3f2a --fork   # continue a copy of conversation 3f2a…"
    )]
    New {
        /// Session name (becomes the branch stux/<name>); generated when omitted.
        name: Option<String>,
        /// Initial prompt for Claude (any text: quotes, `;` and newlines are fine).
        #[arg(long)]
        prompt: Option<String>,
        /// Ref to branch from (default: the project's base branch).
        #[arg(long)]
        base: Option<String>,
        /// Continue an existing Claude conversation here: a uuid or unique prefix, or nothing for
        /// this repo's most recent one.
        #[arg(
            long,
            value_name = "UUID",
            num_args = 0..=1,
            default_missing_value = "",
            conflicts_with = "prompt"
        )]
        resume: Option<String>,
        /// With --resume: continue a copy (new session id); the original stays untouched.
        #[arg(long, requires = "resume")]
        fork: bool,
        /// Start with a shell in the worktree; Claude starts on `<leader> c` (the default
        /// unless config.toml says `default_mode = "claude"`).
        #[arg(long, conflicts_with_all = ["prompt", "resume", "claude"])]
        shell: bool,
        /// Start Claude right away (implied by --prompt and --resume).
        #[arg(long)]
        claude: bool,
        /// Don't attach to the new session (also implied without a terminal).
        #[arg(long)]
        no_attach: bool,
    },
    /// List sessions with their live status.
    #[command(
        long_about = "\
List sessions with their live status:
  running   Claude is running in its window
  trust?    Claude is waiting for you to trust the worktree (attach and answer)
  exited    Claude exited; its window shows a menu (r resume, s shell, d detach, x close)
  detached  no window (e.g. after a reboot); `stux <id>` or Enter on the board resumes it",
        after_help = "Examples:\n  stux ls\n  stux ls --json | jq '.[] | select(.status == \"trust?\")'"
    )]
    Ls {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Remove a session: kill its window and delete its worktree (the branch is kept).
    #[command(
        long_about = "\
Remove a session: kill its window and delete its worktree. The branch stux/<name> is kept.

Refuses when the worktree has uncommitted changes, unless --force is given. Takes an exact id
or name (no prefixes, since this deletes things).",
        after_help = "Examples:\n  stux rm fix-login\n  stux rm a3f9 --force"
    )]
    Rm {
        /// Exact session id or name.
        id: String,
        /// Remove the worktree even if it has uncommitted changes (they are lost).
        #[arg(long)]
        force: bool,
    },
    /// Manage projects: the git repos stux knows about.
    #[command(
        subcommand,
        long_about = "\
Manage projects: the git repos stux knows about.

`stux new` registers the repo it runs in automatically; `project add` does it explicitly (e.g.
for a repo you want to start sessions in from the board). `project add` also starts new
projects: a missing directory is created, a plain directory gets `git init`, and a repo without
commits gets an empty initial commit. Unregistering never touches the repo and is refused while
the project still has sessions.",
        after_help = "Examples:\n  stux project add ~/code/api\n  stux project add ~/code/new-idea      # creates it, git init, initial commit\n  stux project ls --json\n  stux project rm api"
    )]
    Project(ProjectCmd),
    /// Internal: the board UI (runs in the board window).
    #[command(name = "_board", hide = true)]
    Board,
    /// Internal: regroup the tab bar (run by a tmux hook).
    #[command(name = "_layout", hide = true)]
    Layout,
    /// Internal: tmux entrypoint for a session's shell pane.
    #[command(name = "_shell", hide = true)]
    Shell { id: String },
    /// Internal: show a session's shell / claude / other pane (leader t, c, o).
    #[command(name = "_focus", hide = true)]
    Focus {
        #[arg(value_parser = ["shell", "claude", "other"])]
        what: String,
        pane: String,
    },
    /// Internal: tmux entrypoint that runs claude for a session.
    #[command(name = "_run", hide = true)]
    Run {
        id: String,
        #[arg(long)]
        resume: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectCmd {
    /// Register the repo containing <PATH>; creates the directory, `git init` and an initial commit if needed.
    Add {
        /// A directory: inside an existing repo, a plain directory, or a new path (`~` is expanded).
        path: String,
    },
    /// List projects with their session counts.
    Ls {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Unregister a project (refused while it has sessions; the repo is untouched).
    Rm {
        /// Project name (see `stux project ls`).
        name: String,
    },
}
