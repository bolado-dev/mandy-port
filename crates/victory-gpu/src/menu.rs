//! The F1 settings menu, drawn over the picture while the title runs.
//!
//! F1 shows and hides it while our window has the focus; Up/Down pick a
//! line, Left/Right (or Enter) change a setting, Enter runs an action, Esc
//! closes. F3, menu or not, steps the frame-rate box (`crate::fpsbox`)
//! through off, the rate alone and the whole box. While the menu is shown
//! the title sees no keyboard and no mouse ([`crate::SETTINGS_MENU_OPEN`],
//! read by `victory_hle`'s input module); a pad still works.
//!
//! What a setting does now and what at the next start:
//! - LIVE: DLSS Super Resolution and its model in a run that loaded DLSS
//!   (`VICTORY_DLSS=1`), frame generation in a run that loaded it
//!   (`VICTORY_FRAMEGEN=1`), and the frame-rate box always.
//! - NEXT START: the rest. Every change is also written at once to
//!   [`FILE`] beside `victory.exe`, which the program reads at its next
//!   start for the switches the environment does not name
//!   (`apps/victory`, `VICTORY_SETTINGS=0`: not read).
//!
//! Options of VIctory-NVIDIA's menu for what this tree does not have (its
//! launcher, FSR 3 frame generation, Series X pictures, 1440p, save sharing,
//! key bindings) are left out, not shown. Nothing restarts the game.
//!
//! Drawn as the frame-rate box is: white text on a black box, copied onto
//! the swap chain's back buffer after the title's planes, in the middle of
//! the picture. Ported in part from trustno1-coder/VIctory-NVIDIA
//! (`host/menu.rs`).

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_F1, VK_F3, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::font::{colours, glyph};

/// The settings file beside `victory.exe`: `NAME=value` lines (an empty
/// value: not set), `#` comments.
pub const FILE: &str = "victory-settings.txt";

const GLYPH: (u32, u32) = (5, 7);
const CELL: (u32, u32) = (6, 9);
const COLUMNS: u32 = 56;
/// Lines of the box: a title, a help line, a blank, the rows, a blank, three
/// lines about the line picked, the note.
const ROWS: usize = 8;
const LINES: u32 = ROWS as u32 + 8;
const RIM: u32 = 4;
/// Buffers the box is written into, in turn: one is written again only
/// that many changes after it was last copied from (a present in the air
/// may still read it).
const RING: usize = 6;

/// What a setting changes while the title runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Dlss,
    Preset,
    Framegen,
    Counter,
}

/// A setting: the variable, its name in the menu, the values it takes
/// (`""`: not set, the build's own default) and what it changes.
struct Item {
    var: &'static str,
    label: &'static str,
    values: &'static [(&'static str, &'static str)],
    kind: Kind,
    about: [&'static str; 3],
}

#[rustfmt::skip]
const ITEMS: &[Item] = &[
    Item { var: "VICTORY_DLSS", label: "DLSS SUPER RESOLUTION", values: &[("", "OFF"), ("1", "ON")], kind: Kind::Dlss,
        about: ["DLSS UPSCALES IN PLACE OF FSR, THE GAME UPSCALER.", "LIVE IN A RUN STARTED WITH IT, ELSE AT THE NEXT START.", "OFF: FSR UPSCALES, AS IN THE GAME."] },
    Item { var: "VICTORY_DLSS_PRESET", label: "DLSS MODEL", values: &[("", "DEFAULT"), ("k", "K"), ("j", "J"), ("l", "L"), ("m", "M")], kind: Kind::Preset,
        about: ["THE DLSS MODEL FOR EVERY MODE.", "LIVE WHILE DLSS RUNS.", ""] },
    Item { var: "VICTORY_FRAMEGEN", label: "FRAME GENERATION", values: &[("", "OFF"), ("1", "ON (2X)")], kind: Kind::Framegen,
        about: ["DLSS FRAME GENERATION: A FRAME MADE BETWEEN TWO.", "LIVE IN A RUN STARTED WITH IT, ELSE AT THE NEXT START.", "MORE LATENCY. NEEDS ABOUT 0.3-0.5 GB OF VRAM."] },
    Item { var: "VICTORY_FPS_COUNTER", label: "FPS BOX (F3)", values: &[("", "OFF"), ("fps", "FPS"), ("1", "FPS AND LOAD")], kind: Kind::Counter,
        about: ["THE FRAME RATE IN THE TOP LEFT CORNER.", "F3 CHANGES IT TOO, MENU OR NOT.", ""] },
];
/// The lines after the settings.
const ACTIONS: [&str; 2] = ["FORGET SAVED SETTINGS", "CLOSE"];
const FORGET: usize = 0;

fn get(var: &str) -> String {
    std::env::var(var).unwrap_or_default()
}

/// A value from the environment as one of the item's (what the program
/// reads as on: `1`; the box's `all`: `1`).
fn normal(item: &Item, value: &str) -> String {
    let value = value.trim();
    match item.kind {
        Kind::Dlss | Kind::Framegen => if value == "1" { "1" } else { "" }.to_owned(),
        Kind::Counter => match value {
            "fps" => "fps",
            "1" | "all" => "1",
            _ => "",
        }
        .to_owned(),
        Kind::Preset => {
            let v = value.to_ascii_lowercase();
            if v == "default" { String::new() } else { v }
        }
    }
}

/// The settings file beside the running program.
pub fn settings_file() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(FILE)))
}

