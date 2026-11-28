use clap::{Parser, Subcommand};

/// Run Claude Code sessions on git worktrees inside a private tmux server.
#[derive(Parser, Debug)]
#[command(name = "stux", version, args_conflicts_with_subcommands = true)]
pub struct Cli {
    /// Session to focus after attaching (id or unique name prefix).
    pub id: Option<String>,

    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Create a worktree + branch for the repo in the current directory and start Claude in it.
    New {
        /// Session name (slug); generated when omitted.
        name: Option<String>,
        /// Initial prompt sent to Claude.
        #[arg(long)]
        prompt: Option<String>,
        /// Ref to branch from (default: the project's base branch).
        #[arg(long)]
        base: Option<String>,
        /// Don't attach to the new session.
        #[arg(long)]
        no_attach: bool,
    },
    /// List sessions with their live status.
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// Kill a session's window and remove its worktree (the branch is kept).
    Rm {
        id: String,
        /// Remove the worktree even if it has uncommitted changes.
        #[arg(long)]
        force: bool,
    },
    /// Internal: tmux entrypoint that execs claude for a session.
    #[command(name = "_run", hide = true)]
    Run {
        id: String,
        #[arg(long)]
        resume: bool,
    },
}
