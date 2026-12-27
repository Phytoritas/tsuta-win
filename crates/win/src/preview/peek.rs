//! A temporary view of one window. The original keeps its focus, Z order and show state.
use super::*;
use tsuta_shell::WindowId;
use tsuta_ui::layers::Stage;

#[derive(Default)]
pub(crate) struct Peek {
    picture: Option<Thumbnail>,
    visible: bool,
}

/// Clip against this screen in physical pixels, not the scale of the bar on the other screen.
fn clipped(frame: Pixels, free: Pixels) -> Option<(Pixels, Pixels)> {
    let seen = frame.shared(&free);
    (!seen.is_empty()).then(|| (seen.moved(-free.left, -free.top), seen.moved(-frame.left, -frame.top)))
}

fn live(host: WindowId, window: WindowId, frame: Pixels, seen: Pixels, destination: Pixels) -> Option<Thumbnail> {
    let picture = Thumbnail::new(host, window).ok()?;
    let (w, h) = picture.size().ok()?;
    if w < 16 || h < 16 || destination.is_empty() {
        return None;
    }
    let x = |v: i32| (f64::from(v) * f64::from(w) / f64::from(frame.width())).round() as i32;
    let y = |v: i32| (f64::from(v) * f64::from(h) / f64::from(frame.height())).round() as i32;
    let source = Pixels { left: x(seen.left), top: y(seen.top), right: x(seen.right), bottom: y(seen.bottom) };
    if source.is_empty() {
        return None;
    }
    picture.place_part(destination, source, 1.0).ok()?;
    Some(picture)
}

fn mark(stage: &Stage, at: Rect, desk: &tsuta_ui::theme::Desk) {
    let edge = stage.outline(at.w, at.h, ROW_RADIUS, 2.5, desk.accent);
    edge.move_to(Point { x: at.x, y: at.y }, Motion::AT_ONCE);
    stage.above.add(&edge);
}

impl Peek {
    fn reveal(&mut self, cx: &mut Cx) {
        self.picture = None;
        cx.stage.clear();
        let Part::Peek { window, monitor, frame, minimized } = cx.part else { return };
        let Some(screen) = cx.state.tidying.monitors.iter().find(|m| m.handle == monitor) else { return };
        if cx.state.tidying.sharing || monitor != cx.room.monitor {
            return;
        }
        let free = cx.room.free();
        let scale = cx.scale;
        let pixel = |v: f32| (v * scale).round() as i32;
        let pixels = Pixels::new(screen.area.left + pixel(free.x), screen.area.top + pixel(free.y), pixel(free.w), pixel(free.h));
        let Some((area, source)) = clipped(frame, pixels) else { return };
        let units = |v: i32| v as f32 / scale;
        let at = Rect::new(units(area.left), units(area.top), units(area.width()), units(area.height()));
        if at.w < 12.0 || at.h < 12.0 {
            return;
        }

        // Composition shapes need no monitor-sized bitmap or extra rendering loop.
        let desk = cx.desk;
        let shade = cx.stage.plate(free.w, free.h, 0.0, desk.ground.alpha(0.38));
        cx.stage.above.add(&shade);
        mark(cx.stage, at, desk);
        if !minimized && cx.window.0 != 0 {
            self.picture = live(cx.window, window, frame, source, area.inset(pixel(3.0)));
        }
        if self.picture.is_none() && at.w > 80.0 && at.h > 42.0 {
            let name = cx.view.state.title(window);
            let style = parts::strong().aligned(Align::Center);
            let width = (cx.canvas.width(name, style) + 36.0).clamp(68.0, 380.0).min(at.w - 12.0);
            let tag = at.centered(width, 32.0);
            let label = cx.stage.painted(cx.canvas, width, tag.h, |canvas| {
                let area = Rect::new(0.0, 0.0, width, tag.h);
                canvas.round(area, ROW_RADIUS, desk.ground);
                canvas.text(name, area.inset(10.0, 0.0), style, desk.ink);
            });
            label.move_to(Point { x: tag.x, y: tag.y }, Motion::AT_ONCE);
            cx.stage.above.add(&label);
        }
    }
}

impl Panel for Peek {
    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        room.free()
    }

    fn manners(&self) -> Manners {
        Manners { through: true, under_bar: true, ..Manners::QUIET }
    }

    fn holds(&self, _: Point) -> bool {
        false
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.visible = true;
        self.reveal(cx);
    }

    fn layers(&mut self, cx: &mut Cx) {
        if self.visible {
            self.reveal(cx);
        }
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.visible = false;
        self.picture = None;
        cx.stage.clear();
        Duration::ZERO
    }

    fn paint(&mut self, _: &mut Canvas, _: Rect, _: &View) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_origin_and_reserved_top_edge_crop_instead_of_squashing_the_source() {
        let free = Pixels::new(-3840, -220, 3840, 2100);
        let frame = Pixels::new(-3940, -250, 1280, 960);
        assert_eq!(clipped(frame, free), Some((Pixels::new(0, 0, 1180, 930), Pixels::new(100, 30, 1180, 930))));
        assert_eq!(clipped(Pixels::new(0, -200, 500, 280), free), None);
        assert_eq!(clipped(free, free), Some((Pixels::new(0, 0, 3840, 2100), Pixels::new(0, 0, 3840, 2100))));
    }
}