/// The `NAME=value` lines of a settings file's text, names of ours only.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| k.starts_with("VICTORY_") && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .collect()
}

/// The start's line about what the settings file set (`apps/victory`
/// reads it before logging starts).
pub fn log_saved(file: &std::path::Path, applied: &[String]) {
    tracing::info!(file = %file.display(), applied = ?applied, "settings saved by the F1 menu, for what the environment did not name");
}

/// Whether a change of `item` shows at once.
fn live(item: &Item) -> bool {
    match item.kind {
        Kind::Dlss | Kind::Preset => crate::streamline::dlss_live(),
        Kind::Framegen => crate::streamline::framegen_live(),
        Kind::Counter => true,
    }
}

/// Keys pressed, gathered on a thread of their own every 10 ms: a frame
/// lasts 100 ms and more here, and a short press would fall between two.
fn keys() -> &'static Mutex<Vec<u16>> {
    static KEYS: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let _ = std::thread::Builder::new().name("settings menu keys".into()).spawn(|| {
            const WATCHED: [u16; 8] = [VK_F1, VK_F3, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE];
            let mut was = [false; WATCHED.len()];
            loop {
                std::thread::sleep(Duration::from_millis(10));
                let mut process = 0;
                // SAFETY: plain queries; room for the answer.
                unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
                let ours = process == std::process::id();
                for (i, &vk) in WATCHED.iter().enumerate() {
                    // SAFETY: a plain query.
                    let down = ours && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
                    if down && !was[i] {
                        keys().lock().unwrap_or_else(|e| e.into_inner()).push(vk);
                    }
                    was[i] = down;
                }
            }
        });
        Mutex::new(Vec::new())
    })
}

/// The box's size in pixels.
const fn size(scale: u32) -> (u32, u32) {
    ((COLUMNS * CELL.0 + 2 * RIM) * scale, (LINES * CELL.1 + 2 * RIM) * scale)
}

fn lit(lines: &[String], x: u32, y: u32) -> bool {
    let (Some(x), Some(y)) = (x.checked_sub(RIM), y.checked_sub(RIM)) else {
        return false;
    };
    if x % CELL.0 >= GLYPH.0 || y % CELL.1 >= GLYPH.1 || x / CELL.0 >= COLUMNS {
        return false;
    }
    let Some(&c) = lines.get((y / CELL.1) as usize).and_then(|l| l.as_bytes().get((x / CELL.0) as usize)) else {
        return false;
    };
    (glyph(c.to_ascii_uppercase())[(y % CELL.1) as usize] >> (GLYPH.0 - 1 - x % CELL.0)) & 1 != 0
}

/// The box's pixels, rows `pitch` bytes apart.
fn painted(lines: &[String], scale: u32, colours: [&[u8]; 2], pitch: usize) -> Vec<u8> {
    let (width, height) = size(scale);
    let bytes = colours[0].len();
    let mut out = vec![0; pitch * height as usize];
    for y in 0..height / scale {
        let top = pitch * (y * scale) as usize;
        for x in 0..width / scale {
            let colour = colours[usize::from(lit(lines, x, y))];
            for i in 0..scale {
                let at = top + (x * scale + i) as usize * bytes;
                out[at..at + bytes].copy_from_slice(colour);
            }
        }
        for i in 1..scale as usize {
            out.copy_within(top..top + pitch, top + i * pitch);
        }
    }
    out
}

/// The buffers the box is copied from, made at the menu's first showing.
struct Buffers {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    ring: Vec<(ID3D12Resource, *mut u8)>,
    at: usize,
}

// SAFETY: free-threaded resources; their memory is written under the
// presenter's lock only.
unsafe impl Send for Buffers {}

