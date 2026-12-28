//! The volume of the output and of every program, and the outputs themselves.

use crate::counts::Woke;
use crate::courier::{Courier, Reader, Teller};
use crate::text::{taken, wide};
use crate::windows::{Process, Program};
use crate::{Event, Sink, Trouble};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_READ};
use windows::core::{
    BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement, interface,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProgramSound {
    /// One app on one output, not the particular stream currently playing.
    pub id: String,
    /// None for the sounds of Windows itself or an inaccessible process.
    pub path: Option<PathBuf>,
    pub process: u32,
    /// The name the program gave to its sound, often empty.
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    /// Something can be heard right now.
    pub sounding: bool,
}

/// Volumes go from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundState {
    /// The id of the output in use, None without any.
    pub output: Option<String>,
    pub outputs: Vec<Output>,
    pub volume: f32,
    pub muted: bool,
    pub programs: Vec<ProgramSound>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SoundWish {
    Volume(f32),
    Mute(bool),
    ProgramVolume {
        id: String,
        volume: f32,
    },
    ProgramMute {
        id: String,
        muted: bool,
    },
    /// Makes this output the usual one. Windows has no public function for it, so this uses the one its own
    /// settings call.
    Output(String),
}

pub(crate) enum News {
    /// Outputs came, went, or another one is the usual one now.
    Outputs,
    /// A program made its first sound.
    Program,
    Level,
    Wish(SoundWish),
}

pub struct Sound(Courier<News>);

impl Sound {
    pub(crate) fn start(sink: Sink, trouble: Trouble) -> std::io::Result<Sound> {
        Courier::start("sound", |teller| Mixer::new(sink, teller), trouble).map(Sound)
    }

    pub fn wish(&self, wish: SoundWish) {
        self.0.tell(News::Wish(wish));
    }
}

struct Mixer {
    sink: Sink,
    teller: Teller<News>,
    devices: IMMDeviceEnumerator,
    listener: IMMNotificationClient,
    outputs: Vec<Output>,
    channel: Option<Channel>,
    state: Option<SoundState>,
}

impl Mixer {
    fn new(sink: Sink, teller: Teller<News>) -> Result<Mixer> {
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }?;
        let listener: IMMNotificationClient = Ear(teller.clone(), None).into();
        unsafe { devices.RegisterEndpointNotificationCallback(&listener) }?;
        teller.tell(News::Outputs);
        Ok(Mixer {
            sink,
            teller,
            devices,
            listener,
            outputs: Vec::new(),
            channel: None,
            state: None,
        })
    }

    fn follow_outputs(&mut self) -> Result<()> {
        self.channel = None;
        unsafe {
            let all = self
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let output = |index| {
                let device = all.Item(index).ok()?;
                Some(Output {
                    id: taken(device.GetId().ok()?)?,
                    name: name_of(&device).unwrap_or_default(),
                })
            };
            self.outputs = (0..all.GetCount()?).filter_map(output).collect();
            let usual = self.devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            self.channel = Some(Channel::new(&usual, &self.teller)?);
        }
        Ok(())
    }

    fn state(&mut self) -> SoundState {
        let outputs = self.outputs.clone();
        let Some(channel) = &mut self.channel else {
            return SoundState {
                outputs,
                ..Default::default()
            };
        };
        unsafe {
            SoundState {
                output: Some(channel.id.clone()),
                outputs,
                volume: channel
                    .volume
                    .GetMasterVolumeLevelScalar()
                    .unwrap_or_default(),
                muted: channel.volume.GetMute().is_ok_and(|muted| muted.as_bool()),
                programs: channel.programs(),
            }
        }
    }

    fn carry_out(&self, wish: SoundWish) -> Result<()> {
        if let SoundWish::Output(id) = wish {
            return use_output(&id);
        }
        let Some(channel) = &self.channel else {
            return Ok(());
        };
        let nobody = std::ptr::null();
        unsafe {
            match wish {
                SoundWish::Volume(volume) => channel
                    .volume
                    .SetMasterVolumeLevelScalar(volume.clamp(0.0, 1.0), nobody),
                SoundWish::Mute(muted) => channel.volume.SetMute(muted, nobody),
                SoundWish::ProgramVolume { id, volume } => channel.adjust(&id, |level| {
                    level.SetMasterVolume(volume.clamp(0.0, 1.0), nobody)
                }),
                SoundWish::ProgramMute { id, muted } => {
                    channel.adjust(&id, |level| level.SetMute(muted, nobody))
                }
                SoundWish::Output(_) => Ok(()),
            }
        }
    }
}

