//! Windows MediaPlayer uses Media Foundation's hardware video path. Let the
//! compositor hold its surface, rather than copying decoded frames to the CPU.
use crate::frame::{Rect, Ui, tr, wake};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::Foundation::{Size, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{
    MediaPlaybackSession, MediaPlaybackState, MediaPlayer, MediaPlayerError, MediaPlayerFailedEventArgs, MediaPlayerSurface,
};
use windows::UI::Composition::{CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, ERROR_MOD_NOT_FOUND, REGDB_E_CLASSNOTREG};
use windows::Win32::Media::Audio::{AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING};
use windows::Win32::Media::MediaFoundation::{
    MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE, MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED, MF_E_AUDIO_SERVICE_NOT_RUNNING,
    MF_E_NO_AUDIO_PLAYBACK_DEVICE, MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
};
use windows::Win32::UI::Shell::UrlCreateFromPathW;
use windows::core::{Error, HRESULT, HSTRING, PWSTR, Result};
use windows_numerics::{Vector2, Vector3};

pub enum Signal {
    Source(MediaSource),
    Opened,
    Ended,
    Failed(Failure),
    State,
}

#[derive(Debug)]
pub struct Failure {
    kind: MediaPlayerError,
    code: HRESULT,
    detail: String,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self { kind: MediaPlayerError::Unknown, code: error.code(), detail: error.message() }
    }
}

impl Failure {
    fn event(args: &MediaPlayerFailedEventArgs) -> Self {
        Self {
            kind: args.Error().unwrap_or(MediaPlayerError::Unknown),
            code: args.ExtendedErrorCode().unwrap_or_else(|e| e.code()),
            detail: args.ErrorMessage().map(|s| s.to_string_lossy()).unwrap_or_default(),
        }
    }

    fn no_output(&self) -> bool {
        matches!(self.code, MF_E_NO_AUDIO_PLAYBACK_DEVICE | MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED | AUDCLNT_E_DEVICE_INVALIDATED)
    }

    pub fn explanation(&self) -> String {
        let text = if self.no_output() {
            tr("스피커나 헤드폰을 연결하고 다시 재생해 주세요.", "Connect speakers or headphones, then press Play again.")
        } else if matches!(self.code, MF_E_AUDIO_SERVICE_NOT_RUNNING | AUDCLNT_E_SERVICE_NOT_RUNNING) {
            tr("Windows Audio 서비스를 시작하고 다시 재생해 주세요.", "Start the Windows Audio service, then press Play again.")
        } else if self.code == MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE {
            tr("다른 앱에서 소리 장치를 사용 중입니다.", "Another app is using the audio device.")
        } else if matches!(self.code, REGDB_E_CLASSNOTREG | CLASS_E_CLASSNOTAVAILABLE)
            || self.code == ERROR_MOD_NOT_FOUND.to_hresult()
        {
            tr("Windows 미디어 기능을 설치하거나 복구해 주세요.", "Install or repair Windows media features.")
        } else if self.kind == MediaPlayerError::DecodingError {
            tr("파일을 해독하지 못했습니다. 파일과 코덱을 확인해 주세요.", "Cannot decode this file. Check the file and codec.")
        } else if self.kind == MediaPlayerError::SourceNotSupported || self.code == MF_E_UNSUPPORTED_BYTESTREAM_TYPE {
            tr("지원하지 않는 파일 형식입니다.", "This file format is not supported.")
        } else if self.detail.is_empty() {
            tr("파일을 재생하지 못했습니다.", "Cannot play this file.")
        } else {
            &self.detail
        };
        format!("{text}  (0x{:08X})", self.code.0)
    }
}

pub fn duration(source: &MediaSource) -> i64 {
    source.Duration().and_then(|time| time.Value()).map_or(0, |time| (time.duration / 10_000).max(0))
}