/// The menu of a presenter.
pub(crate) struct Menu {
    /// The values chosen, by item (as at start until changed).
    values: Vec<String>,
    /// The values at start.
    started: Vec<String>,
    /// The line picked: an item, or an action after them.
    at: usize,
    note: String,
    /// The box's text changed since it was last written.
    changed: bool,
    buffers: Option<Buffers>,
    failed: bool,
    /// Where changes are saved (none: nowhere, as in the tests).
    file: Option<std::path::PathBuf>,
}

impl Menu {
    pub(crate) fn new() -> Menu {
        // Start the key thread now: F1 must be seen while the menu is closed.
        let _ = keys();
        let values: Vec<String> = ITEMS.iter().map(|i| normal(i, &get(i.var))).collect();
        Menu {
            started: values.clone(),
            values,
            at: 0,
            note: String::new(),
            changed: true,
            buffers: None,
            failed: false,
            file: settings_file(),
        }
    }

    fn open() -> bool {
        crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
    }

    fn rows() -> usize {
        ITEMS.len() + ACTIONS.len()
    }

    fn lines(&self) -> Vec<String> {
        let mut out = vec![
            "SETTINGS                    F1 OR ESC CLOSES".to_owned(),
            "UP/DOWN PICK  LEFT/RIGHT CHANGE  ENTER DOES IT".to_owned(),
            String::new(),
        ];
        for row in 0..Self::rows() {
            let cursor = if row == self.at { '>' } else { ' ' };
            let line = if let Some(item) = ITEMS.get(row) {
                let value = &self.values[row];
                let shown = item.values.iter().find(|(v, _)| v == value).map_or_else(|| value.to_ascii_uppercase(), |(_, l)| (*l).to_owned());
                let when = if live(item) { "LIVE" } else { "NEXT START" };
                let mark = if *value != self.started[row] { "*" } else { " " };
                format!("{cursor} {:<22}< {shown} >{mark} {when}", item.label)
            } else {
                format!("{cursor} {}", ACTIONS[row - ITEMS.len()])
            };
            out.push(line.chars().take(COLUMNS as usize).collect());
        }
        while out.len() < 3 + ROWS {
            out.push(String::new());
        }
        out.push(String::new());
        let about = match ITEMS.get(self.at) {
            Some(item) => item.about,
            None if self.at == ITEMS.len() + FORGET => ["REMOVES VICTORY-SETTINGS.TXT BESIDE VICTORY.EXE:", "THE NEXT START HAS THE BUILD DEFAULTS.", ""],
            None => [""; 3],
        };
        out.extend(about.iter().map(|l| (*l).to_owned()));
        out.push(if self.note.is_empty() { "* CHANGED. SAVED BESIDE VICTORY.EXE AT ONCE".to_owned() } else { self.note.clone() });
        out
    }

    /// Changes item `i` by `step` (+1 / -1) through its values, applies it
    /// if it is live and saves it.
    fn change(&mut self, i: usize, step: isize) {
        let item = &ITEMS[i];
        let n = item.values.len() as isize;
        let now = item.values.iter().position(|(v, _)| *v == self.values[i]).map_or(-1, |x| x as isize);
        let next = if now < 0 { if step > 0 { 0 } else { n - 1 } } else { (now + step).rem_euclid(n) };
        self.values[i] = item.values[next as usize].0.to_owned();
        let live = live(item);
        if live {
            self.apply_live(i);
        }
        let saved = self.save();
        self.note = match (saved, live) {
            (Some(true), true) => "ON NOW, AND SAVED FOR THE NEXT START",
            (Some(true), false) => "SAVED: APPLIES AT THE NEXT START",
            (Some(false), true) => "ON NOW, BUT COULD NOT SAVE THE SETTINGS FILE",
            (Some(false), false) => "COULD NOT SAVE THE SETTINGS FILE",
            (None, true) => "ON NOW",
            (None, false) => "NO FOLDER FOR THE SETTINGS FILE",
        }
        .to_owned();
    }

    /// A setting that this run can change while the title runs.
    fn apply_live(&self, i: usize) {
        let value = self.values[i].as_str();
        match ITEMS[i].kind {
            Kind::Dlss => crate::streamline::set_dlss(value == "1"),
            Kind::Preset => crate::streamline::set_preset((!value.is_empty()).then_some(value)),
            Kind::Framegen => crate::streamline::set_framegen(if value == "1" { 2 } else { 0 }),
            Kind::Counter => crate::fpsbox::set_mode(match value {
                "fps" => crate::fpsbox::Mode::Rate,
                "1" => crate::fpsbox::Mode::All,
                _ => crate::fpsbox::Mode::Off,
            }),
        }
    }

