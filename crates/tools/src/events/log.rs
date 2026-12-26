//! The event query and its handles stay on the worker that opened them.
use crate::{
    admin::{Result, msg},
    frame::tr,
};
use chrono::{DateTime, Local};
use std::path::Path;
use windows::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS},
    System::EventLog::*,
};
use windows::core::{HSTRING, PCWSTR};

struct Handle(EVT_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = EvtClose(self.0);
        }
    }
}

pub fn channels() -> Result<Vec<String>> {
    let channels = Handle(unsafe { EvtOpenChannelEnum(None, 0) }.map_err(msg)?);
    let mut items = Vec::new();
    let mut name = vec![0; 256];
    loop {
        let mut used = 0;
        match unsafe { EvtNextChannelPath(channels.0, Some(&mut name), &mut used) } {
            Ok(()) => items.push(String::from_utf16_lossy(&name[..used.saturating_sub(1) as usize])),
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => name.resize(used as usize, 0),
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(e) => return Err(msg(e)),
        }
    }
    let top = ["Application", "Security", "Setup", "System", "ForwardedEvents"];
    items.sort_by_cached_key(|s| (top.iter().position(|&n| n == s).unwrap_or(top.len()), s.to_lowercase()));
    Ok(items)
}

#[derive(Clone)]
pub struct Source {
    pub path: String,
    pub file: bool,
    pub filter: String,
    pub reverse: bool,
}

impl Default for Source {
    fn default() -> Self {
        Self { path: "System".into(), file: false, filter: String::new(), reverse: true }
    }
}

fn filter(input: &str) -> Result<String> {
    let s = input.trim();
    if s.is_empty() || s.starts_with('*') || s.starts_with("<QueryList") {
        return Ok(if s.is_empty() { "*".into() } else { s.into() });
    }
    let bad = || tr("이벤트 ID, 공급자 이름 또는 XPath를 입력해 주세요", "Enter event IDs, a provider name or XPath").to_owned();
    if s.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ')) {
        let ids = s
            .split(',')
            .map(|id| id.trim().parse::<u16>().map(|n| format!("EventID={n}")).map_err(|_| bad()))
            .collect::<Result<Vec<_>>>()?;
        return Ok(format!("*[System[{}]]", ids.join(" or ")));
    }
    let quote = if !s.contains('\'') {
        "'"
    } else if !s.contains('"') {
        "\""
    } else {
        return Err(bad());
    };
    Ok(format!("*[System[Provider[@Name={quote}{s}{quote}]]]"))
}

