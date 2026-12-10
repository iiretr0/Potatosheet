//! A minimal ZIP writer and reader for xlsx and ods files.
//!
//! Entries are STORED (not compressed), which every spreadsheet program
//! accepts. That keeps this writer small and dependency-free; files are
//! larger than ones compressed by Excel.

use std::time::SystemTime;

use crate::settings::civil_from_days;

/// CRC-32 (IEEE 802.3), as ZIP requires.
fn crc32(data: &[u8]) -> u32 {
    const fn table() -> [u32; 256] {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    }
    static TABLE: [u32; 256] = table();
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

/// MS-DOS date and time fields for "now" (UTC).
fn dos_time(now: SystemTime) -> (u16, u16) {
    let secs = now.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    let date = (((y.clamp(1980, 2107) - 1980) as u16) << 9) | ((m as u16) << 5) | d as u16;
    let time = (((t / 3600) as u16) << 11) | ((((t / 60) % 60) as u16) << 5) | ((t % 60) / 2) as u16;
    (time, date)
}

struct Entry {
    name: String,
    crc: u32,
    /// 0 stored, 8 deflated.
    method: u16,
    packed: u32,
    size: u32,
    offset: u32,
}

/// Compression level: fast, and most of the size saving (XML shrinks ~10x).
const LEVEL: u8 = 5;

pub struct ZipWriter {
    out: Vec<u8>,
    entries: Vec<Entry>,
    time: u16,
    date: u16,
}

impl Default for ZipWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl ZipWriter {
    pub fn new() -> Self {
        let (time, date) = dos_time(SystemTime::now());
        ZipWriter { out: Vec::new(), entries: Vec::new(), time, date }
    }

    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    /// Add a file, compressed when that makes it smaller. Names use `/`
    /// and are written as UTF-8.
    pub fn add(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        let size = u32::try_from(data.len()).map_err(|_| format!("'{}' is too large for a ZIP file", name))?;
        let offset = u32::try_from(self.out.len()).map_err(|_| "The file is too large (over 4 GB)".to_string())?;
        let crc = crc32(data);
        // Pictures are compressed already; small parts are not worth it.
        let deflated = (data.len() > 256).then(|| miniz_oxide::deflate::compress_to_vec(data, LEVEL)).filter(|d| d.len() < data.len());
        let (method, body): (u16, &[u8]) = match &deflated {
            Some(d) => (8, d),
            None => (0, data),
        };
        let packed = body.len() as u32;
        self.u32(0x0403_4b50); // local file header
        self.u16(20); // version needed
        self.u16(0x0800); // UTF-8 names
        self.u16(method);
        self.u16(self.time);
        self.u16(self.date);
        self.u32(crc);
        self.u32(packed);
        self.u32(size);
        self.u16(name.len() as u16);
        self.u16(0); // extra length
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(body);
        self.entries.push(Entry { name: name.to_string(), crc, method, packed, size, offset });
        Ok(())
    }

    /// Write the central directory and return the finished archive.
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if self.entries.len() > usize::from(u16::MAX) {
            return Err("Too many parts for a ZIP file".to_string());
        }
        let dir_start = u32::try_from(self.out.len()).map_err(|_| "The file is too large (over 4 GB)".to_string())?;
        let entries = std::mem::take(&mut self.entries);
        for e in &entries {
            self.u32(0x0201_4b50); // central directory header
            self.u16(20); // version made by
            self.u16(20); // version needed
            self.u16(0x0800);
            self.u16(e.method);
            self.u16(self.time);
            self.u16(self.date);
            self.u32(e.crc);
            self.u32(e.packed);
            self.u32(e.size);
            self.u16(e.name.len() as u16);
            self.u16(0); // extra
            self.u16(0); // comment
            self.u16(0); // disk
            self.u16(0); // internal attributes
            self.u32(0); // external attributes
            self.u32(e.offset);
            self.out.extend_from_slice(e.name.as_bytes());
        }
        let dir_size = self.out.len() as u32 - dir_start;
        self.u32(0x0605_4b50); // end of central directory
        self.u16(0);
        self.u16(0);
        self.u16(entries.len() as u16);
        self.u16(entries.len() as u16);
        self.u32(dir_size);
        self.u32(dir_start);
        self.u16(0);
        Ok(self.out)
    }
}

/// Reads entries of an archive by name. Handles STORED and DEFLATE
/// entries, which is what spreadsheet programs write.
pub struct ZipReader<'a> {
    data: &'a [u8],
    /// Name → (method, compressed size, uncompressed size, local header offset).
    entries: Vec<(String, u16, usize, usize, usize)>,
}

fn le16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

