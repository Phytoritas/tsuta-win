//! Windows MediaPlayer uses Media Foundation's hardware video path. Let the
//! compositor hold its surface, rather than copying decoded frames to the CPU.
use crate::frame::{Rect, Ui, tr, wake};
use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::Foundation::{Size, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Editing::{MediaClip, MediaComposition};
use windows::Media::Playback::{
    MediaPlaybackItem, MediaPlaybackSession, MediaPlaybackState, MediaPlayer, MediaPlayerError, MediaPlayerFailedEventArgs,
    MediaPlayerSurface,
};
use windows::Storage::StorageFile;
use windows::UI::Composition::{CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, ERROR_MOD_NOT_FOUND, ERROR_NOT_FOUND, REGDB_E_CLASSNOTREG};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING, DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator,
    eMultimedia, eRender,
};
use windows::Win32::Media::MediaFoundation::{
    MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE, MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED, MF_E_AUDIO_SERVICE_NOT_RUNNING,
    MF_E_CANNOT_CREATE_SINK, MF_E_NO_AUDIO_PLAYBACK_DEVICE, MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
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

struct Outputs {
    active: u32,
    default: std::result::Result<(), HRESULT>,
}

impl Outputs {
    fn probe() -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let active = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?.GetCount()?;
            let default = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).map(|_| ()).map_err(|e| e.code());
            Ok(Self { active, default })
        }
    }

    fn missing(&self) -> bool {
        self.active == 0 && self.default == Err(ERROR_NOT_FOUND.to_hresult())
    }
}

#[derive(Debug)]
pub struct Failure {
    kind: MediaPlayerError,
    code: HRESULT,
    detail: String,
    no_output: bool,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::new(MediaPlayerError::Unknown, error.code(), error.message())
    }
}

impl Failure {
    fn event(args: &MediaPlayerFailedEventArgs) -> Self {
        Self::new(
            args.Error().unwrap_or(MediaPlayerError::Unknown),
            args.ExtendedErrorCode().unwrap_or_else(|e| e.code()),
            args.ErrorMessage().map(|s| s.to_string_lossy()).unwrap_or_default(),
        )
    }

    fn new(kind: MediaPlayerError, code: HRESULT, detail: String) -> Self {
        // A sink can also be a video sink. Ask Core Audio once on failure,
        // never while painting or on a successful track change.
        let outputs = (code == MF_E_CANNOT_CREATE_SINK).then(Outputs::probe).and_then(Result::ok);
        let no_output = Self::output_error(code, outputs.as_ref());
        Self { kind, code, detail, no_output }
    }

    fn output_error(code: HRESULT, outputs: Option<&Outputs>) -> bool {
        matches!(code, MF_E_NO_AUDIO_PLAYBACK_DEVICE | MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED | AUDCLNT_E_DEVICE_INVALIDATED)
            || code == MF_E_CANNOT_CREATE_SINK && outputs.is_some_and(Outputs::missing)
    }

    pub fn explanation(&self) -> String {
        let text = if self.no_output {
            tr(
                "소리를 출력할 장치가 없습니다. 스피커나 헤드폰을 연결하고 다시 재생해 주세요.",
                "No sound output is available. Connect speakers or headphones and press Play again.",
            )
        } else if self.code == MF_E_CANNOT_CREATE_SINK {
            tr("소리 또는 영상 출력을 시작하지 못했습니다.", "Windows could not start audio or video output.")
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
        format!("{text}\n(0x{:08X})", self.code.0)
    }
}

pub fn duration(source: &MediaSource) -> i64 {
    source.Duration().and_then(|time| time.Value()).map_or(0, |time| (time.duration / 10_000).max(0))
}

// Keep the original file untouched. The composition supplies only the video
// stream to the same player, without writing a transcoded copy.
fn picture_only(path: &Path, composition: &MediaComposition) -> Result<MediaSource> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
    let clip = MediaClip::CreateFromFileAsync(&file)?.join()?;
    composition.Clips()?.Append(&clip)?;
    let profile = composition.CreateDefaultEncodingProfile()?;
    profile.SetAudio(None)?;
    let stream = composition.GenerateMediaStreamSourceWithProfile(&profile)?;
    let source = MediaSource::CreateFromMediaStreamSource(&stream)?;
    source.OpenAsync()?.join()?;
    Ok(source)
}

