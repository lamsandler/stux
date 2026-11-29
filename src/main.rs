mod board;
mod claude;
mod cli;
mod commands;
mod config;
mod git;
mod live;
mod paths;
mod state;
mod tmux;
mod tmux_conf;

use clap::Parser;

fn main() {
    let cli = cli::Cli::parse();
    if let Err(e) = commands::dispatch(cli) {
        eprintln!("stux: {e:#}");
        std::process::exit(1);
    }
}
