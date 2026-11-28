mod attach;
mod ls;
mod new;
mod rm;
mod run;

use anyhow::{Context, Result};

use crate::cli::{Cli, Cmd};
use crate::config::Ctx;
use crate::tmux::{SESSION, Tmux};
use crate::tmux_conf;

pub fn dispatch(cli: Cli) -> Result<()> {
    // `_run` must not depend on anything but its session id and $TMUX.
    if let Some(Cmd::Run { id, resume }) = &cli.cmd {
        return run::run(id, *resume);
    }
    let ctx = Ctx::load()?;
    match cli.cmd {
        None => attach::attach(&ctx, cli.id.as_deref()),
        Some(Cmd::New {
            name,
            prompt,
            base,
            no_attach,
        }) => new::new(&ctx, name, prompt, base, no_attach),
        Some(Cmd::Ls { json }) => ls::ls(&ctx, json),
        Some(Cmd::Rm { id, force }) => rm::rm(&ctx, &id, force),
        Some(Cmd::Run { .. }) => unreachable!("handled above"),
    }
}

/// tmux client for the stux server, as seen from outside it.
pub fn outer_tmux(ctx: &Ctx) -> Tmux {
    Tmux::outer(&ctx.socket, ctx.home.join("tmux.conf"))
}

/// Write tmux.conf and make sure the `stux` tmux session exists.
pub fn ensure_session(ctx: &Ctx) -> Result<Tmux> {
    std::fs::create_dir_all(&ctx.home)?;
    let conf = ctx.home.join("tmux.conf");
    std::fs::write(&conf, tmux_conf::render(&ctx.cfg.leader))
        .with_context(|| format!("writing {}", conf.display()))?;
    let t = outer_tmux(ctx);
    if t.has_session() {
        // If the leader changed, drop the old root binding before re-sourcing.
        let old = t.run(&["show-options", "-gqv", "@stux_leader"])?;
        let old = old.trim();
        if !old.is_empty() && old != ctx.cfg.leader {
            let _ = t.run(&["unbind-key", "-n", old]);
        }
        t.run(&["source-file", &conf.to_string_lossy()])?;
    } else {
        // Window 0 is a plain shell for now; the board replaces it in M1.
        let cwd = std::env::current_dir().unwrap_or_else(|_| ctx.home.clone());
        t.run(&[
            "new-session",
            "-d",
            "-s",
            SESSION,
            "-n",
            "home",
            "-c",
            &cwd.to_string_lossy(),
        ])?;
    }
    Ok(t)
}
