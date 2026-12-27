mod engine;
mod subtitles;

use crate::frame::{Align, Color, Context, Event, Rect, Style, Tool, Ui, Weight, tr};
use engine::{Engine, Failure, Signal};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::*;

const OPEN: u64 = 1;
const ADD: u64 = 2;
const LIST: u64 = 3;
const SUBTITLES: u64 = 4;
const PIP: u64 = 5;
const BACK: u64 = 6;
const PLAY: u64 = 7;
const NEXT: u64 = 8;
const RATE: u64 = 9;
const VOLUME: u64 = 10;
const SEEK: u64 = 11;
const SCROLL: u64 = 12;
const SAVE: u64 = 13;
const TRACK: u64 = 100;
const SPEEDS: [f64; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2., 3.];

struct Player {
    engine: Option<Engine>,
    files: Vec<PathBuf>,
    index: usize,
    top: usize,
    list: bool,
    position: i64,
    duration: i64,
    speed: f64,
    volume: f64,
    cues: Vec<subtitles::Cue>,
    captions: std::collections::HashMap<usize, PathBuf>,
    captioned: bool,
    failure: Option<Failure>,
    error: String,
    seek: Rect,
    slider: Rect,
    previous: Option<RECT>,
    playing: bool,
    starting: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            engine: None,
            files: Vec::new(),
            index: 0,
            top: 0,
            list: false,
            position: 0,
            duration: 0,
            speed: 1.,
            volume: 1.,
            cues: Vec::new(),
            captions: Default::default(),
            captioned: true,
            failure: None,
            error: String::new(),
            seek: Rect::default(),
            slider: Rect::default(),
            previous: None,
            playing: false,
            starting: false,
        }
    }
}

pub fn open(args: &[OsString]) -> crate::Opening {
    let mut player = Player::default();
    player
        .add(args.iter().filter(|arg| !arg.to_string_lossy().starts_with('/')).map(PathBuf::from))
        .map_err(|e| e.to_string())?;
    player.list = player.files.len() > 1;
    Ok(Some(Box::new(player)))
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn clock(ms: i64) -> String {
    let s = ms / 1000;
    if s < 3600 { format!("{:02}:{:02}", s / 60, s % 60) } else { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) }
}

impl Player {
    fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> io::Result<()> {
        let first = self.files.len();
        let mut subtitle = None;
        for path in paths {
            let path = std::path::absolute(path)?;
            let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            if matches!(ext.as_str(), "srt" | "vtt") {
                subtitle = Some(path);
            } else if matches!(ext.as_str(), "m3u" | "m3u8") {
                let playlist = std::fs::read_to_string(&path)?;
                let parent = path.parent().unwrap_or(Path::new("."));
                for line in playlist.trim_start_matches('\u{feff}').lines().map(str::trim) {
                    if !line.is_empty() && !line.starts_with('#') {
                        self.files.push(parent.join(line));
                    }
                }
            } else {
                self.files.push(path);
            }
        }
        if let Some(path) = subtitle {
            let target = if self.files.len() > first { first } else { self.index };
            if self.files.len() == first {
                self.cues = subtitles::load(&path)?;
            }
            self.captions.insert(target, path);
            self.captioned = true;
        }
        Ok(())
    }