impl Reader for Mixer {
    type News = News;
    const KIND: Woke = Woke::Sound;

    fn read(&mut self, news: Vec<News>) {
        if news.iter().any(|news| matches!(news, News::Outputs)) && self.follow_outputs().is_err() {
            self.channel = None;
        }
        if news.iter().any(|news| matches!(news, News::Program))
            && let Some(channel) = &mut self.channel
        {
            let _ = channel.follow_programs(&self.teller);
        }
        let mut wishes = news
            .into_iter()
            .filter_map(|news| match news {
                News::Wish(wish) => Some(wish),
                _ => None,
            })
            .peekable();
        while let Some(wish) = wishes.next() {
            // During a drag, only the newest queued position for this same
            // slider needs to make a round trip to every audio session.
            if matches!((&wish, wishes.peek()),
                (SoundWish::ProgramVolume { id: a, .. }, Some(SoundWish::ProgramVolume { id: b, .. })) if a == b)
            {
                continue;
            }
            if self.carry_out(wish).is_err() {
                // Correct the optimistic slider even if the actual level did not change.
                self.state = None;
            }
        }
        let state = self.state();
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            (self.sink)(Event::Sound(state));
        }
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.channel = None;
        let _ = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.listener)
        };
    }
}

fn name_of(device: &IMMDevice) -> Result<String> {
    unsafe {
        let value = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?;
        Ok(taken(PropVariantToStringAlloc(&value)?).unwrap_or_default())
    }
}

/// The output in use with everything that sounds through it.
struct Channel {
    id: String,
    volume: IAudioEndpointVolume,
    sessions: IAudioSessionManager2,
    listener: IAudioEndpointVolumeCallback,
    newcomers: IAudioSessionNotification,
    voices: Vec<Voice>,
}

impl Channel {
    fn new(device: &IMMDevice, teller: &Teller<News>) -> Result<Channel> {
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let sessions: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let listener: IAudioEndpointVolumeCallback = Ear(teller.clone(), None).into();
            let newcomers: IAudioSessionNotification = Ear(teller.clone(), None).into();
            let id = taken(device.GetId()?).unwrap_or_default();
            volume.RegisterControlChangeNotify(&listener)?;
            let mut channel = Channel {
                id,
                volume,
                sessions,
                listener,
                newcomers,
                voices: Vec::new(),
            };
            channel
                .sessions
                .RegisterSessionNotification(&channel.newcomers)?;
            channel.follow_programs(teller)?;
            Ok(channel)
        }
    }

    fn follow_programs(&mut self, teller: &Teller<News>) -> Result<()> {
        unsafe {
            let all = self.sessions.GetSessionEnumerator()?;
            let count = all.GetCount()?;
            // A new stream should not tear down every existing listener. Only
            // reuse a session by its instance ID, never by a recycled PID.
            let mut old: HashMap<_, _> = self
                .voices
                .drain(..)
                .map(|v| (v.instance.clone(), v))
                .collect();
            let mut apps = HashMap::new();
            for index in 0..count {
                let Ok(control) = all
                    .GetSession(index)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let Some(instance) = control
                    .GetSessionInstanceIdentifier()
                    .ok()
                    .and_then(taken)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                if let Some(voice) = old.remove(&instance) {
                    self.voices.push(voice);
                } else if let Ok(voice) = Voice::new(control, instance, &self.id, &mut apps, teller)
                {
                    self.voices.push(voice);
                }
            }
        }
        Ok(())
    }

    fn programs(&mut self) -> Vec<ProgramSound> {
        self.voices.retain_mut(Voice::refresh);
        by_app(self.voices.iter().filter(|v| v.available).map(|v| &v.sound))
    }

    fn adjust(&self, id: &str, set: impl Fn(&ISimpleAudioVolume) -> Result<()>) -> Result<()> {
        adjust_all(
            self.voices.iter().map(|v| (v.sound.id.as_str(), v)),
            id,
            |voice| {
                voice.dirty.store(true, Ordering::Release);
                set(&voice.level)
            },
        )
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.listener);
            let _ = self.sessions.UnregisterSessionNotification(&self.newcomers);
        }
    }
}

