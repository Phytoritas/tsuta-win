use std::io;
use std::path::Path;

#[derive(Debug, PartialEq)]
pub struct Cue {
    start: i64,
    end: i64,
    text: String,
}

pub fn load(path: &Path) -> io::Result<Vec<Cue>> {
    let bytes = std::fs::read(path)?;
    let encoding = encoding_rs::Encoding::for_bom(&bytes)
        .map(|(e, _)| e)
        .unwrap_or_else(|| if std::str::from_utf8(&bytes).is_ok() { encoding_rs::UTF_8 } else { encoding_rs::EUC_KR });
    let (text, _, _) = encoding.decode(&bytes);
    let cues = parse(&text);
    if cues.is_empty() {
        return Err(io::Error::other(crate::frame::tr(
            "SRT 또는 WebVTT 자막이 필요해요.",
            "Choose an SRT or WebVTT subtitle file.",
        )));
    }
    Ok(cues)
}

fn timestamp(s: &str) -> Option<i64> {
    let mut parts = s.trim().split(':').rev();
    let (s, fraction) = parts.next()?.split_once([',', '.'])?;
    let min = parts.next()?.parse::<i64>().ok()?;
    let hour = parts.next().unwrap_or("0").parse::<i64>().ok()?;
    let sec = s.parse::<i64>().ok()?;
    if parts.next().is_some() || hour < 0 || !(0..60).contains(&min) || !(0..60).contains(&sec) || fraction.len() != 3 {
        return None;
    }
    let ms = fraction.parse::<i64>().ok()?;
    hour.checked_mul(3_600_000)?.checked_add(min * 60_000 + sec * 1000 + ms)
}

fn parse(text: &str) -> Vec<Cue> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut result = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines();
        let Some((start, end)) = lines.find_map(|line| line.split_once("-->")) else { continue };
        let (Some(start), Some(end)) = (timestamp(start), end.split_whitespace().next().and_then(timestamp)) else { continue };
        let text = lines.map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        if !text.is_empty() && end > start {
            result.push(Cue { start, end, text });
        }
    }
    result.sort_by_key(|c| c.start);
    result
}

pub fn at(cues: &[Cue], ms: i64) -> &str {
    let last = cues.partition_point(|c| c.start <= ms);
    cues[..last].last().filter(|cue| ms < cue.end).map_or("", |cue| &cue.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamps_are_half_open_in_both_formats() {
        let srt = parse("1\r\n00:00:01,005 --> 00:00:03,010\r\n첫 줄\r\n다음 줄");
        assert_eq!(at(&srt, 1004), "");
        assert_eq!(at(&srt, 1005), "첫 줄\n다음 줄");
        assert_eq!(at(&srt, 3010), "");
        let vtt = parse("WEBVTT\n\n00:12.345 --> 00:13.000 align:left\nMoon");
        assert_eq!(at(&vtt, 12345), "Moon");
    }
}
