# stux

A minimalistic environment for agentic development, built on tmux. Each session gets its own git worktree and branch, with a shell and [Claude Code](https://claude.com/claude-code) side by side. A vim-style board shows every session, grouped by project.

It's a personal setup, but suggestions are welcome: open an issue.

## Setup

Needs tmux 3.2+, git 2.20+, Rust 1.89+ and `claude` on your PATH (macOS or Linux).

```sh
git clone https://github.com/lamsandler/stux && cd stux
cargo install --path .
```

## Use

```sh
cd ~/code/myrepo
stux new fix-login     # new worktree + branch stux/fix-login, opens a shell there
stux                   # the board: all sessions, vim keys, ? for help
```

Inside a session, press the leader (`C-]`), then `c` for Claude, `t` for the shell, `b` for the board, `?` for all keys.

Optional config lives in `~/.stux/config.toml`. All keys, commands and settings are in [docs/USAGE.md](docs/USAGE.md).

## License

MIT