impl Source {
    pub fn export(&self, target: &Path) -> Result<()> {
        let source = if self.file { EvtExportLogFilePath } else { EvtExportLogChannelPath };
        if self.file
            && target.exists()
            && std::fs::canonicalize(&self.path).map_err(msg)? == target.canonicalize().map_err(msg)?
        {
            return Err(tr("원본 로그와 다른 파일을 선택해 주세요", "Choose a file other than the source log.").into());
        }
        let temporary = target.with_file_name(format!(
            ".tsuta-{}-{}.evtx",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        unsafe {
            EvtExportLog(
                None,
                &HSTRING::from(&self.path),
                &HSTRING::from(filter(&self.filter)?),
                &HSTRING::from(temporary.as_os_str()),
                source.0,
            )
        }
        .map_err(msg)?;
        if let Err(e) = std::fs::rename(&temporary, target) {
            let _ = std::fs::remove_file(temporary);
            return Err(msg(e));
        }
        Ok(())
    }

    pub fn clear(&self, backup: &Path) -> Result<()> {
        if self.file {
            return Err(tr("저장된 로그예요", "Saved log").into());
        }
        unsafe { EvtClearLog(None, &HSTRING::from(&self.path), &HSTRING::from(backup.as_os_str()), 0) }.map_err(msg)
    }
}

pub struct Query {
    events: Handle,
    page: Vec<Handle>,
}

pub const PAGE: usize = 100;

impl Query {
    pub fn new(source: &Source) -> Result<Self> {
        let flags = if source.file { EvtQueryFilePath } else { EvtQueryChannelPath };
        let order = if source.reverse { EvtQueryReverseDirection } else { EvtQueryForwardDirection };
        let path = HSTRING::from(&source.path);
        let xpath = HSTRING::from(filter(&source.filter)?);
        let events = Handle(unsafe { EvtQuery(None, &path, &xpath, flags.0 | order.0) }.map_err(msg)?);
        Ok(Self { events, page: Vec::new() })
    }

    pub fn page(&mut self, n: usize) -> Result<(Vec<Record>, bool)> {
        if n != 0 || !self.page.is_empty() {
            unsafe { EvtSeek(self.events.0, (n * PAGE) as i64, None, None, EvtSeekRelativeToFirst.0 | EvtSeekStrict.0) }
                .map_err(msg)?;
        }
        let mut handles = Vec::new();
        let mut batch = [0isize; PAGE + 1];
        while handles.len() < batch.len() {
            let mut count = 0;
            let length = batch.len() - handles.len();
            match unsafe { EvtNext(self.events.0, &mut batch[..length], u32::MAX, 0, &mut count) } {
                Ok(()) if count == 0 => break,
                Ok(()) => handles.extend(batch[..count as usize].iter().map(|&h| Handle(EVT_HANDLE(h)))),
                Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
                Err(e) => return Err(msg(e)),
            }
        }
        let more = handles.len() > PAGE;
        handles.truncate(PAGE);
        let records = handles.iter().map(|h| Record::new(xml(h)?)).collect::<Result<Vec<_>>>()?;
        self.page = handles;
        Ok((records, more))
    }

    pub fn message(&self, index: usize, provider: &str) -> Result<String> {
        let event = self.page.get(index).ok_or_else(|| tr("새로 고침해 주세요", "Refresh the page").to_owned())?;
        let metadata =
            Handle(unsafe { EvtOpenPublisherMetadata(None, &HSTRING::from(provider), PCWSTR::null(), 0, 0) }.map_err(msg)?);
        let mut buffer = vec![0; 1024];
        let mut used = 0;
        loop {
            match unsafe {
                EvtFormatMessage(Some(metadata.0), Some(event.0), 0, None, EvtFormatMessageEvent.0, Some(&mut buffer), &mut used)
            } {
                Ok(()) => return Ok(String::from_utf16_lossy(&buffer[..used as usize]).trim_end_matches('\0').to_owned()),
                Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => buffer.resize(used as usize, 0),
                Err(e) => return Err(msg(e)),
            }
        }
    }
}

fn xml(event: &Handle) -> Result<String> {
    let mut data = vec![0u16; 1024];
    let (mut used, mut count) = (0, 0);
    loop {
        let capacity = size_of_val(&data[..]) as u32;
        match unsafe {
            EvtRender(None, event.0, EvtRenderEventXml.0, capacity, Some(data.as_mut_ptr().cast()), &mut used, &mut count)
        } {
            Ok(()) => return Ok(String::from_utf16_lossy(&data[..(used as usize / 2).saturating_sub(1)])),
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => data.resize((used as usize).div_ceil(2), 0),
            Err(e) => return Err(msg(e)),
        }
    }
}

pub struct Record {
    pub date: String,
    pub level: u8,
    pub provider: String,
    pub id: String,
    pub record: String,
    pub computer: String,
    pub xml: String,
}

impl Record {
    pub fn new(xml: String) -> Result<Self> {
        let doc = roxmltree::Document::parse(&xml).map_err(msg)?;
        let Some(system) = doc.root_element().children().find(|n| n.has_tag_name("System")) else {
            return Err(tr("이벤트 정보를 찾지 못했어요", "Missing event system data").into());
        };
        let node = |name: &str| system.children().find(|n| n.has_tag_name(name));
        let text = |name: &str| node(name).and_then(|n| n.text()).unwrap_or_default().to_owned();
        let stamp = node("TimeCreated").and_then(|n| n.attribute("SystemTime")).unwrap_or_default();
        let date = DateTime::parse_from_rfc3339(stamp)
            .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|_| stamp.into());
        let provider = node("Provider").and_then(|n| n.attribute("Name")).unwrap_or_default().to_owned();
        Ok(Self {
            date,
            level: text("Level").parse().unwrap_or_default(),
            provider,
            id: text("EventID"),
            record: text("EventRecordID"),
            computer: text("Computer"),
            xml,
        })
    }

    pub fn level(&self, compact: bool) -> &'static str {
        match self.level {
            1 => tr("위험", "Critical"),
            2 => tr("오류", "Error"),
            3 if compact => tr("경고", "Warn"),
            3 => tr("경고", "Warning"),
            4 if compact => tr("정보", "Info"),
            4 => tr("정보", "Information"),
            5 => tr("자세히", "Verbose"),
            _ => tr("기록", "Log"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_and_namespaced_records() {
        assert_eq!(filter("42, 7").unwrap(), "*[System[EventID=42 or EventID=7]]");
        assert!(filter("65536").is_err());
        let event=Record::new(r#"<Event xmlns="urn:event"><System><Provider Name="A &amp; B"/><Level>3</Level><EventID>7</EventID></System></Event>"#.into()).unwrap();
        assert_eq!((&event.provider[..], event.level, &event.id[..]), ("A & B", 3, "7"));
    }

    #[test]
    #[ignore = "reads system logs, emits counts only"]
    fn page_system_events() {
        let now = std::time::Instant::now();
        let mut query = Query::new(&Source::default()).unwrap();
        let (first, more) = query.page(0).unwrap();
        println!("events={} elapsed={:?}", first.len(), now.elapsed());
        if let Some(file) = std::env::var_os("TSUTA_ADMIN_ARCHIVE") {
            assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
            assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
            let file = std::path::PathBuf::from(file);
            let source =
                Source { filter: format!("*[System[EventRecordID={}]]", first.first().unwrap().record), ..Default::default() };
            source.export(&file).unwrap();
            let saved = Source { path: file.to_string_lossy().into_owned(), file: true, ..Default::default() };
            let (records, more) = Query::new(&saved).unwrap().page(0).unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].record, first[0].record);
            assert!(!more);
            assert!(saved.export(&file).is_err());
        }
        if more {
            let (second, _) = query.page(1).unwrap();
            assert!(!second.is_empty());
            assert_ne!(first[0].record, second[0].record);
            assert_eq!(first[0].record, query.page(0).unwrap().0[0].record);
        }
        assert!(!channels().unwrap().is_empty());
    }
}
