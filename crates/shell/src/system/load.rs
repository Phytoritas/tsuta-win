//! How busy the machine is, once a second, and only while somebody looks at it.

use crate::pump::{lock, wait_for};
use crate::{Event, Sink};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, LUID};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, MIB_IF_ROW2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

const STEP: Duration = Duration::from_secs(1);
/// Network cards come and go rarely.
const CARDS_EVERY: u32 = 30;
const BUSY: f32 = 0.01;
const RESTING_AT_ONCE: usize = 3;

type LUIDParts = (u32, i32);

/// Shares go from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoadState {
    pub processor: f32,
    pub memory_used: u64,
    pub memory: u64,
    /// The busiest part of the busiest graphics card, None when there is none.
    pub graphics: Option<f32>,
    /// Bytes per second.
    pub received: u64,
    pub sent: u64,
}

#[derive(Default)]
struct Shared {
    watched: Mutex<Watched>,
    bell: Condvar,
}

#[derive(Default)]
struct Watched {
    watchers: u32,
    /// The number of the thread that measures now. An older one ends.
    thread: u64,
}

/// The thread exists only while there is at least one watcher.
pub struct Load {
    sink: Sink,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Somebody looks at the load as long as this exists.
pub struct LoadWatch(Arc<Shared>);

impl Load {
    pub(crate) fn new(sink: Sink) -> Load {
        Load {
            sink,
            shared: Arc::default(),
            thread: Mutex::default(),
        }
    }

    /// The first numbers come after a second, because a load is always a difference.
    pub fn watch(&self) -> std::io::Result<LoadWatch> {
        let mut thread = lock(&self.thread);
        let mut watched = lock(&self.shared.watched);
        watched.watchers += 1;
        let watch = LoadWatch(self.shared.clone());
        if watched.watchers == 1 {
            watched.thread += 1;
            let number = watched.thread;
            drop(watched);
            let (shared, sink) = (self.shared.clone(), self.sink.clone());
            let builder = std::thread::Builder::new()
                .name("load".into())
                .stack_size(256 * 1024);
            *thread = Some(builder.spawn(move || measure(&shared, number, &sink))?);
        }
        Ok(watch)
    }
}

impl Drop for LoadWatch {
    fn drop(&mut self) {
        lock(&self.0.watched).watchers -= 1;
        self.0.bell.notify_all();
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        if let Some(thread) = lock(&self.thread).take()
            && lock(&self.shared.watched).watchers == 0
        {
            wait_for(thread);
        }
    }
}

fn measure(shared: &Shared, number: u64, sink: &Sink) {
    let goes_on = |watched: &mut Watched| watched.watchers > 0 && watched.thread == number;
    let mut graphics = Graphics::new(graphics_cards());
    let mut before = Counters::now(network_cards());
    let mut steps = 0;
    loop {
        let waited = shared
            .bell
            .wait_timeout_while(lock(&shared.watched), STEP, goes_on);
        let (mut watched, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if !goes_on(&mut watched) {
            return;
        }
        drop(watched);
        let now = Counters::now(before.cards.clone());
        graphics.measure(RESTING_AT_ONCE);
        sink(Event::Load(LoadState {
            graphics: graphics.share(),
            ..now.since(&before)
        }));
        before = now;
        steps += 1;
        if steps % CARDS_EVERY == 0 {
            let (graphics_now, network_now) = (graphics_cards(), network_cards());
            if graphics_now != graphics.cards {
                graphics = Graphics::new(graphics_now);
            }
            if network_now != before.cards {
                before = Counters::now(network_now);
            }
        }
    }
}

/// Tells now and then how busy the graphics card was since the last question. Nothing runs in between. A question
/// takes about a millisecond, so it belongs on a worker.
pub struct CardMeter(Graphics);

impl CardMeter {
    pub fn start() -> CardMeter {
        CardMeter(Graphics::new(graphics_cards()))
    }

    /// Discovery is distinct from having two good samples for a percentage.
    pub fn has_card(&self) -> bool {
        !self.0.cards.is_empty()
    }

    /// The share of the busiest engine, when both readings are available.
    pub fn share(&mut self) -> Option<f32> {
        if !self.0.measure(1) {
            // The card went away, or its driver began anew.
            self.0 = Graphics::new(graphics_cards());
        }
        let reading = self.0.share();
        super::clipboard::drag::trace(format_args!("gpu busiest={reading:?}"));
        reading
    }
}

struct Counters {
    /// The network cards that were counted.
    cards: Vec<u64>,
    at: Instant,
    idle: u64,
    busy_and_idle: u64,
    memory_used: u64,
    memory: u64,
    received: u64,
    sent: u64,
}

impl Counters {
    fn now(cards: Vec<u64>) -> Counters {
        let mut times = [FILETIME::default(); 3];
        let [idle, kernel, user] = &mut times;
        let _ = unsafe { GetSystemTimes(Some(idle), Some(kernel), Some(user)) };
        let [idle, kernel, user] =
            times.map(|time| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime));
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GlobalMemoryStatusEx(&mut memory) };
        let traffic = cards.iter().map(|card| traffic(*card));
        let (received, sent) = traffic.fold((0, 0), |sum, card| (sum.0 + card.0, sum.1 + card.1));
        Counters {
            at: Instant::now(),
            idle,
            busy_and_idle: kernel + user,
            memory_used: memory.ullTotalPhys - memory.ullAvailPhys,
            memory: memory.ullTotalPhys,
            received,
            sent,
            cards,
        }
    }

