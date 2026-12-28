//! Paint the frozen frame at 1:1. Only the lettering follows the monitor scale.

use super::{Mode, Tool, frame::Frame, targets::Targets, words};
use crate::{Monitor, Rect, pixels};
use std::cell::Cell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{Owned, Result, w};

pub(super) struct View {
    pub frame: Frame,
    pub cancelled: Cell<bool>,
    pub failed: Cell<bool>,
    pub targets: Targets,
    pub mode: Cell<Mode>,
    area: Cell<Option<Rect>>,
    label: Cell<Label>,
}

impl View {
    pub fn new(bounds: Rect, at: POINT, mode: Mode) -> Result<Self> {
        let frame = Frame::freeze(bounds)?;
        let targets = Targets::new(bounds);
        Ok(Self {
            frame,
            cancelled: Cell::default(),
            failed: Cell::default(),
            area: Cell::new(targets.selected(mode, None, at)),
            label: Cell::new(Label::at(&targets.screens, bounds, at, false)),
            mode: Cell::new(mode),
            targets,
        })
    }

    pub fn tool(&self, at: POINT) -> Option<Tool> {
        let bounds = self.targets.bounds;
        let hit = Rect::new(at.x - bounds.left, at.y - bounds.top, 1, 1);
        self.label.get().hit(hit)
    }

    pub fn change(&self, window: HWND, mode: Mode, down: Option<POINT>, at: POINT) {
        let area = self.targets.selected(mode, down, at);
        let sizing = mode == Mode::Area && area.is_some();
        let label = Label::at(&self.targets.screens, self.targets.bounds, at, sizing);
        let old_mode = self.mode.replace(mode);
        let previous = self.area.replace(area);
        let old = self.label.replace(label);
        if area == previous && label == old && mode == old_mode {
            return;
        }
        let dirty = |r: Rect| unsafe {
            let _ = InvalidateRect(Some(window), Some(&r.into()), false);
        };
        dirty(old.rect);
        dirty(label.rect);
        if area == previous {
            return;
        }
        // The common interior did not change. Do not repaint the whole desktop
        // when someone nudges the far corner of a large rectangle by one pixel.
        let common = area.zip(previous).map(|(a, b)| a.shared(&b).inset(1));
        for r in previous.into_iter().chain(area) {
            for strip in outside(r.inset(-1), common) {
                dirty(strip);
            }
        }
    }

    pub fn paint(&self, window: HWND) -> Result<()> {
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(window, &mut paint);
            let result = self.draw(dc, paint.rcPaint.into());
            let _ = EndPaint(window, &paint);
            result
        }
    }

    fn draw(&self, dc: HDC, dirty: Rect) -> Result<()> {
        if dc.is_invalid() {
            return Err(E_FAIL.into());
        }
        let area = self.area.get();
        let blend = BLENDFUNCTION {
            SourceConstantAlpha: 159,
            ..Default::default()
        };
        unsafe {
            let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
            let copy = |r: Rect| {
                BitBlt(
                    dc,
                    r.left,
                    r.top,
                    r.width(),
                    r.height(),
                    Some(self.frame.dc()),
                    r.left,
                    r.top,
                    SRCCOPY,
                )
            };
            let _ = SetDCBrushColor(dc, GROUND);
            for r in outside(dirty, area) {
                FillRect(dc, &r.into(), brush);
                let shaded = AlphaBlend(
                    dc,
                    r.left,
                    r.top,
                    r.width(),
                    r.height(),
                    self.frame.dc(),
                    r.left,
                    r.top,
                    r.width(),
                    r.height(),
                    blend,
                );
                // A display driver may allow a plain copy but not blending.
                if !shaded.as_bool() {
                    copy(r)?;
                }
            }
            if let Some(area) = area {
                let part = area.shared(&dirty);
                if !part.is_empty() {
                    copy(part)?;
                }
                FrameRect(dc, &area.inset(-1).into(), brush);
                let _ = SetDCBrushColor(dc, ACCENT);
                FrameRect(dc, &area.into(), brush);
            }
            let label = self.label.get();
            if !label.rect.shared(&dirty).is_empty() {
                label.draw(dc, brush, self.mode.get(), area);
            }
        }
        Ok(())
    }
}