    fn start(&mut self, index: usize, hwnd: HWND) -> io::Result<()> {
        let Some(path) = self.files.get(index) else { return Ok(()) };
        self.index = index;
        self.position = 0;
        self.duration = 0;
        self.error.clear();
        self.failure = None;
        // Each track gets a fresh receiver. Late end notifications from a
        // previous source cannot skip a track the user just selected.
        self.engine = None;
        self.playing = false;
        self.cues = if let Some(file) = self.captions.get(&index) {
            subtitles::load(file)?
        } else {
            ["srt", "vtt"].into_iter().find_map(|ext| subtitles::load(&path.with_extension(ext)).ok()).unwrap_or_default()
        };
        match Engine::new(hwnd.0 as isize).and_then(|engine| {
            engine.volume(self.volume)?;
            engine.load(path)?;
            Ok(engine)
        }) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.starting = true;
            }
            Err(error) => self.fail(error.into()),
        }
        Ok(())
    }

    fn fail(&mut self, failure: Failure) {
        if self.starting
            && let Some(engine) = &self.engine
            && let Some(path) = self.files.get(self.index)
            && let Some(video) = engine.retry_video(path, &failure)
        {
            self.engine = Some(video);
            return;
        }
        self.starting = false;
        self.playing = false;
        self.failure = Some(failure);
        // Release any stale video surface. Play will try a fresh renderer.
        self.engine = None;
    }

    fn update(&mut self, hwnd: HWND) -> io::Result<()> {
        let Some(engine) = &self.engine else { return Ok(()) };
        let mut next = false;
        for signal in engine.signals.try_iter() {
            match signal {
                Signal::Source(source) => {
                    self.duration = engine::duration(&source);
                    if let Err(error) = engine.play(&source) {
                        self.fail(error.into());
                        return Ok(());
                    }
                }
                Signal::Opened => {
                    self.starting = false;
                    engine.rate(self.speed).map_err(io::Error::other)?;
                }
                Signal::Failed(failure) => {
                    self.fail(failure);
                    return Ok(());
                }
                Signal::Ended => next = true,
                Signal::State => {}
            }
        }
        let (position, duration) = engine.position();
        self.position = position;
        if duration > 0 {
            self.duration = duration;
        }
        self.playing = engine.playing();
        if next && self.index + 1 < self.files.len() {
            self.start(self.index + 1, hwnd)?;
        }
        Ok(())
    }

    fn pip(&mut self, cx: &Context) -> io::Result<()> {
        unsafe {
            let hwnd = cx.hwnd;
            if let Some(old) = self.previous {
                SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    old.left,
                    old.top,
                    old.right - old.left,
                    old.bottom - old.top,
                    SWP_NOACTIVATE,
                )
                .map_err(io::Error::other)?;
                self.previous = None;
            } else {
                let mut old = RECT::default();
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                GetWindowRect(hwnd, &mut old).map_err(io::Error::other)?;
                let (w, h) = ((424. * cx.scale) as i32, (322. * cx.scale) as i32);
                SetWindowPos(hwnd, Some(HWND_TOPMOST), old.left, old.top, w, h, SWP_NOACTIVATE).map_err(io::Error::other)?;
                self.previous = Some(old);
            }
        }
        Ok(())
    }

    fn command(&mut self, cx: &Context, id: u64) -> io::Result<()> {
        match id {
            OPEN | ADD => {
                if let Some(path) = cx.open_file("") {
                    let at = self.files.len();
                    self.add([path])?;
                    if id == OPEN || at == 0 {
                        self.start(at, cx.hwnd)?;
                    } else {
                        self.list = true;
                    }
                }
            }
            LIST => self.list = !self.list,
            SAVE => {
                if let Some(path) = cx.save_file("m3u8", tr("재생 목록.m3u8", "Playlist.m3u8")) {
                    self.write_playlist(&path)?;
                }
            }
            SUBTITLES => {
                let select = if self.cues.is_empty() {
                    Some(1)
                } else {
                    cx.menu(&[
                        (1, tr("자막 열기", "Load subtitles")),
                        (
                            2,
                            if self.captioned {
                                tr("자막 끄기", "Hide subtitles")
                            } else {
                                tr("자막 켜기", "Show subtitles")
                            },
                        ),
                    ])
                };
                if select == Some(1)
                    && let Some(path) = cx.open_file("")
                {
                    self.cues = subtitles::load(&path)?;
                    self.captions.insert(self.index, path);
                    self.captioned = true;
                } else if select == Some(2) {
                    self.captioned = !self.captioned;
                }
            }
            PIP => self.pip(cx)?,
            PLAY => {
                if let Some(engine) = &self.engine {
                    engine.toggle().map_err(io::Error::other)?;
                } else if !self.files.is_empty() {
                    self.start(self.index, cx.hwnd)?;
                } else {
                    return self.command(cx, OPEN);
                }
            }
            BACK | NEXT if !self.files.is_empty() => {
                let count = self.files.len();
                let next = if id == NEXT { (self.index + 1) % count } else { (self.index + count - 1) % count };
                self.start(next, cx.hwnd)?;
            }
            RATE => {
                let rates = SPEEDS.iter().map(|r| format!("{r}×")).collect::<Vec<_>>();
                let entries = rates.iter().enumerate().map(|(i, r)| (i as u64, r.as_str())).collect::<Vec<_>>();
                if let Some(index) = cx.menu(&entries) {
                    let rate = SPEEDS[index as usize];
                    if let Some(engine) = &self.engine {
                        engine.rate(rate).map_err(io::Error::other)?;
                    }
                    self.speed = rate;
                }
            }
            VOLUME => {
                let level = ((cx.point.x - self.slider.x) / self.slider.w.max(1.)).clamp(0., 1.) as f64;
                if let Some(engine) = &self.engine {
                    engine.volume(level).map_err(io::Error::other)?;
                }
                self.volume = level;
            }
            SEEK if self.duration > 0 => {
                let part = ((cx.point.x - self.seek.x) / self.seek.w.max(1.)).clamp(0., 1.) as f64;
                if let Some(engine) = &self.engine {
                    let ms = (self.duration as f64 * part) as i64;
                    engine.seek(ms).map_err(io::Error::other)?;
                    self.position = ms;
                }
            }
            id if id >= TRACK => self.start((id - TRACK) as usize, cx.hwnd)?,
            _ => {}
        }
        Ok(())
    }

    fn write_playlist(&self, path: &Path) -> io::Result<()> {
        if self.files.iter().chain(self.captions.values()).any(|file| file.as_os_str().eq_ignore_ascii_case(path.as_os_str())) {
            return Err(io::Error::other(tr("미디어 파일과 다른 이름을 골라 주세요.", "Choose a name other than a media file.")));
        }
        let mut text = String::from("#EXTM3U\r\n");
        for file in &self.files {
            let name = path.parent().and_then(|dir| file.strip_prefix(dir).ok()).unwrap_or(file);
            let name = name.to_str().ok_or(io::ErrorKind::InvalidData)?;
            if name.starts_with('#') {
                text.push_str(".\\");
            }
            text.push_str(name);
            text.push_str("\r\n");
        }
        std::fs::write(path, text)
    }

    fn swap_tracks(&mut self, i: usize, j: usize) {
        self.files.swap(i, j);
        let left = self.captions.remove(&i);
        if let Some(right) = self.captions.remove(&j) {
            self.captions.insert(i, right);
        }
        if let Some(left) = left {
            self.captions.insert(j, left);
        }
        if self.index == i {
            self.index = j;
        } else if self.index == j {
            self.index = i;
        }
    }

    fn track_menu(&mut self, cx: &Context, index: usize) -> io::Result<()> {
        if index >= self.files.len() {
            return Ok(());
        }
        let entries = [
            (1, tr("재생", "Play")),
            (2, tr("위로 이동", "Move up")),
            (3, tr("아래로 이동", "Move down")),
            (4, tr("목록에서 빼기", "Remove from playlist")),
            (SAVE, tr("목록 저장", "Save playlist")),
        ];
        match cx.menu(&entries) {
            Some(1) => self.start(index, cx.hwnd)?,
            Some(2) if index > 0 => self.swap_tracks(index, index - 1),
            Some(3) if index + 1 < self.files.len() => self.swap_tracks(index, index + 1),
            Some(4) => {
                self.files.remove(index);
                self.captions = std::mem::take(&mut self.captions)
                    .into_iter()
                    .filter(|(i, _)| *i != index)
                    .map(|(i, file)| (i - usize::from(i > index), file))
                    .collect();
                if self.index > index {
                    self.index -= 1;
                } else if self.index == index {
                    self.engine = None;
                    self.index = self.index.min(self.files.len().saturating_sub(1));
                    self.playing = false;
                    self.starting = false;
                    self.cues.clear();
                    self.position = 0;
                    self.duration = 0;
                    self.error.clear();
                    self.failure = None;
                }
            }
            Some(SAVE) => self.command(cx, SAVE)?,
            _ => {}
        }
        Ok(())
    }

    fn playlist(&mut self, ui: &mut Ui<'_>, area: Rect) {
        ui.button(Rect::new(area.x, area.y, area.w, 27.), SAVE, tr("목록 저장", "Save playlist"));
        let area = Rect::new(area.x, area.y + 30., area.w, (area.h - 30.).max(0.));
        let visible = (area.h / 30.) as usize;
        self.top = self.top.min(self.files.len().saturating_sub(visible));
        for (row, path) in self.files.iter().skip(self.top).take(visible).enumerate() {
            let i = self.top + row;
            ui.row(
                Rect::new(area.x, area.y + 30. * row as f32, area.w - 9., 29.),
                TRACK + i as u64,
                &name(path),
                self.index == i,
            );
        }
        ui.scrollbar(Rect::new(area.right() - 9., area.y, 9., area.h), SCROLL, self.top, visible, self.files.len());
    }

    fn stage(&mut self, ui: &mut Ui<'_>, area: Rect) {
        let subtitles = self.captioned && !self.cues.is_empty() && self.failure.is_none();
        let no_sound = self.engine.as_ref().is_some_and(Engine::without_sound);
        let note = if no_sound { 28. } else { 0. };
        let picture = Rect { h: (area.h - note - if subtitles { 50. } else { 0. }).max(1.), ..area };
        ui.canvas.round(area, 8., Color::rgb(0x10191b));
        let shown = if let Some(engine) = &mut self.engine {
            match engine.video(ui, picture) {
                Ok(show) => show,
                Err(e) => {
                    self.error = e.to_string();
                    false
                }
            }
        } else {
            false
        };
        if let Some(failure) = &self.failure {
            let panel = picture.inset(16., 0.);
            let y = (panel.center().y - 48.).max(panel.y);
            if let Some(path) = self.files.get(self.index) {
                let mut title = name(path);
                if self.duration > 0 {
                    title.push_str(&format!(" · {}", clock(self.duration)));
                }
                ui.canvas.text(
                    &title,
                    Rect::new(panel.x, y, panel.w, 29.),
                    Style::new(17., Weight::Medium).aligned(Align::Center),
                    Color::rgb(0xe9f3ec),
                );
            }
            ui.canvas.paragraph(
                &failure.explanation(),
                Rect::new(panel.x, y + 32., panel.w, (panel.bottom() - y - 32.).clamp(0., 72.)),
                Style::new(14., Weight::Medium).aligned(Align::Center),
                Color::rgb(0xc5d7d1),
            );
            return;
        }
        let text = if !self.error.is_empty() {
            self.error.clone()
        } else if self.starting {
            tr("여는 중", "Opening").into()
        } else if let Some(path) = self.files.get(self.index) {
            name(path)
        } else {
            tr("재생할 파일을 끌어다 놓으세요", "Drop media files here").into()
        };
        if !shown {
            ui.canvas.text(
                &text,
                picture.inset(16., 0.),
                Style::new(17., Weight::Medium).aligned(Align::Center),
                Color::rgb(0xe9f3ec),
            );
        }
        if subtitles {
            let caption = subtitles::at(&self.cues, self.position);
            let box_area = Rect::new(area.x + 8., picture.bottom() + 3., area.w - 16., 44.);
            ui.canvas.paragraph(
                caption,
                box_area,
                Style::new(16., Weight::Semibold).aligned(Align::Center),
                Color::rgb(0xffffff),
            );
        }
        if no_sound {
            ui.canvas.text(
                tr("소리 출력 장치가 없어 영상만 재생합니다.", "No sound output. Playing video only."),
                Rect::new(area.x + 6., area.bottom() - note, area.w - 12., note),
                Style::new(13., Weight::Medium).aligned(Align::Center),
                Color::rgb(0xc5d7d1),
            );
        }
    }
}

