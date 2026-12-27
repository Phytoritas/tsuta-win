//! The Windows colour pickers and the frames follow the same resolved theme as the bar.

mod registry;

use super::personal::{self, Result};
use super::{Engines, News};
use crate::settings::ThemeChoice;
use crate::state::State;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use tsuta_shell::WindowId;
use tsuta_shell::windows::colours::{Frame, Frames, Scheme};
use tsuta_ui::geometry::Color;
use tsuta_ui::theme::{DESK_DARK, DESK_LIGHT, Desk};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Theme {
    dark: bool,
    follow: bool,
}

/// Windows COLORREF, and the byte order of one shade in AccentPalette.
fn colour(rgb: Color) -> u32 {
    let byte = |channel: f32| (channel * 255.0).round() as u8;
    u32::from_le_bytes([byte(rgb.r), byte(rgb.g), byte(rgb.b), 0])
}

impl Theme {
    fn desk(self) -> &'static Desk {
        if self.dark { &DESK_DARK } else { &DESK_LIGHT }
    }

    /// WinUI fills use Light 2 / Dark 1. Links use Light 3 / Dark 2.
    fn shades(self) -> [u32; 7] {
        let desk = self.desk();
        let (white, black) = (Color::rgb(0xffffff), Color::rgb(0));
        // An app can keep its own light or dark theme. Keep both ends close to the Trellis accents.
        let (mint, green) = (DESK_DARK.accent, DESK_LIGHT.accent);
        let light = if self.dark { mint.mix(white, 0.04) } else { mint };
        [
            mint.mix(white, 0.12),
            light,
            desk.accent.mix(light, 0.5),
            desk.accent,
            if self.dark { desk.chosen } else { green.mix(black, 0.02) },
            green.mix(black, 0.08),
            green.mix(black, 0.25),
        ]
        .map(colour)
    }

    fn frames(self) -> Scheme {
        let desk = self.desk();
        let glass = desk.ground.mix(desk.glass_list, desk.glass_list.a);
        let frame = |front: bool| {
            let tint = if front { glass.mix(desk.accent, 0.065) } else { desk.ground };
            Frame {
                caption: colour(tint),
                text: colour(if front { desk.ink } else { desk.ink_soft }),
                border: colour(tint.mix(desk.rim, if front { 0.40 } else { desk.rim.a })),
            }
        };
        Scheme { dark: self.dark, front: frame(true), back: frame(false) }
    }
}

fn high_contrast() -> bool {
    let mut info = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let read =
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, info.cbSize, Some((&raw mut info).cast()), Default::default()) };
    read.is_err() || info.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn restore(home: &Path) -> Result<()> {
    let frames = Frames::restore(home);
    registry::sync(home, None)?;
    Ok(frames?)
}

fn change(home: &Path, theme: Option<Theme>) -> Result<Option<Frames>> {
    let Some(theme) = theme else {
        restore(home)?;
        return Ok(None);
    };
    let result = registry::sync(home, Some(theme)).and_then(|()| Ok(Frames::apply(home, theme.frames())?));
    if result.is_err() {
        restore(home)?;
    }
    result.map(Some)
}

pub fn forget_colours(home: &Path, trial: bool) -> bool {
    if !personal::allowed(!trial) {
        return true;
    }
    let off = personal::switch_off(home, "windows_colours").is_ok();
    restore(home).is_ok() && off
}

/// For the colours example. No names or titles of open windows are read out.
pub fn show_colours() -> Result<()> {
    registry::show()
}

pub fn try_colours(home: &Path, dark: Option<bool>) -> Result<usize> {
    if !personal::allowed(true) || dark.is_some() && high_contrast() {
        return Err("Windows colours are unavailable".into());
    }
    let frames = change(home, dark.map(|dark| Theme { dark, follow: false }))?;
    Ok(frames.map_or(0, |frames| frames.count()))
}

#[derive(Default)]
pub(super) struct Colours {
    ready: bool,
    recover: bool,
    theme: Option<Theme>,
    number: usize,
    /// What still waits behind other work is not done any more after a newer wish.
    latest: Arc<AtomicUsize>,
    frames: Arc<Mutex<Option<Frames>>>,
    pub(super) stay: bool,
}

impl Colours {
    pub(super) fn new(home: &Path, real: bool) -> Self {
        let recover = personal::allowed(real) && (home.join(registry::FILE).exists() || Frames::pending(home));
        Self { recover, ..Default::default() }
    }
}

impl Engines {
    pub(super) fn start_colours(&mut self, state: &State) {
        self.colours.ready = personal::allowed(self.keeps_room);
        self.follow_colours(state);
        // The bar can be visible before its first colour change. The same
        // FIFO runs this hint after applying or restoring the user's choice.
        if !tsuta_shell::desktop::active()
            && crate::host::Only::returning_now(&self.home)
            && let Some(done) = crate::settings_visit::colours_ready()
        {
            if self.colours.number == 0 {
                // Nothing queued, e.g. in high contrast or a trial.
                done();
            } else {
                self.run(done);
            }
        }
    }

