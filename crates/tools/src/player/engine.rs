//! Windows MediaPlayer uses Media Foundation's hardware video path. Let the
//! compositor hold its surface, rather than copying decoded frames to the CPU.
use crate::frame::{Rect, Ui, wake};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use windows::Foundation::{Size, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackSession, MediaPlaybackState, MediaPlayer, MediaPlayerSurface};
use windows::UI::Composition::{CompositionStretch, SpriteVisual};
use windows::Win32::UI::Shell::UrlCreateFromPathW;
use windows::core::{HSTRING, PWSTR, Result};
use windows_numerics::{Vector2, Vector3};

pub enum Signal {
    Opened,
    Ended,
    Failed,
    State,
}

pub struct Engine {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    video: Option<(MediaPlayerSurface, SpriteVisual)>,
    size: (u32, u32),
    pub signals: Receiver<Signal>,
}

impl Engine {
    pub fn new(hwnd: isize) -> Result<Self> {
        let player = MediaPlayer::new()?;
        player.SetAutoPlay(false)?;
        let session = player.PlaybackSession()?;
        let (tx, signals) = mpsc::channel();
        let opened = tx.clone();
        player.MediaOpened(&TypedEventHandler::new(move |_, _| {
            if opened.send(Signal::Opened).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        let ended = tx.clone();
        player.MediaEnded(&TypedEventHandler::new(move |_, _| {
            if ended.send(Signal::Ended).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        let failed = tx.clone();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            if failed.send(Signal::Failed).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        session.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            if tx.send(Signal::State).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        Ok(Self { player, session, video: None, size: (0, 0), signals })
    }

    pub fn load(&self, path: &Path) -> Result<()> {
        let mut url = vec![0_u16; 32768 * 3];
        let mut length = url.len() as u32;
        unsafe {
            UrlCreateFromPathW(&HSTRING::from(path), PWSTR(url.as_mut_ptr()), &mut length, 0)?;
        }
        let uri = Uri::CreateUri(&HSTRING::from_wide(&url[..length as usize]))?;
        let source = MediaSource::CreateFromUri(&uri)?;
        self.player.SetSource(&source)?;
        self.player.Play()
    }

    pub fn position(&self) -> (i64, i64) {
        let pos = self.session.Position().map_or(0, |time| time.duration / 10_000);
        let duration = self.session.NaturalDuration().map_or(0, |time| time.duration / 10_000);
        (pos.max(0), duration.max(0))
    }

    pub fn playing(&self) -> bool {
        self.session.PlaybackState().ok() == Some(MediaPlaybackState::Playing)
    }

    pub fn toggle(&self) -> Result<()> {
        if self.playing() { self.player.Pause() } else { self.player.Play() }
    }

    pub fn seek(&self, ms: i64) -> Result<()> {
        let mut position = self.session.Position()?;
        position.duration = ms.clamp(0, self.position().1).saturating_mul(10_000);
        self.session.SetPosition(position)
    }

    pub fn rate(&self, speed: f64) -> Result<()> {
        self.session.SetPlaybackRate(speed)
    }
    pub fn volume(&self, amount: f64) -> Result<()> {
        self.player.SetVolume(amount.clamp(0., 1.))
    }

    pub fn video(&mut self, ui: &Ui<'_>, area: Rect) -> Result<bool> {
        let Some(root) = ui.layers else {
            return Ok(false);
        };
        let is_video = self.session.NaturalVideoWidth().unwrap_or(0) > 0 && !area.is_empty();
        if !is_video {
            if let Some((_, visual)) = &self.video {
                visual.SetIsVisible(false)?;
            }
            return Ok(false);
        }
        if self.video.is_none() {
            let compositor = root.Compositor()?;
            let video = self.player.GetSurface(&compositor)?;
            let brush = compositor.CreateSurfaceBrushWithSurface(&video.CompositionSurface()?)?;
            brush.SetStretch(CompositionStretch::Uniform)?;
            brush.SetHorizontalAlignmentRatio(0.5)?;
            brush.SetVerticalAlignmentRatio(0.5)?;
            let layer = compositor.CreateSpriteVisual()?;
            layer.SetBrush(&brush)?;
            root.Children()?.InsertAtTop(&layer)?;
            self.video = Some((video, layer));
        }
        if let Some((_, layer)) = &self.video {
            let (w, h) = ((area.w * ui.scale).round().max(1.) as u32, (area.h * ui.scale).round().max(1.) as u32);
            if self.size != (w, h) {
                self.player.SetSurfaceSize(Size { Width: w as f32, Height: h as f32 })?;
                layer.SetSize(Vector2 { x: w as f32, y: h as f32 })?;
                self.size = (w, h);
            }
            layer.SetOffset(Vector3 { x: area.x * ui.scale, y: area.y * ui.scale, z: 0. })?;
            layer.SetIsVisible(true)?;
        }
        Ok(true)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.player.Pause();
        if let Some((surface, visual)) = self.video.take() {
            let _ = visual.SetIsVisible(false);
            if let Ok(children) = visual.Parent().and_then(|parent| parent.Children()) {
                let _ = children.Remove(&visual);
            }
            let _ = surface.Close();
        }
        let _ = self.player.Close();
    }
}

#[test]
#[ignore = "requires Media Foundation on a disposable hosted Windows desktop"]
fn silent_playback() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the generated WAV fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    {
        let engine = Engine::new(0).unwrap();
        engine.volume(0.).unwrap();
        engine.load(&path).unwrap();
        let limit = Instant::now() + Duration::from_secs(15);
        loop {
            match engine.signals.recv_timeout(limit.saturating_duration_since(Instant::now())).unwrap() {
                Signal::Failed => panic!("The generated silent media did not open"),
                Signal::Opened => break,
                _ => {}
            }
        }
        assert_eq!(engine.position().1, 4000);
        engine.rate(1.5).unwrap();
        engine.seek(1500).unwrap();
        while engine.position().0 < 1400 && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(engine.position().0 >= 1400);
    }
    unsafe { RoUninitialize() };
}