    fn since(&self, before: &Counters) -> LoadState {
        let seconds = (self.at - before.at).as_secs_f64().max(0.001);
        let whole = self.busy_and_idle.saturating_sub(before.busy_and_idle);
        let idle = self.idle.saturating_sub(before.idle);
        let rate = |now: u64, before: u64| (now.saturating_sub(before) as f64 / seconds) as u64;
        LoadState {
            processor: share(whole.saturating_sub(idle), whole as f64),
            memory_used: self.memory_used,
            memory: self.memory,
            graphics: None,
            received: rate(self.received, before.received),
            sent: rate(self.sent, before.sent),
        }
    }
}

fn share(part: u64, whole: f64) -> f32 {
    (part as f64 / whole.max(1.0)).clamp(0.0, 1.0) as f32
}

/// A card may have fifteen engines, and Windows needs a third of a millisecond to tell about one. Most of them
/// rest, so only the busy ones are asked every time.
struct Graphics {
    cards: Vec<(LUIDParts, u32)>,
    engines: Vec<Engine>,
    /// Where the turn of the resting engines goes on.
    next: usize,
}

struct Engine {
    card: LUIDParts,
    number: u32,
    /// Global running time in tenths of a microsecond and when it was sampled.
    sample: Option<(u64, Instant)>,
    share: Option<f32>,
}

impl Graphics {
    fn new(cards: Vec<(LUIDParts, u32)>) -> Graphics {
        let engine = |card, number| Engine {
            card,
            number,
            sample: running_time(card, number).map(|value| (value, Instant::now())),
            share: None,
        };
        let of_card = |&(card, engines): &(LUIDParts, u32)| {
            (0..engines).map(move |number| engine(card, number))
        };
        Graphics {
            engines: cards.iter().flat_map(of_card).collect(),
            cards,
            next: 0,
        }
    }

    /// Asks the busy engines and some of the resting ones. Returns whether any of them answered.
    fn measure(&mut self, resting: usize) -> bool {
        // Ask every new engine on the first turn. The scheduling priority
        // must never become a reading, including after a driver reset.
        let shares: Vec<f32> = self
            .engines
            .iter()
            .map(|engine| engine.share.unwrap_or(BUSY))
            .collect();
        let asked = turn(&shares, resting, &mut self.next);
        let answers = asked.into_iter().map(|index| self.engines[index].measure());
        answers.fold(false, |any, answered| any | answered)
    }

    /// The share of the busiest engine.
    fn share(&self) -> Option<f32> {
        self.engines
            .iter()
            .filter_map(|engine| engine.share)
            .reduce(f32::max)
    }
}

impl Engine {
    fn measure(&mut self) -> bool {
        let reading = running_time(self.card, self.number);
        self.observe(reading, Instant::now());
        reading.is_some()
    }

    fn observe(&mut self, running: Option<u64>, now: Instant) {
        self.share = self.sample.and_then(|(last, at)| {
            let delta = running?.checked_sub(last)?;
            let whole = (now - at).as_secs_f64() * 1e7;
            (whole > 0.0).then(|| share(delta, whole))
        });
        self.sample = running.map(|value| (value, now));
    }
}