    /// Writes the values changed from the start's over those in the
    /// settings file: whether it was written (none: no file to write).
    fn save(&mut self) -> Option<bool> {
        let path = self.file.clone()?;
        let mut kept = parse(&std::fs::read_to_string(&path).unwrap_or_default());
        for (i, item) in ITEMS.iter().enumerate() {
            if self.values[i] == self.started[i] {
                continue;
            }
            kept.retain(|(k, _)| k != item.var);
            kept.push((item.var.to_owned(), self.values[i].clone()));
        }
        let mut text = String::from(
            "# Saved by the F1 menu. Read at every start for the switches the environment does not name\r\n# (an empty value: not set). VICTORY_SETTINGS=0 skips this file.\r\n",
        );
        for (k, v) in &kept {
            text.push_str(&format!("{k}={v}\r\n"));
        }
        match std::fs::write(&path, text) {
            Ok(()) => {
                tracing::info!(path = %path.display(), "settings menu: saved");
                Some(true)
            }
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "settings menu: not saved");
                Some(false)
            }
        }
    }

    fn forget(&mut self) {
        let removed = self.file.as_ref().map(std::fs::remove_file);
        self.note = match removed {
            Some(Ok(())) => "FORGOTTEN: BUILD DEFAULTS AT THE NEXT START",
            Some(Err(_)) => "NOTHING SAVED TO FORGET",
            None => "NO FOLDER FOR THE SETTINGS FILE",
        }
        .to_owned();
        // What this run has stays; changes from here on are saved again.
        self.started = self.values.clone();
    }

    /// A frame was presented: the keys pressed since the last one.
    pub(crate) fn frame(&mut self) {
        let pressed = std::mem::take(&mut *keys().lock().unwrap_or_else(|e| e.into_inner()));
        for vk in pressed {
            self.key(vk);
        }
    }

    fn key(&mut self, vk: u16) {
        let open = Self::open();
        if vk == VK_F3 {
            if let Some(i) = ITEMS.iter().position(|i| i.kind == Kind::Counter) {
                self.change(i, 1);
                if !open {
                    self.note.clear();
                }
            }
            self.changed = true;
            return;
        }
        if vk == VK_F1 || (open && vk == VK_ESCAPE) {
            crate::SETTINGS_MENU_OPEN.store(!open && vk == VK_F1, Ordering::Relaxed);
            tracing::info!(open = !open && vk == VK_F1, "settings menu");
            self.note.clear();
            self.changed = true;
            return;
        }
        if !open {
            return;
        }
        let n = Self::rows();
        match vk {
            VK_UP => self.at = (self.at + n - 1) % n,
            VK_DOWN => self.at = (self.at + 1) % n,
            VK_LEFT if self.at < ITEMS.len() => self.change(self.at, -1),
            VK_RIGHT | VK_RETURN if self.at < ITEMS.len() => self.change(self.at, 1),
            VK_RETURN if self.at == ITEMS.len() + FORGET => self.forget(),
            VK_RETURN => crate::SETTINGS_MENU_OPEN.store(false, Ordering::Relaxed),
            _ => {}
        }
        self.changed = true;
    }

    /// Records the copy of the box onto `back` (a copy's destination in
    /// `list`), if the menu is shown.
    pub(crate) fn draw(&mut self, host: &crate::host::Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, (width, height, format): (u32, u32, DXGI_FORMAT)) {
        if self.failed || !Self::open() {
            return;
        }
        // Two dots a pixel at 1080 lines, four at 2160.
        let scale = (height / 540).max(1);
        let (w, h) = size(scale);
        if w > width || h > height {
            return;
        }
        let Some(pixel) = colours(format) else { return };
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            // A present in the air may read the old ones: never let go
            // (this happens when the window changes).
            std::mem::forget(self.buffers.take());
            let pitch = (w * pixel[0].len() as u32).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
            let bytes = u64::from(pitch) * u64::from(h);
            let ring = (0..RING).map(|_| host.shared_buffer(bytes)).collect::<Option<Vec<_>>>();
            let Some(ring) = ring else {
                tracing::warn!(bytes, "settings menu: no buffers for its box; not shown this run");
                self.failed = true;
                return;
            };
            self.buffers = Some(Buffers { format, scale, pitch, ring, at: 0 });
            self.changed = true;
        }
        let lines = std::mem::take(&mut self.changed).then(|| self.lines());
        let Some(buffers) = &mut self.buffers else { return };
        if let Some(lines) = lines {
            let picture = painted(&lines, scale, pixel, buffers.pitch as usize);
            buffers.at = (buffers.at + 1) % RING;
            // SAFETY: a mapped buffer of the picture's size, which the card
            // last read `RING` changes ago.
            unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), buffers.ring[buffers.at].1, picture.len()) };
        }
        let (x, y) = ((width - w) / 2, (height - h) / 2);
        // SAFETY: an open list; the back buffer is a copy's destination in
        // it and the box lies inside it; our buffer holds `pitch * h` bytes
        // and is kept for as long as the process runs.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffers.ring[buffers.at].0),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: buffers.pitch },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.CopyTextureRegion(&to, x, y, 0, &from, None);
        }
    }

    /// Whether [`Menu::draw`] has anything to draw.
    pub(crate) fn shown(&self) -> bool {
        !self.failed && Self::open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(file: Option<std::path::PathBuf>) -> Menu {
        let values: Vec<String> = ITEMS.iter().map(|_| String::new()).collect();
        Menu { started: values.clone(), values, at: 0, note: String::new(), changed: false, buffers: None, failed: false, file }
    }

    #[test]
    fn every_line_fits_and_every_character_has_a_picture() {
        let mut menu = menu(None);
        let notes = [
            "",
            "ON NOW, AND SAVED FOR THE NEXT START",
            "SAVED: APPLIES AT THE NEXT START",
            "ON NOW, BUT COULD NOT SAVE THE SETTINGS FILE",
            "NO FOLDER FOR THE SETTINGS FILE",
            "FORGOTTEN: BUILD DEFAULTS AT THE NEXT START",
            "NOTHING SAVED TO FORGET",
        ];
        for note in notes {
            note.clone_into(&mut menu.note);
            for at in 0..Menu::rows() {
                menu.at = at;
                for i in 0..ITEMS.len() {
                    for (v, _) in ITEMS[i].values {
                        (*v).clone_into(&mut menu.values[i]);
                        let lines = menu.lines();
                        assert_eq!(lines.len(), LINES as usize);
                        for line in &lines {
                            assert!(line.len() <= COLUMNS as usize, "{line}");
                            for c in line.bytes() {
                                assert_ne!(glyph(c.to_ascii_uppercase()), glyph(b'#'), "{line}: {}", c as char);
                            }
                        }
                    }
                }
            }
        }
        for item in ITEMS {
            for line in item.about {
                assert!(line.len() <= COLUMNS as usize && line.bytes().all(|c| glyph(c) != glyph(b'#')), "{line}");
            }
        }
    }

    #[test]
    fn values_cycle_both_ways_and_unknown_ones_are_normal() {
        let mut menu = menu(None);
        let n = ITEMS[1].values.len();
        for _ in 0..n {
            menu.change(1, 1);
        }
        assert_eq!(menu.values[1], ITEMS[1].values[0].0);
        menu.change(1, -1);
        assert_eq!(menu.values[1], ITEMS[1].values[n - 1].0);
        assert_eq!(normal(&ITEMS[0], " 1 "), "1");
        assert_eq!(normal(&ITEMS[0], "0"), "");
        assert_eq!(normal(&ITEMS[3], "all"), "1");
        assert_eq!(normal(&ITEMS[1], "Default"), "");
        assert_eq!(normal(&ITEMS[1], "K"), "k");
    }

    #[test]
    fn a_change_is_saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("victory-menu-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(FILE);
        std::fs::write(&file, "# mine\r\nVICTORY_OTHER=7\r\nVICTORY_DLSS=1\r\nnot a line\r\n").unwrap();
        let mut menu = menu(Some(file.clone()));
        // A change is written; the file's other lines are kept.
        menu.change(2, 1);
        assert_eq!(menu.note, "SAVED: APPLIES AT THE NEXT START");
        let read = parse(&std::fs::read_to_string(&file).unwrap());
        assert!(read.contains(&("VICTORY_OTHER".to_owned(), "7".to_owned())), "{read:?}");
        assert!(read.contains(&("VICTORY_FRAMEGEN".to_owned(), "1".to_owned())), "{read:?}");
        assert!(read.contains(&("VICTORY_DLSS".to_owned(), "1".to_owned())), "{read:?}");
        menu.forget();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(parse("VICTORY_A = b # c\nVICTORY B=1\nOTHER=1\n=\n"), vec![("VICTORY_A".to_owned(), "b".to_owned())]);
    }
}