fn program_id(output: &str, app: &Program, system: bool, instance: &str) -> String {
    if system {
        format!("{output}:system")
    } else if app.key.is_empty() {
        // Neither a missing path nor a friendly name identifies an app.
        format!("{output}:session:{instance}")
    } else {
        format!("{output}:app:{}", app.key)
    }
}

/// Preserve the order of first appearance. An active session takes precedence
/// over idle ones. Among peers prefer the loudest unmuted session. Reading
/// the mixer never changes any session's individual settings.
fn by_app<'a>(sessions: impl Iterator<Item = &'a ProgramSound>) -> Vec<ProgramSound> {
    let mut positions = HashMap::new();
    let mut chosen: Vec<&ProgramSound> = Vec::new();
    for session in sessions {
        let slot = *positions.entry(session.id.as_str()).or_insert_with(|| {
            chosen.push(session);
            chosen.len() - 1
        });
        let rank = |s: &ProgramSound| (s.sounding, !s.muted, s.volume);
        if rank(session) > rank(chosen[slot]) {
            chosen[slot] = session;
        }
    }
    chosen.into_iter().cloned().collect()
}

/// One session can disappear during a drag. Still update all the others.
fn adjust_all<'a, T>(
    sessions: impl Iterator<Item = (&'a str, T)>,
    id: &str,
    mut apply: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    let mut result = Ok(());
    for (key, session) in sessions {
        if key == id {
            result = result.and(apply(session));
        }
    }
    result
}

/// One Windows audio session. Its app can own many.
struct Voice {
    instance: String,
    sound: ProgramSound,
    available: bool,
    dirty: Arc<AtomicBool>,
    control: IAudioSessionControl2,
    level: ISimpleAudioVolume,
    listener: IAudioSessionEvents,
}

impl Voice {
    fn new(
        control: IAudioSessionControl2,
        instance: String,
        output: &str,
        apps: &mut HashMap<u32, Program>,
        teller: &Teller<News>,
    ) -> Result<Voice> {
        unsafe {
            let system = control.IsSystemSoundsSession() == S_OK;
            let process = if system { 0 } else { control.GetProcessId()? };
            let app = apps.entry(process).or_insert_with(|| {
                let p = Process::open(process);
                Program::new(
                    p.as_ref().and_then(Process::path),
                    p.as_ref().and_then(Process::app_id),
                )
            });
            let sound = ProgramSound {
                id: program_id(output, app, system, &instance),
                path: app.path.clone(),
                process,
                name: String::new(),
                volume: 0.0,
                muted: false,
                sounding: false,
            };
            let level = control.cast()?;
            let dirty = Arc::new(AtomicBool::new(true));
            let listener: IAudioSessionEvents = Ear(teller.clone(), Some(dirty.clone())).into();
            control.RegisterAudioSessionNotification(&listener)?;
            Ok(Voice {
                instance,
                sound,
                available: false,
                dirty,
                control,
                level,
                listener,
            })
        }
    }

