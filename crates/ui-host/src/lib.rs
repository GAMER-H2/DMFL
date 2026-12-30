//! Joins an app's interface to the compositor: input goes in, finished layers come out. An app gets a process of its
//! own, so a slow one can't hold up scrolling, windows or the pointer, which Porthole does by itself.

use std::{
    collections::HashMap,
    os::fd::{AsFd, BorrowedFd},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use dmfl_runtime::{
    Button, Out, Pointer, Press, Ui,
    scene::{Down, Snapshot, Up, css},
};
use porthole_ipc::{self as ipc, Conn, FromSurface, Role, Shared, Target, ToSurface};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// Colours fade and carets blink no faster than this. Porthole animates everything else.
const PACE: Duration = Duration::from_millis(16);

struct Buf {
    mem: Shared,
    w: u32,
    h: u32,
    /// Porthole has it.
    known: bool,
}

pub struct Host {
    path: PathBuf,
    target: Target,
    conn: Option<Conn>,
    /// Kept until the window has a size.
    first: Option<Box<Snapshot>>,
    ui: Option<Ui>,
    conf: Option<(f32, f32, f32, bool)>,
    bufs: HashMap<u64, Buf>,
    serial: u64,
    /// Porthole is still reading the last commit.
    reading: bool,
    drawn: Instant,
    dirty: bool,
}

impl Host {
    pub fn new(path: PathBuf, target: Target) -> Self {
        Self { path, target, conn: None, first: None, ui: None, conf: None, bufs: HashMap::new(), serial: 0, reading: false, drawn: Instant::now(), dirty: false }
    }

    pub fn revision(&self) -> Option<u64> {
        self.ui.as_ref().map(Ui::revision).or(self.first.as_ref().map(|s| s.revision))
    }

    /// Size of the content, in units, once Porthole has said it.
    pub fn size(&self) -> Option<(f32, f32)> {
        self.conf.map(|c| (c.0, c.1))
    }

    pub fn ui(&mut self) -> Option<&mut Ui> {
        self.ui.as_mut()
    }

    /// Something came from the app. An error means that its scene is needed anew.
    pub fn down(&mut self, m: Down) -> Result<()> {
        self.dirty = true;
        match (m, &mut self.ui) {
            (Down::Snapshot(s), Some(ui)) => ui.renew(*s),
            (Down::Snapshot(s), None) => {
                if self.conn.is_none() {
                    let size = (s.program.window.width, s.program.window.height);
                    self.conn = Some(Conn::connect(&self.path, Role::Surface { target: self.target, size })?);
                }
                self.first = Some(s);
                self.begin()
            }
            (Down::Patch { from, to, ops }, Some(ui)) => ui.patch(from, to, ops),
            (Down::Patch { .. }, None) => bail!("a change to an interface that isn't here yet"),
            (Down::Blob { hash, data }, Some(ui)) => {
                ui.blob(hash, &data);
                Ok(())
            }
            (Down::Blob { .. }, None) => Ok(()),
        }
    }

    fn begin(&mut self) -> Result<()> {
        if let (None, Some((w, h, scale, visible)), Some(s)) = (&self.ui, self.conf, self.first.take_if(|_| self.conf.is_some())) {
            let mut ui = Ui::new(*s, (w, h), scale)?;
            if visible {
                ui.shown();
            }
            self.ui = Some(ui);
        }
        Ok(())
    }

    /// Handles input, draws what changed, and returns what the app should hear.
    pub fn step(&mut self) -> Result<Vec<Up>> {
        while let Some((m, _)) = match &mut self.conn {
            Some(c) => c.recv::<ToSurface>()?,
            None => None,
        } {
            self.hear(m)?;
        }
        self.draw()?;
        if let Some(c) = &mut self.conn {
            c.flush()?;
        }
        Ok(self.ui.as_mut().map(Ui::ups).unwrap_or_default())
    }

    fn hear(&mut self, m: ToSurface) -> Result<()> {
        match &m {
            ToSurface::Configure { w, h, scale, visible } => {
                let before = self.conf.replace((*w, *h, *scale, *visible));
                self.begin()?;
                if let Some(ui) = &mut self.ui {
                    ui.resize((*w, *h), *scale);
                    if *visible && before.is_some_and(|b| !b.3) {
                        ui.shown();
                    }
                }
            }
            ToSurface::Done { serial } => {
                self.reading &= *serial != self.serial;
                return Ok(());
            }
            _ => {}
        }
        self.dirty = true;
        let Some(ui) = &mut self.ui else { return Ok(()) };
        match m {
            ToSurface::Pointer { x, y, what } => {
                let b = |b| match b {
                    ipc::Button::Left => Button::Left,
                    ipc::Button::Right => Button::Right,
                    ipc::Button::Middle => Button::Middle,
                };
                let what = match what {
                    ipc::Pointer::Move => Pointer::Move,
                    ipc::Pointer::Leave => Pointer::Leave,
                    ipc::Pointer::Down { button, clicks } => Pointer::Down(b(button), clicks),
                    ipc::Pointer::Up { button } => Pointer::Up(b(button)),
                };
                ui.pointer(x, y, what);
            }
            ToSurface::Key { key, text, ctrl, shift, alt } => ui.key(&Press { key, text, ctrl, shift, alt }),
            ToSurface::Active(on) => ui.activate(on),
            ToSurface::Scrolled { key, to } => ui.scrolled(key, to),
            ToSurface::Paste(t) => ui.paste(&t),
            ToSurface::Configure { .. } | ToSurface::Done { .. } => {}
        }
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let (Some(ui), Some(conn), Some((_, _, scale, true))) = (&mut self.ui, &mut self.conn, self.conf) else { return Ok(()) };
        if self.reading || !(self.dirty || ui.wake().is_some_and(|w| w.is_zero() && self.drawn.elapsed() >= PACE || !w.is_zero() && w <= Duration::from_millis(1))) {
            return Ok(());
        }
        (self.dirty, self.drawn) = (false, Instant::now());
        let (mut layers, mut paints, mut removed, mut fds) = (vec![], vec![], vec![], vec![]);
        for o in ui.frame(self.drawn) {
            match o {
                Out::Layer(l) => layers.push(ipc::Layer {
                    key: l.key,
                    parent: l.parent,
                    order: l.order,
                    x: l.x,
                    y: l.y,
                    w: l.w,
                    h: l.h,
                    viewport: l.viewport,
                    scroll_to: l.scroll_to,
                    opacity: l.opacity,
                    dx: l.dx,
                    dy: l.dy,
                    scale: l.scale,
                    ms: l.ms,
                    easing: curve(l.easing),
                }),
                Out::Paint { key, w, h, top, damage } => {
                    let Some(p) = ui.pixels(key) else { continue };
                    let new = self.bufs.get(&key).is_none_or(|b| (b.w, b.h) != (w, h));
                    if new {
                        let (mem, fd) = Shared::create((w * h * 4) as usize)?;
                        self.bufs.insert(key, Buf { mem, w, h, known: false });
                        fds.push(fd);
                    }
                    let b = self.bufs.get_mut(&key).unwrap();
                    let [x, y, dw, dh] = if new { [0, 0, w, h] } else { damage };
                    // Porthole has answered the last commit, so nobody is reading this.
                    let to = unsafe { b.mem.bytes_mut() };
                    for row in y as usize..(y + dh).min(h) as usize {
                        let at = (row * w as usize + x as usize) * 4;
                        let n = dw.min(w - x.min(w)) as usize * 4;
                        to[at..at + n].copy_from_slice(&p.data()[at..at + n]);
                    }
                    paints.push(ipc::Paint { key, fresh: !b.known, w, h, scale, top, damage: [x, y, dw, dh] });
                    b.known = true;
                }
                Out::Remove(k) => {
                    self.bufs.remove(&k);
                    removed.push(k);
                }
                Out::Cursor(c) => conn.send(&FromSurface::Cursor(match c {
                    css::Cursor::Pointer => ipc::Cursor::Pointer,
                    css::Cursor::Text => ipc::Cursor::Text,
                    css::Cursor::Grab | css::Cursor::Grabbing => ipc::Cursor::Grab,
                    css::Cursor::Wait => ipc::Cursor::Wait,
                    css::Cursor::Default | css::Cursor::NotAllowed => ipc::Cursor::Default,
                }))?,
                Out::Copy(t) if t.len() > ipc::MAX / 2 => tracing::warn!("too much text to copy"),
                Out::Copy(t) => conn.send(&FromSurface::Copy(t))?,
                Out::Shell(command, arg) => conn.send(&FromSurface::Shell { command, arg })?,
            }
        }
        if !(layers.is_empty() && paints.is_empty() && removed.is_empty()) {
            self.serial += 1;
            self.reading = true;
            // More buffers than fit in one message go ahead in messages of their own.
            while fds.len() > 8 {
                let rest = fds.split_off(8);
                let n = paints.iter().scan(0, |n, p: &ipc::Paint| { *n += p.fresh as usize; Some(*n) }).take_while(|n| *n <= 8).count();
                let later = paints.split_off(n);
                conn.send_with(&FromSurface::Commit { serial: 0, layers: std::mem::take(&mut layers), paints: std::mem::replace(&mut paints, later), removed: std::mem::take(&mut removed) }, std::mem::replace(&mut fds, rest))?;
            }
            conn.send_with(&FromSurface::Commit { serial: self.serial, layers, paints, removed }, fds)?;
        }
        Ok(())
    }

    /// Sleeps until Porthole says something, `other` can be read, or it is time to draw. Returns whether `other` can.
    pub fn wait(&self, other: Option<BorrowedFd>, most: Option<Duration>) -> Result<bool> {
        let visible = self.conf.is_some_and(|c| c.3);
        let wake = self.ui.as_ref().filter(|_| visible && !self.reading).and_then(|ui| match ui.wake() {
            Some(Duration::ZERO) => Some(PACE.saturating_sub(self.drawn.elapsed())),
            w => w,
        });
        let wake = if self.dirty && visible && !self.reading && self.ui.is_some() { Some(Duration::ZERO) } else { wake };
        let t = [wake, most].into_iter().flatten().min().map(|d| {
            // Rounded up, because waking too early means waking twice.
            let d = d + Duration::from_micros(999);
            Timespec { tv_sec: d.as_secs() as _, tv_nsec: (d.subsec_millis() * 1_000_000) as _ }
        });
        let mut fds = vec![];
        if let Some(o) = &other {
            fds.push(PollFd::from_borrowed_fd(*o, PollFlags::IN));
        }
        if let Some(c) = &self.conn {
            fds.push(PollFd::from_borrowed_fd(c.as_fd(), if c.is_behind() { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN }));
        }
        match poll(&mut fds, t.as_ref()) {
            Ok(_) => Ok(other.is_some() && !fds[0].revents().is_empty()),
            Err(rustix::io::Errno::INTR) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

/// The same curves as `Easing::at`, as control points.
fn curve(e: css::Easing) -> [f32; 4] {
    match e {
        css::Easing::Linear => [0.0, 0.0, 1.0, 1.0],
        css::Easing::EaseIn => [0.32, 0.0, 0.67, 0.0],
        css::Easing::EaseOut => [0.33, 1.0, 0.68, 1.0],
        css::Easing::Ease | css::Easing::EaseInOut => [0.65, 0.0, 0.35, 1.0],
    }
}