/// The engines to ask now, all busy ones and a few of the others.
fn turn(shares: &[f32], most_resting: usize, next: &mut usize) -> Vec<usize> {
    let is_busy = |index: &usize| shares[*index] >= BUSY;
    let mut chosen: Vec<usize> = (0..shares.len()).filter(is_busy).collect();
    let resting = (0..shares.len()).map(|step| (*next + step) % shares.len());
    let some: Vec<usize> = resting
        .filter(|index| !is_busy(index))
        .take(most_resting)
        .collect();
    if let Some(last) = some.last() {
        *next = last + 1;
    }
    chosen.extend(some);
    chosen
}

// D3DKMT_ADAPTERTYPE in d3dkmthk.h. A display source can be virtual, and
// a discrete hardware renderer on a laptop may have no display of its own.
fn hardware(flags: u32) -> bool {
    const RENDER_SUPPORTED: u32 = 1 << 0;
    const SOFTWARE_DEVICE: u32 = 1 << 2;
    flags & (RENDER_SUPPORTED | SOFTWARE_DEVICE) == RENDER_SUPPORTED
}

fn adapter_type(adapter: u32) -> Option<u32> {
    let mut kind = D3DKMT_ADAPTERTYPE::default();
    let mut request = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: KMTQAITYPE_ADAPTERTYPE,
        pPrivateDriverData: (&raw mut kind).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERTYPE>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&raw mut request) }
        .is_ok()
        .then_some(unsafe { kind.Anonymous.Value })
}

/// Asks the graphics kernel directly, the same source as the task manager. The counters of Windows for
/// programs would list every engine of every process each time.
fn graphics_cards() -> Vec<(LUIDParts, u32)> {
    let mut cards = [D3DKMT_ADAPTERINFO::default(); 16];
    let mut list = D3DKMT_ENUMADAPTERS2 {
        NumAdapters: cards.len() as u32,
        pAdapters: cards.as_mut_ptr(),
    };
    if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for card in &cards[..list.NumAdapters as usize] {
        let flags = adapter_type(card.hAdapter);
        let _ = unsafe {
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
                hAdapter: card.hAdapter,
            })
        };
        super::clipboard::drag::trace(format_args!(
            "gpu flags={flags:?} sources={}",
            card.NumOfSources
        ));
        if !flags.is_some_and(hardware) {
            continue;
        }
        let id = (card.AdapterLuid.LowPart, card.AdapterLuid.HighPart);
        let query = statistics(id, D3DKMT_QUERYSTATISTICS_ADAPTER, 0);
        let engines = query.map_or(0, |query| unsafe {
            query.QueryResult.AdapterInformation.NodeCount
        });
        if engines > 0 && !found.iter().any(|(known, _)| *known == id) {
            found.push((id, engines.min(64)));
        }
    }
    found
}

fn running_time(card: LUIDParts, engine: u32) -> Option<u64> {
    let query = statistics(card, D3DKMT_QUERYSTATISTICS_NODE, engine)?;
    let running = unsafe {
        query
            .QueryResult
            .NodeInformation
            .GlobalInformation
            .RunningTime
    };
    u64::try_from(running).ok()
}

fn statistics(
    card: LUIDParts,
    kind: D3DKMT_QUERYSTATISTICS_TYPE,
    engine: u32,
) -> Option<D3DKMT_QUERYSTATISTICS> {
    let mut query: D3DKMT_QUERYSTATISTICS = unsafe { std::mem::zeroed() };
    query.Type = kind;
    query.AdapterLuid = LUID {
        LowPart: card.0,
        HighPart: card.1,
    };
    query.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: engine };
    unsafe { D3DKMTQueryStatistics(&raw mut query) }
        .is_ok()
        .then_some(query)
}

/// Real cards that are connected. Virtual ones would count the same bytes again.
fn network_cards() -> Vec<u64> {
    let mut table = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table) != ERROR_SUCCESS || table.is_null() {
            return Vec::new();
        }
        let rows =
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        const HARDWARE: u8 = 1;
        let is_real =
            |row: &&MIB_IF_ROW2| row.InterfaceAndOperStatusFlags._bitfield & HARDWARE != 0;
        let connected = rows
            .iter()
            .filter(is_real)
            .filter(|row| row.OperStatus == IfOperStatusUp);
        let found = connected.map(|row| row.InterfaceLuid.Value).collect();
        FreeMibTable(table.cast());
        found
    }
}