    /// Clear before reading so a callback during the read triggers another
    /// refresh. A master-volume event needs no per-session COM queries.
    fn refresh(&mut self) -> bool {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return true;
        }
        match self.read() {
            Ok(false) => false,
            Ok(true) => {
                self.available = true;
                true
            }
            Err(_) => {
                self.available = false;
                self.dirty.store(true, Ordering::Release);
                true
            }
        }
    }

    fn read(&mut self) -> Result<bool> {
        unsafe {
            let state = self.control.GetState()?;
            if state == AudioSessionStateExpired {
                return Ok(false);
            }
            let name = taken(self.control.GetDisplayName()?).unwrap_or_default();
            // A name like @%SystemRoot% is only a reference into a library.
            self.sound.name = if name.starts_with('@') {
                String::new()
            } else {
                name
            };
            self.sound.volume = self.level.GetMasterVolume()?;
            self.sound.muted = self.level.GetMute()?.as_bool();
            self.sound.sounding = state == AudioSessionStateActive;
            Ok(true)
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = unsafe {
            self.control
                .UnregisterAudioSessionNotification(&self.listener)
        };
    }
}

/// Hears what Windows calls out about sound. None of these calls may wait, so they only leave a note.
#[implement(
    IMMNotificationClient,
    IAudioEndpointVolumeCallback,
    IAudioSessionNotification,
    IAudioSessionEvents
)]
struct Ear(Teller<News>, Option<Arc<AtomicBool>>);

impl Ear_Impl {
    fn note(&self, news: News) -> Result<()> {
        if let Some(dirty) = &self.1 {
            dirty.store(true, Ordering::Release);
        }
        self.0.tell(news);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Ear_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.note(News::Outputs)
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.note(News::Outputs)
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.note(News::Outputs)
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia {
            self.note(News::Outputs)
        } else {
            Ok(())
        }
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> Result<()> {
        if *key == PKEY_Device_FriendlyName {
            self.note(News::Outputs)
        } else {
            Ok(())
        }
    }
}

impl IAudioEndpointVolumeCallback_Impl for Ear_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.note(News::Level)
    }
}

impl IAudioSessionNotification_Impl for Ear_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.note(News::Program)
    }
}

impl IAudioSessionEvents_Impl for Ear_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        self.note(News::Level)
    }

    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> {
        self.note(News::Level)
    }

    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        self.note(News::Level)
    }

    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        self.note(News::Program)
    }
}