    pub(super) fn follow_colours(&mut self, state: &State) {
        if !self.colours.ready {
            return;
        }
        let theme = (state.settings.windows_colours && !high_contrast())
            .then_some(Theme { dark: state.dark, follow: state.settings.theme == ThemeChoice::Follow });
        self.set_colours(theme);
    }

    /// Gives the colours back at the end. Other work can wait for a slow drive, so this does not queue behind it.
    pub(super) fn end_colours(&mut self) -> Option<Receiver<()>> {
        self.colours.ready = false;
        if self.colours.stay || self.colours.theme.take().is_none() && !self.colours.recover {
            return None;
        }
        self.colours.latest.fetch_add(1, Ordering::Relaxed);
        if let Some(windows) = self.shell.windows() {
            windows.watch_frames(None);
        }
        let (done, wait) = channel();
        let (frames, home) = (self.colours.frames.clone(), self.home.clone());
        let give_back = move || {
            let mut current = frames.lock().unwrap_or_else(PoisonError::into_inner);
            *current = None;
            let _ = change(&home, None);
            let _ = done.send(());
        };
        std::thread::Builder::new().name("colours".to_owned()).spawn(give_back).ok()?;
        Some(wait)
    }

    pub(super) fn failed_colours(&self, number: usize) -> bool {
        self.colours.number == number
    }

    fn set_colours(&mut self, theme: Option<Theme>) {
        // Our own broadcast comes back through the bar. Do nothing for an unchanged scheme.
        if !std::mem::take(&mut self.colours.recover) && self.colours.theme == theme {
            return;
        }
        self.colours.number += 1;
        let number = self.colours.number;
        let latest = self.colours.latest.clone();
        latest.store(number, Ordering::Relaxed);
        let frames = self.colours.frames.clone();
        let post = self.post.clone();
        let home = self.home.clone();
        self.colours.theme = theme;
        if let Some(windows) = self.shell.windows() {
            let (frames, post, queue) = (frames.clone(), post.clone(), self.errands.clone());
            let tell = move |id: WindowId| {
                let (frames, post) = (frames.clone(), post.clone());
                let _ = queue.send(Box::new(move || {
                    let mut current = frames.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(active) = current.as_mut()
                        && active.changed(id).is_err()
                    {
                        *current = None;
                        post.put(News::ColoursFailed(number));
                    }
                }));
            };
            windows.watch_frames(theme.map(|_| Box::new(tell) as _));
        }
        self.run(move || {
            let mut current = frames.lock().unwrap_or_else(PoisonError::into_inner);
            if latest.load(Ordering::Relaxed) != number {
                return;
            }
            *current = None;
            match change(&home, theme) {
                Ok(next) => *current = next,
                Err(_) => post.put(News::ColoursFailed(number)),
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(colour: u32) -> f64 {
        let [red, green, blue, _] = colour.to_le_bytes();
        let light = |byte: u8| {
            let c = f64::from(byte) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * light(red) + 0.7152 * light(green) + 0.0722 * light(blue)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn winui_fills_and_links_stay_close_to_the_active_accent() {
        for dark in [false, true] {
            let theme = Theme { dark, follow: false };
            let shades = theme.shades();
            let (fill, link) = if dark { (1, 0) } else { (4, 5) };
            let accent = colour(theme.desk().accent).to_le_bytes();
            for (index, limit) in [(fill, 5), (link, 14)] {
                assert!(shades[index].to_le_bytes().into_iter().zip(accent).all(|(a, b)| a.abs_diff(b) <= limit));
            }
        }
    }

    #[test]
    fn buttons_and_captions_keep_their_contrast_in_both_themes() {
        for dark in [false, true] {
            let theme = Theme { dark, follow: false };
            let shades = theme.shades();
            assert!(shades.windows(2).all(|pair| luminance(pair[0]) > luminance(pair[1])));
            assert!(contrast(shades[1], 0) >= 4.5 && contrast(shades[4], 0xffffff) >= 4.5);
            for (desk, link, fill) in [(DESK_LIGHT, shades[5], shades[4]), (DESK_DARK, shades[0], shades[1])] {
                for background in [desk.ground, desk.sheet] {
                    assert!(contrast(link, colour(background)) >= 4.5);
                    assert!(contrast(fill, colour(background)) >= 3.0);
                }
            }
            let scheme = theme.frames();
            assert_ne!(scheme.front.border, scheme.back.border);
            assert_ne!(scheme.front.caption, scheme.back.caption);
            for frame in [scheme.front, scheme.back] {
                assert!(contrast(frame.text, frame.caption) >= 4.5);
            }
        }
    }
}
