//! `ui-host TARGET`, where the target is `window:ID`, `panel`, `launcher`, `notices` or `overlay`. The scene arrives
//! on standard input, and what the user does leaves on standard output, see `dmfl_scene::host`.

use std::os::fd::AsFd;

use anyhow::{Context, Result, bail};
use dmfl_runtime::scene::{
    decode, encode,
    host::{FromHost, Reader, ToHost, write},
};
use dmfl_ui_host::Host;
use porthole_ipc::Target;

fn target(s: &str) -> Result<Target> {
    Ok(match s.split_once(':') {
        Some(("window", id)) => Target::Window(id.parse().context("a window has a number")?),
        None if s == "panel" => Target::Panel,
        None if s == "launcher" => Target::Launcher,
        None if s == "notices" => Target::Notices,
        None if s == "overlay" => Target::Overlay,
        _ => bail!("usage: ui-host window:ID|panel|launcher|notices|overlay"),
    })
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).with_writer(std::io::stderr).init();
    let t = target(&std::env::args().nth(1).unwrap_or_default())?;
    let mut host = Host::new(porthole_ipc::default_path(), t);
    let (mut stdin, mut stdout) = (std::io::stdin(), std::io::stdout());
    rustix::io::ioctl_fionbio(&stdin, true)?;
    let mut from = Reader::default();
    write(&mut stdout, &FromHost::Want { have: None })?;
    // Asked for the scene, and nothing before it is of use.
    let mut asked = true;
    loop {
        if host.wait(Some(stdin.as_fd()), None)? && !from.fill(&mut stdin)? {
            return Ok(());
        }
        while let Some(m) = from.next::<ToHost>()? {
            match m {
                ToHost::Linked => {
                    write(&mut stdout, &FromHost::Want { have: host.revision() })?;
                    asked = host.revision().is_none();
                }
                ToHost::Down(b) => {
                    let m = decode(&b)?;
                    if asked && !matches!(m, dmfl_runtime::scene::Down::Snapshot(_)) {
                        continue;
                    }
                    asked = false;
                    if let Err(e) = host.down(m) {
                        tracing::warn!("starting over: {e:#}");
                        asked = true;
                        write(&mut stdout, &FromHost::Want { have: None })?;
                    }
                }
            }
        }
        for u in host.step()? {
            write(&mut stdout, &FromHost::Up(encode(&u)))?;
        }
    }
}