pub struct Engine {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    video: Option<(MediaPlayerSurface, SpriteVisual)>,
    size: (u32, u32),
    hwnd: isize,
    tx: Sender<Signal>,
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
        player.MediaFailed(&TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
            let failure = args.ok().map_or_else(Failure::from, Failure::event);
            if failed.send(Signal::Failed(failure)).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        let state = tx.clone();
        session.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            if state.send(Signal::State).is_ok() {
                wake(hwnd);
            }
            Ok(())
        }))?;
        Ok(Self { player, session, video: None, size: (0, 0), hwnd, tx, signals })
    }

    pub fn load(&self, path: &Path) -> Result<()> {
        Self::read_source(path, self.hwnd, self.tx.clone())
    }

    fn read_source(path: &Path, hwnd: isize, tx: Sender<Signal>) -> Result<()> {
        let mut url = vec![0_u16; 32768 * 3];
        let mut length = url.len() as u32;
        unsafe {
            UrlCreateFromPathW(&HSTRING::from(path), PWSTR(url.as_mut_ptr()), &mut length, 0)?;
        }
        let uri = Uri::CreateUri(&HSTRING::from_wide(&url[..length as usize]))?;
        let source = MediaSource::CreateFromUri(&uri)?;
        // Inspect the file before asking Windows for an audio renderer. Even
        // when there is no output we can display its name and actual duration.
        source.OpenAsync()?.when(move |result| {
            let signal = match result {
                Ok(()) => Signal::Source(source),
                Err(error) => Signal::Failed(error.into()),
            };
            if tx.send(signal).is_ok() {
                wake(hwnd);
            }
        })
    }

    pub fn play(&self, source: &MediaSource) -> Result<()> {
        self.player.SetSource(source)?;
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
fn only_audio_device_errors_are_classified_as_no_output() {
    for code in [MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED, MF_E_NO_AUDIO_PLAYBACK_DEVICE, AUDCLNT_E_DEVICE_INVALIDATED] {
        let failure = Failure::from(Error::from_hresult(code));
        assert!(failure.no_output());
        assert!(failure.explanation().contains(&format!("0x{:08X}", code.0)));
    }
    for code in [
        windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult(),
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
        MF_E_AUDIO_SERVICE_NOT_RUNNING,
        MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE,
        REGDB_E_CLASSNOTREG,
    ] {
        assert!(!Failure::from(Error::from_hresult(code)).no_output());
    }
}

#[test]
#[ignore = "requires generated WAV and video fixtures, no renderer or output device"]
fn inspect_sources() {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the generated WAV fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    for ext in ["wav", "avi"] {
        let (tx, rx) = mpsc::channel();
        Engine::read_source(&path.with_extension(ext), 0, tx).unwrap();
        match rx.recv_timeout(std::time::Duration::from_secs(15)).unwrap() {
            Signal::Source(source) => {
                assert!(source.IsOpen().unwrap());
                assert_eq!(duration(&source), 4000);
                println!("{ext}: opened for inspection, 4000 ms");
            }
            Signal::Failed(error) => panic!("{ext}: {error:?}"),
            _ => unreachable!(),
        }
    }
    unsafe { RoUninitialize() };
}

#[cfg(test)]
fn check_playback(path: &Path, video: bool, no_endpoint: bool) {
    use std::time::{Duration, Instant};

    let stream = if video { "Video without audio" } else { "PCM audio" };
    let engine = Engine::new(0).unwrap();
    engine.volume(0.).unwrap();
    engine.load(path).unwrap();
    let limit = Instant::now() + Duration::from_secs(15);
    let mut opened = false;
    loop {
        let signal = engine.signals.recv_timeout(limit.saturating_duration_since(Instant::now())).unwrap();
        let failure = match signal {
            Signal::Source(source) => {
                assert!(source.IsOpen().unwrap());
                assert_eq!(duration(&source), 4000);
                println!("{stream}: MediaSource opened, 4000 ms.");
                opened = true;
                match engine.play(&source) {
                    Ok(()) => continue,
                    Err(error) => Failure::from(error),
                }
            }
            Signal::Failed(error) => error,
            Signal::Opened => break,
            _ => continue,
        };
        if opened && !video && no_endpoint && failure.no_output() {
            println!("PCM output unavailable. No active render endpoint. {failure:?}");
            return;
        }
        panic!("{stream}: {failure:?}");
    }
    assert!(opened);
    assert_eq!(engine.position().1, 4000);
    if video {
        assert_eq!(engine.session.NaturalVideoWidth().unwrap(), 64);
        assert_eq!(engine.session.NaturalVideoHeight().unwrap(), 48);
    }
    engine.rate(1.5).unwrap();
    engine.seek(1500).unwrap();
    while engine.position().0 < 1400 && Instant::now() < limit {
        if let Ok(Signal::Failed(failure)) = engine.signals.recv_timeout(Duration::from_millis(20)) {
            panic!("{stream}: {failure:?}");
        }
    }
    assert!(engine.position().0 >= 1400);
    println!("{stream}: MediaPlayer opened, 4000 ms. Set speed to 1.5x and sought to 1500 ms.");
}

#[test]
#[ignore = "requires Media Foundation on a disposable hosted Windows desktop"]
fn silent_playback() {
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the generated WAV fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    let no_endpoint = unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let count = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap().GetCount().unwrap();
        let default = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).map(|_| ()).map_err(|e| e.code());
        println!("Active audio render endpoints: {count}. Default endpoint: {default:?}");
        count == 0 && default == Err(ERROR_NOT_FOUND.to_hresult())
    };
    check_playback(&path, false, no_endpoint);
    check_playback(&path.with_extension("avi"), true, false);
    unsafe { RoUninitialize() };
}