fn track(ui: &mut Ui<'_>, area: Rect, id: u64, label: &str, part: f32) {
    let bar = Rect::new(area.x, area.center().y - 2., area.w, 4.);
    ui.canvas.round(bar, 2., ui.theme.ink.alpha(0.18));
    let filled = Rect { w: area.w * part.clamp(0., 1.), ..bar };
    ui.canvas.round(filled, 2., ui.theme.accent);
    ui.canvas.circle(crate::frame::Point { x: filled.right(), y: bar.center().y }, 5., ui.theme.accent);
    ui.hit(area, id, label);
}

impl Tool for Player {
    fn title(&self) -> String {
        let title = tr("미디어 플레이어", "Media player");
        self.files.get(self.index).map_or_else(|| title.to_owned(), |p| format!("{} · {title}", name(p)))
    }
    fn size(&self) -> (i32, i32) {
        (900, 590)
    }
    fn interval(&self) -> Option<Duration> {
        (self.playing || self.starting).then_some(Duration::from_millis(125))
    }
    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(7., 3.);
        let compact = self.previous.is_some();
        let stage_y = area.y + if compact { 0. } else { 36. };
        let wide = area.w >= 620.;
        let side = if wide && !compact && self.list { area.w.min(950.) * 0.25 } else { 0. };
        if !compact {
            let buttons = [
                (OPEN, tr("열기", "Open")),
                (ADD, tr("추가", "Add")),
                (LIST, tr("목록", "Playlist")),
                (SUBTITLES, tr("자막", "Subtitles")),
                (PIP, tr("작은 창", "Mini player")),
            ];
            let w = (area.w / 5.).min(96.);
            for (i, (id, name)) in buttons.into_iter().enumerate() {
                ui.tab(Rect::new(area.x + i as f32 * w, area.y, w - 3., 29.), id, name, id == LIST && self.list);
            }
        }
        let stage = Rect::new(area.x, stage_y, area.w - side, (area.bottom() - stage_y - 66.).max(1.));
        if self.list && !wide && !compact {
            if let Some(engine) = &mut self.engine {
                let _ = engine.video(ui, Rect::default());
            }
            self.playlist(ui, stage);
        } else {
            self.stage(ui, stage);
            if side > 0. {
                self.playlist(ui, Rect::new(stage.right() + 6., stage.y, side - 6., stage.h));
            }
        }
        self.seek = Rect::new(area.x + 5., area.bottom() - 64., area.w - 10., 23.);
        track(ui, self.seek, SEEK, tr("재생 위치", "Playback position"), self.position as f32 / self.duration.max(1) as f32);
        let y = area.bottom() - 36.;
        for (i, (id, label)) in [(BACK, "|◀"), (PLAY, if self.playing { "Ⅱ" } else { "▶" }), (NEXT, "▶|")].into_iter().enumerate()
        {
            ui.button(Rect::new(area.x + i as f32 * 40., y, 37., 31.), id, label);
        }
        let times = format!("{} / {}", clock(self.position), clock(self.duration));
        if wide {
            ui.label(Rect::new(area.x + 131., y, area.w - 342., 31.), &times);
        }
        if compact {
            ui.button(Rect::new(area.right() - 61., y, 61., 31.), PIP, tr("복원", "Restore"));
        }
        let end = area.right() - if compact { 69. } else { 6. };
        let w = (end - area.x - 196.).clamp(45., 122.);
        self.slider = Rect::new(end - w, y, w, 30.);
        track(ui, self.slider, VOLUME, tr("음량", "Volume"), self.volume as f32);
        ui.button(Rect::new(self.slider.x - 72., y, 56., 31.), RATE, &format!("{}×", self.speed));
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        let result = (|| -> io::Result<()> {
            match event {
                Event::Start if !self.files.is_empty() => {
                    // Draw the frame before loading codecs or a subtitle file.
                    self.starting = true;
                    crate::frame::wake(cx.hwnd.0 as isize);
                }
                Event::Tick if self.starting && self.engine.is_none() => self.start(0, cx.hwnd)?,
                Event::Click(id) | Event::Drag(id @ (VOLUME | SEEK)) => {
                    cx.blur();
                    self.command(cx, id)?;
                }
                Event::Tick => self.update(cx.hwnd)?,
                Event::Key(32) => self.command(cx, PLAY)?,
                Event::Key(79) if cx.ctrl => self.command(cx, OPEN)?,
                Event::Key(83) if cx.ctrl => self.command(cx, SAVE)?,
                Event::Right(id) if id >= TRACK => self.track_menu(cx, (id - TRACK) as usize)?,
                Event::Key(27) if self.previous.is_some() => self.pip(cx)?,
                Event::Key(key @ (37 | 39)) => {
                    if let Some(engine) = &self.engine {
                        let ms = (self.position + if key == 37 { -5000 } else { 5000 }).clamp(0, self.duration);
                        engine.seek(ms).map_err(io::Error::other)?;
                        self.position = ms;
                    }
                }
                Event::Wheel(n) if self.list => self.top = self.top.saturating_add_signed(-3 * n as isize),
                Event::Scroll(SCROLL, top) => self.top = top,
                Event::Drop(files) => {
                    let first = self.files.len();
                    self.add(files)?;
                    if self.files.len() > first {
                        self.start(first, cx.hwnd)?;
                    }
                    self.list = self.files.len() > 1;
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.error = e.to_string();
            self.starting = false;
            cx.notice(&self.title(), &self.error);
        }
    }
}

#[test]
fn playlist_round_trip_keeps_relative_names_and_subtitle_associations() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tools-fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let playlist = dir.join(format!("queue-{}.m3u8", std::process::id()));
    let mut player = Player { files: vec![dir.join("#시작.mp4"), dir.join("녹음 1.wav")], ..Default::default() };
    player.captions.insert(0, dir.join("#시작.srt"));
    player.swap_tracks(0, 1);
    assert_eq!(player.index, 1);
    assert_eq!(player.captions.get(&1), Some(&dir.join("#시작.srt")));
    player.write_playlist(&playlist).unwrap();
    let text = std::fs::read_to_string(&playlist).unwrap();
    let mut restored = Player::default();
    restored.add([playlist.clone()]).unwrap();
    std::fs::remove_file(playlist).unwrap();
    assert_eq!(text, "#EXTM3U\r\n녹음 1.wav\r\n.\\#시작.mp4\r\n");
    assert_eq!(restored.files, player.files);
}

#[test]
#[ignore = "offscreen renderer"]
fn preview() {
    let mut player = Player {
        list: true,
        files: vec!["Clips.mp4".into(), "Recording.wav".into()],
        duration: 125000,
        position: 41000,
        ..Default::default()
    };
    crate::frame::preview(&mut player, "player", 900, 590);
    player.previous = Some(RECT::default());
    crate::frame::preview(&mut player, "compact", 424, 322);
    player.index = 1;
    player.duration = 4000;
    player.position = 0;
    player.fail(windows::core::Error::from_hresult(windows::Win32::Media::MediaFoundation::MF_E_NO_AUDIO_PLAYBACK_DEVICE).into());
    crate::frame::preview(&mut player, "no-output", 424, 322);
}