const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// The part of the settings of Windows that chooses the output. The first functions are never called and only
/// keep the place of the last one.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn unused_0(&self) -> HRESULT;
    fn unused_1(&self) -> HRESULT;
    fn unused_2(&self) -> HRESULT;
    fn unused_3(&self) -> HRESULT;
    fn unused_4(&self) -> HRESULT;
    fn unused_5(&self) -> HRESULT;
    fn unused_6(&self) -> HRESULT;
    fn unused_7(&self) -> HRESULT;
    fn unused_8(&self) -> HRESULT;
    fn unused_9(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

fn use_output(id: &str) -> Result<()> {
    let id = wide(id);
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia, eCommunications] {
            policy
                .set_default_endpoint(PCWSTR(id.as_ptr()), role)
                .ok()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn session(path: &str, process: u32, volume: f32) -> ProgramSound {
        let app = Program::new(Some(path.into()), None);
        ProgramSound {
            id: program_id("headphones", &app, false, "instance"),
            path: app.path,
            process,
            name: "Player".into(),
            volume,
            muted: false,
            sounding: false,
        }
    }

    #[test]
    fn idle_sessions_share_one_row_and_an_active_session_takes_over_in_place() {
        let idle = session(r"C:\a\Player.exe", 10, 1.0);
        let other = session(r"C:\b\Player.exe", 11, 0.4);
        let mut voices = vec![idle.clone(); 102];
        assert_eq!(by_app(voices.iter()), std::slice::from_ref(&idle));
        voices.push(other.clone());
        let mut playing = session(r"c:\A\player.exe", 12, 0.2);
        playing.sounding = true;
        playing.muted = true;
        assert_eq!(playing.id, idle.id);
        voices.push(playing.clone());
        assert_eq!(by_app(voices.iter()), [playing.clone(), other.clone()]);
        playing.muted = false;
        voices.push(playing.clone());
        assert_eq!(by_app(voices.iter()), [playing.clone(), other.clone()]);
        playing.volume = 0.6;
        voices.push(playing.clone());
        assert_eq!(by_app(voices.iter()), [playing, other]);
        voices.truncate(102);
        assert_eq!(by_app(voices.iter()), [idle]);
    }

    #[test]
    fn the_output_and_package_identify_an_app_but_an_unknown_name_does_not() {
        let unknown = Program::new(None, None);
        let first = program_id("desk", &unknown, false, "1");
        assert_ne!(first, program_id("desk", &unknown, false, "2"));
        assert_ne!(first, program_id("desk", &unknown, true, "1"));
        let packaged = |id: &str| Program::new(Some("host.exe".into()), Some(id.into()));
        let one = program_id("desk", &packaged("one"), false, "1");
        assert_ne!(one, program_id("desk", &packaged("two"), false, "2"));
        assert_ne!(one, program_id("tv", &packaged("one"), false, "1"));
        assert_eq!(one, program_id("desk", &packaged("one"), false, "2"));
    }

    #[test]
    fn app_controls_reach_every_session_even_if_one_disappears() {
        let mut values = [(1.0, false); 103];
        fn sessions<T>((i, v): (usize, T)) -> (&'static str, T) {
            (if i == 10 { "other" } else { "app" }, v)
        }
        let mut visits = 0;
        let changed = adjust_all(values.iter_mut().enumerate().map(sessions), "app", |v| {
            visits += 1;
            if visits == 2 {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            v.0 = 0.3;
            Ok(())
        });
        assert!(changed.is_err());
        assert_eq!(visits, 102);
        adjust_all(values.iter_mut().enumerate().map(sessions), "app", |v| {
            v.1 = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(values[1], (1.0, true));
        assert_eq!(values[10], (1.0, false));
        assert_eq!(values.iter().filter(|v| **v == (0.3, true)).count(), 101);
    }

    fn first_state() -> SoundState {
        let (tell, told) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tell.send(event);
        });
        let _sound = Sound::start(sink, Box::new(|error| panic!("{error}"))).unwrap();
        let Event::Sound(state) = told.recv_timeout(Duration::from_secs(10)).unwrap() else {
            panic!()
        };
        state
    }

    #[test]
    #[ignore = "set TSUTA_MIXER_PID to an app with several open sessions on the default output"]
    fn one_row_for_an_app_with_many_live_sessions() {
        let pid: u32 = std::env::var("TSUTA_MIXER_PID").unwrap().parse().unwrap();
        let path = Process::open(pid).unwrap().path().unwrap();
        let state = first_state();
        let count = state
            .programs
            .iter()
            .filter(|p| p.path.as_ref() == Some(&path))
            .count();
        eprintln!("rows for the selected application: {count}");
        assert_eq!(count, 1);
    }

    #[test]
    fn the_state_of_the_sound_is_told_at_the_start() {
        let state = first_state();
        assert!((0.0..=1.0).contains(&state.volume));
        let ids: std::collections::HashSet<_> = state.programs.iter().map(|p| &p.id).collect();
        assert_eq!(ids.len(), state.programs.len());
        assert!(
            state
                .output
                .is_none_or(|id| state.outputs.iter().any(|output| output.id == id))
        );
        assert!(
            state
                .programs
                .iter()
                .all(|program| (0.0..=1.0).contains(&program.volume))
        );
    }

    #[test]
    fn windows_still_knows_the_function_that_chooses_an_output() {
        let _com = crate::pump::Apartment::many();
        let policy: Result<IPolicyConfig> = unsafe { CoCreateInstance(&POLICY, None, CLSCTX_ALL) };
        assert!(policy.is_ok());
    }

    #[test]
    #[ignore = "sets the volume of the output to the value it has and chooses the output that is in use again"]
    fn wishes_reach_windows() {
        let (tell, told) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tell.send(event);
        });
        let sound = Sound::start(sink, Box::new(|error| panic!("{error}"))).unwrap();
        let Event::Sound(state) = told.recv_timeout(Duration::from_secs(10)).unwrap() else {
            panic!()
        };
        sound.wish(SoundWish::Volume(state.volume));
        if let Some(output) = state.output {
            use_output(&output).unwrap();
        }
    }
}