impl<'a> ZipReader<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self, String> {
        let bad = || "Not a ZIP file, or a damaged one".to_string();
        // The end-of-central-directory record sits in the last 64 KB + 22 bytes.
        let search_from = data.len().saturating_sub(65_557);
        let eocd = (search_from..data.len().saturating_sub(21))
            .rev()
            .find(|&i| le32(data, i) == Some(0x0605_4b50))
            .ok_or_else(bad)?;
        let count = le16(data, eocd + 10).ok_or_else(bad)? as usize;
        let mut at = le32(data, eocd + 16).ok_or_else(bad)? as usize;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            if le32(data, at) != Some(0x0201_4b50) {
                return Err(bad());
            }
            let method = le16(data, at + 10).ok_or_else(bad)?;
            let packed = le32(data, at + 20).ok_or_else(bad)? as usize;
            let size = le32(data, at + 24).ok_or_else(bad)? as usize;
            let name_len = le16(data, at + 28).ok_or_else(bad)? as usize;
            let extra_len = le16(data, at + 30).ok_or_else(bad)? as usize;
            let comment_len = le16(data, at + 32).ok_or_else(bad)? as usize;
            let offset = le32(data, at + 42).ok_or_else(bad)? as usize;
            let name = data.get(at + 46..at + 46 + name_len).ok_or_else(bad)?;
            entries.push((String::from_utf8_lossy(name).replace('\\', "/"), method, packed, size, offset));
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(ZipReader { data, entries })
    }

    /// The bytes of `name` (matched without regard to case), if present.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let name = name.trim_start_matches('/');
        let Some((_, method, packed, size, offset)) = self.entries.iter().find(|e| e.0.eq_ignore_ascii_case(name)) else {
            return Ok(None);
        };
        let bad = || format!("'{}' in the archive is damaged", name);
        if le32(self.data, *offset) != Some(0x0403_4b50) {
            return Err(bad());
        }
        let start = offset + 30 + le16(self.data, offset + 26).ok_or_else(bad)? as usize + le16(self.data, offset + 28).ok_or_else(bad)? as usize;
        let body = self.data.get(start..start + packed).ok_or_else(bad)?;
        match method {
            0 => Ok(Some(body.to_vec())),
            8 => {
                let out = miniz_oxide::inflate::decompress_to_vec_with_limit(body, size.saturating_add(1)).map_err(|_| bad())?;
                if out.len() != *size {
                    return Err(bad());
                }
                Ok(Some(out))
            }
            m => Err(format!("'{}' uses an unsupported compression method ({})", name, m)),
        }
    }

    /// Names of the entries, in archive order.
    #[cfg(test)]
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.0.as_str())
    }

    /// The bytes of `name` as text.
    pub fn read_text(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.read(name)?.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compresses_and_reads_back() {
        let text = "<row><c r=\"A1\"><v>1</v></c></row>".repeat(500);
        let mut z = ZipWriter::new();
        z.add("sheet.xml", text.as_bytes()).unwrap();
        let bytes = z.finish().unwrap();
        assert!(bytes.len() < text.len() / 5, "{} bytes", bytes.len());
        let r = ZipReader::new(&bytes).unwrap();
        assert_eq!(r.read_text("sheet.xml").unwrap().unwrap(), text);
    }

    #[test]
    fn reads_back() {
        let mut z = ZipWriter::new();
        z.add("a.xml", b"<a/>").unwrap();
        z.add("xl/b.xml", b"hello").unwrap();
        let bytes = z.finish().unwrap();
        let r = ZipReader::new(&bytes).unwrap();
        assert_eq!(r.read("XL/B.xml").unwrap().unwrap(), b"hello");
        assert_eq!(r.read_text("/a.xml").unwrap().unwrap(), "<a/>");
        assert_eq!(r.read("missing").unwrap(), None);
        assert!(ZipReader::new(b"not a zip").is_err());
    }

    #[test]
    fn reads_deflated_entries() {
        // A one-entry archive holding "hello hello hello\n" compressed with DEFLATE.
        let packed = [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x90, 0x5c, 0x00];
        let name = b"t.txt";
        let mut d = Vec::new();
        d.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        d.extend_from_slice(&[20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        d.extend_from_slice(&0u32.to_le_bytes()); // crc (not checked)
        d.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        d.extend_from_slice(&18u32.to_le_bytes());
        d.extend_from_slice(&(name.len() as u16).to_le_bytes());
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(name);
        d.extend_from_slice(&packed);
        let dir = d.len() as u32;
        d.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        d.extend_from_slice(&[20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        d.extend_from_slice(&18u32.to_le_bytes());
        d.extend_from_slice(&(name.len() as u16).to_le_bytes());
        d.extend_from_slice(&[0; 12]);
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(name);
        let dir_size = d.len() as u32 - dir;
        d.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        d.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        d.extend_from_slice(&dir_size.to_le_bytes());
        d.extend_from_slice(&dir.to_le_bytes());
        d.extend_from_slice(&[0, 0]);
        let r = ZipReader::new(&d).unwrap();
        assert_eq!(r.read_text("t.txt").unwrap().unwrap(), "hello hello hello\n");
    }

    #[test]
    fn crc_matches_reference() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn layout() {
        let mut z = ZipWriter::new();
        z.add("mimetype", b"hello").unwrap();
        z.add("dir/ü.xml", b"<x/>").unwrap();
        let bytes = z.finish().unwrap();
        assert_eq!(&bytes[..4], &[0x50, 0x4b, 0x03, 0x04]);
        // The first entry's data follows its 30-byte header and name directly
        // (ods needs an uncompressed `mimetype` first).
        assert_eq!(&bytes[30..38], b"mimetype");
        assert_eq!(&bytes[38..43], b"hello");
        let eocd = bytes.len() - 22;
        assert_eq!(&bytes[eocd..eocd + 4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]), 2);
    }
}