// Disjoint strips around the intersection, shared by painting and invalidation.
fn outside(whole: Rect, part: Option<Rect>) -> impl Iterator<Item = Rect> {
    let r = part.map(|r| whole.shared(&r)).filter(|r| !r.is_empty());
    let strips = match r {
        Some(r) => [
            Rect {
                bottom: r.top,
                ..whole
            },
            Rect {
                top: r.bottom,
                ..whole
            },
            Rect {
                left: whole.left,
                right: r.left,
                ..r
            },
            Rect {
                left: r.right,
                right: whole.right,
                ..r
            },
        ],
        None => [whole, Rect::default(), Rect::default(), Rect::default()],
    };
    strips.into_iter().filter(|r| !r.is_empty())
}

// Trellis DARK ground, ink and accent, in GDI's BGR byte order.
const GROUND: COLORREF = COLORREF(0x27210b);
const INK: COLORREF = COLORREF(0xf7faf4);
const ACCENT: COLORREF = COLORREF(0xb1e893);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Label {
    rect: Rect,
    dpi: u32,
}

impl Label {
    fn at(screens: &[Monitor], bounds: Rect, at: POINT, sizing: bool) -> Self {
        let point = Rect::new(at.x, at.y, 1, 1);
        let (screen, dpi) = screens
            .iter()
            .find(|screen| screen.area.contains(&point))
            .map_or((bounds, 96), |m| (m.area, m.dpi));
        let px = |n| pixels(n, dpi);
        let area = if sizing {
            let (width, height, gap) = (px(144), px(30), px(18));
            let x = if at.x + gap + width > screen.right {
                at.x - gap - width
            } else {
                at.x + gap
            };
            let y = if at.y + gap + height > screen.bottom {
                at.y - gap - height
            } else {
                at.y + gap
            };
            Rect::new(x, y, width, height)
        } else {
            let width = px(568).min(screen.width());
            Rect::new(
                screen.left + (screen.width() - width) / 2,
                screen.top + px(32),
                width,
                px(44),
            )
        };
        Self {
            rect: area.kept_in(&screen).moved(-bounds.left, -bounds.top),
            dpi,
        }
    }

    fn slots(&self) -> [(Tool, Rect); 5] {
        let inside = self.rect.inset(pixels(5, self.dpi));
        let x = |share| inside.left + inside.width() * share / 100;
        let slot = |a, b| Rect {
            left: x(a),
            right: x(b),
            ..inside
        };
        [
            (Tool::Switch(Mode::Area), slot(0, 17)),
            (Tool::Switch(Mode::Window), slot(17, 37)),
            (Tool::Switch(Mode::Screen), slot(37, 57)),
            (Tool::Hint, slot(57, 84)),
            (Tool::Cancel, slot(84, 100)),
        ]
    }

    fn hit(&self, point: Rect) -> Option<Tool> {
        if !self.rect.contains(&point) {
            return None;
        }
        Some(
            self.slots()
                .into_iter()
                .find(|(_, r)| r.contains(&point))
                .map_or(Tool::Hint, |(tool, _)| tool),
        )
    }