pub struct Engine {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    video: Option<(MediaPlayerSurface, SpriteVisual)>,
    size: (u32, u32),
    hwnd: isize,
    tx: Sender<Signal>,
    mixed: Cell<bool>,
    picture_only: Option<MediaComposition>,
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
        Ok(Self { player, session, video: None, size: (0, 0), hwnd, tx, signals, mixed: Cell::new(false), picture_only: None })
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
        let item = MediaPlaybackItem::Create(source)?;
        self.mixed.set(
            item.VideoTracks().and_then(|t| t.Size()).unwrap_or(0) > 0
                && item.AudioTracks().and_then(|t| t.Size()).unwrap_or(0) > 0,
        );
        self.player.SetSource(&item)?;
        self.player.Play()
    }

    pub fn without_sound(&self) -> bool {
        self.picture_only.is_some()
    }

    pub fn retry_video(&self, path: &Path, failure: &Failure) -> Option<Self> {
        if !failure.no_output || !self.mixed.get() || self.without_sound() {
            return None;
        }
        let hwnd = self.hwnd;
        let mut next = Self::new(hwnd).ok()?;
        let composition = MediaComposition::new().ok()?;
        next.picture_only = Some(composition.clone());
        let tx = next.tx.clone();
        let path = path.to_owned();
        std::thread::Builder::new()
            .spawn(move || {
                let result = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                let initialized = result.is_ok();
                let signal = match result.and_then(|_| picture_only(&path, &composition)) {
                    Ok(source) => Signal::Source(source),
                    Err(error) => Signal::Failed(error.into()),
                };
                drop(composition);
                if tx.send(signal).is_ok() {
                    wake(hwnd);
                }
                if initialized {
                    unsafe { RoUninitialize() };
                }
            })
            .ok()?;
        Some(next)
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
        assert!(failure.no_output);
        assert!(failure.explanation().contains(&format!("0x{:08X}", code.0)));
    }
    for code in [
        windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult(),
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
        MF_E_AUDIO_SERVICE_NOT_RUNNING,
        MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE,
        REGDB_E_CLASSNOTREG,
    ] {
        assert!(!Failure::from(Error::from_hresult(code)).no_output);
    }
}

#[test]
fn sink_error_requires_both_endpoint_checks() {
    let absent = Err(ERROR_NOT_FOUND.to_hresult());
    let sink = |active, default| Failure::output_error(MF_E_CANNOT_CREATE_SINK, Some(&Outputs { active, default }));
    assert!(sink(0, absent));
    assert!(!sink(1, absent));
    assert!(!sink(0, Ok(())));
    assert!(!sink(0, Err(AUDCLNT_E_SERVICE_NOT_RUNNING)));
    assert!(!Failure::output_error(MF_E_CANNOT_CREATE_SINK, None));
    let missing = Outputs { active: 0, default: absent };
    assert!(!Failure::output_error(MF_E_UNSUPPORTED_BYTESTREAM_TYPE, Some(&missing)));
}

#[test]
#[ignore = "requires a generated four-second movie with one video and one audio track, no playback"]
fn inspect_picture_only() {
    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the movie fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    {
        let check = |source: &MediaSource, audio| {
            assert_eq!(duration(source), 4000);
            let item = MediaPlaybackItem::Create(source).unwrap();
            assert_eq!(item.AudioTracks().unwrap().Size().unwrap(), audio);
            assert_eq!(item.VideoTracks().unwrap().Size().unwrap(), 1);
            println!("4000 ms, 1 video, {audio} audio");
        };
        let (tx, rx) = mpsc::channel();
        Engine::read_source(&path, 0, tx).unwrap();
        let Signal::Source(source) = rx.recv_timeout(std::time::Duration::from_secs(15)).unwrap() else {
            panic!("Could not open movie fixture");
        };
        check(&source, 1);
        let composition = MediaComposition::new().unwrap();
        check(&picture_only(&path, &composition).unwrap(), 0);
    }
    unsafe { RoUninitialize() };
}

#[test]
#[ignore = "requires generated WAV and video fixtures, no renderer or output device"]
fn inspect_sources() {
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
        if opened && !video && no_endpoint && failure.no_output {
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
    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the generated WAV fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    let outputs = Outputs::probe().unwrap();
    println!("Active audio render endpoints: {}. Default endpoint: {:?}", outputs.active, outputs.default);
    check_playback(&path, false, outputs.missing());
    unsafe { RoUninitialize() };
}

#[test]
#[ignore = "requires Media Foundation on a disposable hosted Windows desktop"]
fn video_playback() {
    let path = std::env::var_os("TSUTA_MEDIA_FIXTURE").map(std::path::PathBuf::from).expect("pass the generated WAV fixture");
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
    check_playback(&path.with_extension("avi"), true, false);
    unsafe { RoUninitialize() };
}
