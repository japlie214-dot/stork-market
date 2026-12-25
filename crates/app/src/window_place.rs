//! What main.go has MyGo do for the window: its place kept between runs
//! (StateKey) and one instance, a second start raising the first. Both are by
//! RustBar's folder, so a trial under its own `RUSTBAR_HOME` is its own.

use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use egui::{Context, ViewportBuilder, ViewportCommand, pos2, vec2};
use serde::{Deserialize, Serialize};

const PLACE: &str = "window.json";
const LOCK: &str = "instance.lock";
const PORT: &str = "instance.port";
const SHOW: &[u8] = b"rustbar show\n";

/// The window's place in logical points, as it was when not maximized.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Device pixels a logical point, to find the screen it was on.
    pub scale: f32,
    pub maximized: bool,
}

impl Place {
    pub fn load(dir: &Path) -> Option<Place> {
        let p: Place = serde_json::from_slice(&std::fs::read(dir.join(PLACE)).ok()?).ok()?;
        let finite = [p.x, p.y, p.w, p.h].iter().all(|v| v.is_finite() && v.abs() < 30_000.0);
        (finite && p.w > 0.0 && p.h > 0.0).then_some(p)
    }

    pub fn save(&self, dir: &Path) {
        if let Ok(data) = serde_json::to_vec(self) {
            let _ = std::fs::create_dir_all(dir);
            rb_core::icons::write_file(&dir.join(PLACE), &data);
        }
    }

    /// Takes in where the window is now; a minimized one's place is not one to
    /// come back to.
    pub fn follow(&mut self, ctx: &Context) {
        let zoom = ctx.zoom_factor();
        ctx.input(|i| {
            let v = i.viewport();
            if v.minimized == Some(true) || v.fullscreen == Some(true) {
                return;
            }
            self.maximized = v.maximized == Some(true);
            if let (false, Some(outer), Some(inner)) = (self.maximized, v.outer_rect, v.inner_rect) {
                (self.x, self.y) = (outer.min.x * zoom, outer.min.y * zoom);
                (self.w, self.h) = (inner.width() * zoom, inner.height() * zoom);
                self.scale = v.native_pixels_per_point.unwrap_or(1.0);
            }
        });
    }

    /// `viewport` opened where this place was; unmoved where no screen shows it
    /// any more.
    pub fn apply(&self, viewport: ViewportBuilder, min: [f32; 2]) -> (ViewportBuilder, bool) {
        let viewport = viewport.with_inner_size(vec2(self.w.max(min[0]), self.h.max(min[1]))).with_maximized(self.maximized);
        // the middle of its title bar
        if on_screen((self.x + self.w / 2.0) * self.scale.max(1.0), (self.y + 16.0) * self.scale.max(1.0)) {
            (viewport.with_position(pos2(self.x, self.y)), true)
        } else {
            (viewport, false)
        }
    }
}

/// Whether a screen shows the device pixel.
#[cfg(windows)]
fn on_screen(x: f32, y: f32) -> bool {
    use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint}};
    // SAFETY: takes a point by value and returns a handle that is only tested.
    !unsafe { MonitorFromPoint(POINT { x: x as i32, y: y as i32 }, MONITOR_DEFAULTTONULL) }.is_null()
}

#[cfg(not(windows))]
fn on_screen(_x: f32, _y: f32) -> bool {
    true // the window server keeps a window in reach
}

/// What a start finds.
pub enum Instance {
    /// The only one: keep this while it runs.
    First(Holder),
    /// Another runs, asked to show itself: leave.
    Second,
}

pub struct Holder {
    /// Locked while the process lives.
    _lock: Option<File>,
    listener: Option<TcpListener>,
    port: PathBuf,
}

/// Takes the folder's lock, or has the window holding it come to the front.
/// Where the folder cannot be written, the start goes on alone.
pub fn claim(dir: &Path) -> Instance {
    let alone = |lock| Instance::First(Holder { _lock: lock, listener: None, port: dir.join(PORT) });
    let _ = std::fs::create_dir_all(dir);
    let Ok(lock) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(LOCK)) else {
        return alone(None);
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            show_other(dir);
            return Instance::Second;
        }
        Err(TryLockError::Error(_)) => return alone(None),
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok();
    if let Some(port) = listener.as_ref().and_then(|l| l.local_addr().ok()) {
        let _ = std::fs::write(dir.join(PORT), port.port().to_string());
    }
    Instance::First(Holder { _lock: Some(lock), listener, port: dir.join(PORT) })
}

fn show_other(dir: &Path) {
    let Some(port) = std::fs::read_to_string(dir.join(PORT)).ok().and_then(|s| s.trim().parse::<u16>().ok()) else { return };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    if let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(1)) {
        let _ = s.write_all(SHOW);
    }
}

impl Holder {
    /// Calls `show` each time another start asks for this one.
    pub fn listen(&mut self, show: impl Fn() + Send + 'static) {
        let Some(listener) = self.listener.take() else { return };
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
                let mut got = [0; SHOW.len()];
                if s.read_exact(&mut got).is_ok() && got == SHOW {
                    show();
                }
            }
        });
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.port);
    }
}

/// Brings the window to the front, out of the taskbar if it is there.
pub fn show_window(ctx: &Context) {
    for command in [ViewportCommand::Visible(true), ViewportCommand::Minimized(false), ViewportCommand::Focus] {
        ctx.send_viewport_cmd(command);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_shows_the_first_and_leaves() {
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let Instance::First(mut first) = claim(dir.path()) else { panic!("the first start") };
        let (tx, rx) = std::sync::mpsc::channel();
        first.listen(move || tx.send(()).unwrap());
        assert!(matches!(claim(dir.path()), Instance::Second));
        rx.recv_timeout(Duration::from_secs(5)).expect("the first was asked to show");
        // another folder is another RustBar
        assert!(matches!(claim(other.path()), Instance::First(_)));
        drop(first);
    }

    #[test]
    fn the_place_is_kept_and_a_broken_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Place::load(dir.path()), None);
        let p = Place { x: 40.0, y: 30.0, w: 1200.0, h: 700.0, scale: 1.0, maximized: true };
        p.save(dir.path());
        assert_eq!(Place::load(dir.path()), Some(p));
        std::fs::write(dir.path().join(PLACE), r#"{"x":-32000,"y":-32000,"w":0,"h":0}"#).unwrap();
        assert_eq!(Place::load(dir.path()), None);
    }
}