    fn draw(&self, dc: HDC, brush: HBRUSH, mode: Mode, area: Option<Rect>) {
        unsafe {
            let old_brush = SelectObject(dc, brush.into());
            let old_pen = SelectObject(dc, GetStockObject(DC_PEN));
            let pill = |r: Rect, fill| {
                let _ = SetDCBrushColor(dc, fill);
                let _ = SetDCPenColor(dc, ACCENT);
                let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, r.height(), r.height());
            };
            pill(self.rect, GROUND);
            let font = Owned::new(CreateFontW(
                -pixels(15, self.dpi),
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Malgun Gothic"),
            ));
            let old = SelectObject(dc, (*font).into());
            SetBkMode(dc, TRANSPARENT);
            let text = |rect: Rect, ink, mut letters: Vec<u16>| {
                let mut rect: RECT = rect.into();
                let _ = SetTextColor(dc, ink);
                DrawTextW(
                    dc,
                    &mut letters,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            };
            if mode == Mode::Area
                && let Some(area) = area
            {
                let size = format!("{} × {} px", area.width(), area.height());
                text(self.rect, INK, size.encode_utf16().collect());
            } else {
                for (tool, slot) in self.slots() {
                    let active = tool == Tool::Switch(mode);
                    if active {
                        pill(slot, ACCENT);
                    }
                    let title = match tool {
                        Tool::Switch(Mode::Area) => words(w!("R  영역"), w!("R  Area")),
                        Tool::Switch(Mode::Window) => words(w!("W  창"), w!("W  Window")),
                        Tool::Switch(Mode::Screen) => words(w!("M  모니터"), w!("M  Monitor")),
                        Tool::Cancel => words(w!("Esc  취소"), w!("Esc  Cancel")),
                        Tool::Hint => match mode {
                            Mode::Area => words(w!("드래그하여 복사"), w!("Drag to copy")),
                            Mode::Window => words(w!("창을 클릭하여 복사"), w!("Click a window")),
                            Mode::Screen => {
                                words(w!("모니터를 클릭해 복사"), w!("Click a monitor"))
                            }
                        },
                    };
                    text(
                        slot,
                        if active { GROUND } else { INK },
                        title.as_wide().to_vec(),
                    );
                }
            }
            SelectObject(dc, old);
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_and_keys_choose_the_same_modes_and_never_confirm_a_copy() {
        let bar = Label {
            rect: Rect::new(190, 48, 852, 66),
            dpi: 144,
        };
        let slots = bar.slots();
        for (i, key) in b"RWM".iter().copied().enumerate() {
            let mode = Mode::key(WPARAM(key as usize)).unwrap();
            let rect = slots[i].1;
            let hit = Rect::new(rect.left + rect.width() / 2, rect.top + 5, 1, 1);
            assert_eq!(bar.hit(hit), Some(Tool::Switch(mode)));
        }
        assert_eq!(bar.hit(slots[3].1), Some(Tool::Hint));
        assert_eq!(bar.hit(slots[4].1), Some(Tool::Cancel));
        assert_eq!(bar.hit(Rect::new(12, 9, 1, 1)), None);
    }

    #[test]
    fn lettering_follows_dpi_at_both_outer_corners() {
        let screen = |left, dpi| Monitor {
            handle: 0,
            name: String::new(),
            area: Rect::new(left, -520, 3840, 2160),
            work: Rect::default(),
            dpi,
            primary: left == 0,
        };
        let screens = [screen(-3840, 144), screen(0, 96), screen(3840, 192)];
        let bounds = Rect::new(-3840, -520, 11520, 2160);
        for (i, at) in [
            POINT { x: -3840, y: -520 },
            POINT { x: 0, y: 0 },
            POINT { x: 7679, y: 1639 },
        ]
        .into_iter()
        .enumerate()
        {
            let label = Label::at(&screens, bounds, at, true);
            let area = label.rect.moved(bounds.left, bounds.top);
            assert!(screens[i].area.contains(&area));
            assert_eq!(area.width(), [216, 144, 288][i]);
            assert!(!area.contains(&Rect::new(at.x, at.y, 1, 1)));
        }
    }

    #[test]
    fn the_veil_and_border_only_change_the_preview() {
        // Both DCs are private, in-memory bitmaps built without a screen source.
        let frame = Frame::blank(None, 16, 16).unwrap();
        let preview = Frame::blank(None, 16, 16).unwrap();
        let bounds = Rect::new(0, 0, 16, 16);
        let source = COLORREF(0x85bdec);
        unsafe {
            let _ = SetDCBrushColor(frame.dc(), source);
            FillRect(
                frame.dc(),
                &bounds.into(),
                HBRUSH(GetStockObject(DC_BRUSH).0),
            );
        }
        let view = View {
            frame,
            targets: Targets::default(),
            mode: Cell::new(Mode::Area),
            area: Cell::new(Some(Rect::new(4, 4, 8, 8))),
            label: Cell::new(Label {
                rect: Rect::default(),
                dpi: 96,
            }),
            cancelled: Cell::default(),
            failed: Cell::default(),
        };
        view.draw(preview.dc(), bounds).unwrap();
        let pixel = |frame: &Frame, at| unsafe { GetPixel(frame.dc(), at, at) };
        let shade = pixel(&preview, 0);
        assert_ne!(shade, source);
        assert_ne!(shade, GROUND);
        assert_eq!(pixel(&preview, 3), GROUND);
        assert_eq!(pixel(&preview, 4), ACCENT);
        assert_eq!(pixel(&preview, 5), source);
        view.area.set(None);
        view.draw(preview.dc(), bounds).unwrap();
        for at in 0..16 {
            assert_eq!(pixel(&view.frame, at), source);
            assert_eq!(pixel(&preview, at), shade);
        }
    }
}
