//! A regular expression may span any number of lines or edit boundaries.
//! Keep the original view whenever possible. Flatten only fragmented or
//! non-UTF-8 documents, spilling to an automatically deleted file.
use super::document::Document;
use super::encoding::Encoding;
use super::tr;
use memmap2::Mmap;
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::OpenOptionsExt;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE};

const BLOCK: usize = 64 * 1024;

enum Storage<'a> {
    Original(&'a [u8]),
    Block(Vec<u8>),
    Temporary(Mmap),
}

pub struct Search<'a> {
    storage: Storage<'a>,
    pub start: usize,
    codec: Encoding,
}

fn direct(codec: Encoding) -> bool {
    matches!(codec, Encoding::Utf8 | Encoding::Utf8Bom)
}

impl<'a> Search<'a> {
    pub fn new(doc: &'a Document, start: usize) -> io::Result<Self> {
        let codec = doc.encoding();
        if direct(codec)
            && let Some(original) = doc.contiguous()
        {
            return Ok(Self { storage: Storage::Original(original), start, codec });
        }
        let mut offset = 0;
        let mut fill = |out: &mut dyn Write| -> io::Result<()> {
            if direct(codec) {
                doc.write_bytes(out)?;
                offset = start;
                return Ok(());
            }
            let mut at = 0;
            while at < doc.len() {
                let block = doc.bytes(at..(at + BLOCK + 4).min(doc.len()));
                let mut next = 0;
                let mut text = String::with_capacity(block.len());
                while next < block.len().min(BLOCK) {
                    let (ch, size) = codec.scalar(&block[next..]);
                    if codec.width(ch) != size {
                        return Err(io::Error::other(tr("인코딩을 확인해 주세요.", "Check the text encoding.")));
                    }
                    if at + next < start {
                        offset += ch.len_utf8();
                    }
                    text.push(ch);
                    next += size;
                }
                out.write_all(text.as_bytes())?;
                at += next;
            }
            Ok(())
        };
        let storage = if doc.len() <= BLOCK {
            let mut bytes = Vec::with_capacity(doc.len());
            fill(&mut bytes)?;
            Storage::Block(bytes)
        } else {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = if cfg!(test) {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tools-fixtures");
                std::fs::create_dir_all(&path)?;
                path
            } else {
                std::env::temp_dir()
            };
            let file = OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0 | FILE_ATTRIBUTE_TEMPORARY.0)
                .open(dir.join(format!("tsuta-find-{}-{n}.tmp", std::process::id())))?;
            {
                let mut writer = BufWriter::new(&file);
                fill(&mut writer)?;
                writer.flush()?;
            }
            // No other handle can open this file. Its last writer is finished
            // and Windows retains the data until the view is destroyed.
            Storage::Temporary(unsafe { Mmap::map(&file)? })
        };
        Ok(Self { storage, start: offset, codec })
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.storage {
            Storage::Original(v) => v,
            Storage::Block(v) => v,
            Storage::Temporary(v) => v,
        }
    }

    /// Results arrive in order. Convert each gap once, not the entire prefix
    /// for each match. Reject byte patterns that split a Unicode scalar.
    pub fn offsets(&self) -> impl FnMut(usize) -> io::Result<usize> + '_ {
        let bytes = self.bytes();
        let mut original = 0;
        let mut previous = 0;
        move |at| {
            if direct(self.codec) {
                if bytes.get(at).is_some_and(|b| (0x80..0xc0).contains(b)) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                return Ok(at);
            }
            let text = std::str::from_utf8(&bytes[previous..at]).map_err(io::Error::other)?;
            original += text.chars().map(|ch| self.codec.width(ch)).sum::<usize>();
            previous = at;
            Ok(original)
        }
    }
}