fn traffic(card: u64) -> (u64, u64) {
    let mut row = MIB_IF_ROW2::default();
    row.InterfaceLuid.Value = card;
    let known = unsafe { GetIfEntry2(&mut row) } == ERROR_SUCCESS;
    if known {
        (row.InOctets, row.OutOctets)
    } else {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn counters(at: Instant, scale: u64) -> Counters {
        Counters {
            cards: Vec::new(),
            at,
            idle: 60 * scale,
            busy_and_idle: 100 * scale,
            memory_used: 4,
            memory: 8,
            received: 3_000 * scale,
            sent: 500 * scale,
        }
    }

    #[test]
    fn a_load_is_the_difference_of_two_moments() {
        let start = Instant::now();
        let load = counters(start + Duration::from_secs(1), 2).since(&counters(start, 1));
        assert!((load.processor - 0.4).abs() < 0.001);
        assert_eq!((load.received, load.sent), (3_000, 500));
    }

    #[test]
    fn busy_engines_are_asked_always_and_the_others_in_turn() {
        let shares = [0.0, 0.5, 0.0, 0.0, 0.0, 0.0];
        let mut next = 0;
        assert_eq!(turn(&shares, 3, &mut next), [1, 0, 2, 3]);
        assert_eq!(turn(&shares, 3, &mut next), [1, 4, 5, 0]);
        assert_eq!(turn(&shares, 3, &mut next), [1, 2, 3, 4]);
        assert_eq!(turn(&[1.0, 1.0], 3, &mut next), [0, 1]);
        assert!(turn(&[], 3, &mut next).is_empty());
    }

    #[test]
    fn display_sources_do_not_establish_hardware_rendering() {
        assert!(!hardware(0b010)); // display only
        assert!(!hardware(0b101)); // software renderer
        assert!(!hardware(0b111)); // software with a display
        assert!(hardware(0b001)); // render-only GPU
        assert!(hardware(0b011)); // renders and displays
    }

    #[test]
    fn a_new_or_reset_meter_cannot_show_a_full_ring_from_its_first_count() {
        let at = Instant::now();
        let mut meter = Graphics::new(Vec::new());
        for number in 0..2 {
            meter.engines.push(Engine {
                card: (0, 0),
                number,
                sample: None,
                share: None,
            });
        }
        let first = 60_000_000;
        assert_eq!(meter.share(), None);
        for engine in &mut meter.engines {
            engine.observe(Some(first), at);
        }
        assert_eq!(meter.share(), None);
        let second = at + STEP;
        meter.engines[0].observe(Some(first + 2_500_000), second);
        meter.engines[1].observe(Some(first + 5_000_000), second);
        assert_eq!(meter.share(), Some(0.5)); // busiest engine, never their sum
        meter.engines[0].observe(None, second + STEP);
        meter.engines[1].observe(Some(10), second + STEP);
        assert_eq!(meter.share(), None);
        meter.engines[0].observe(Some(first * 2), second + 2 * STEP);
        meter.engines[1].observe(Some(10), second + 2 * STEP);
        assert_eq!(meter.share(), Some(0.0));
    }

    #[test]
    fn a_card_is_asked_now_and_then() {
        let mut meter = CardMeter::start();
        std::thread::sleep(Duration::from_millis(30));
        let share = meter.share();
        assert_eq!(share.is_none(), graphics_cards().is_empty());
        assert!(share.is_none_or(|share| (0.0..=1.0).contains(&share)));
    }

    #[test]
    fn nothing_is_measured_while_nobody_looks() {
        let (tell, told) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tell.send(event);
        });
        let load = Load::new(sink);
        assert!(lock(&load.thread).is_none());
        let watch = load.watch().unwrap();
        let Event::Load(state) = told.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!()
        };
        assert!((0.0..=1.0).contains(&state.processor));
        assert!(state.memory_used > 0 && state.memory_used < state.memory);
        drop(watch);
        told.try_iter().count();
        assert!(told.recv_timeout(Duration::from_millis(1_300)).is_err());
        let _again = load.watch().unwrap();
        assert!(told.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
