//! Random access to regular files. All offsets are byte positions.
use std::{
    fmt::Write,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub const PAGE: u64 = 4096;
pub const HEX_PAGE: u64 = 512;
const BLOCK: usize = 128 * 1024;

pub fn open(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

pub fn read(file: &mut File, start: u64, len: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(len.min(PAGE) + 3).read_to_end(&mut data)?;
    Ok(data)
}

// Include a character starting on this page even when its tail is on the next one.
pub fn text(data: &[u8], start: u64) -> String {
    let mut end = data.len().min(PAGE as usize);
    while end < data.len() && data[end] & 0xc0 == 0x80 {
        end += 1;
    }
    let mut slice = &data[..end];
    if start > 0 {
        while slice.first().is_some_and(|b| b & 0xc0 == 0x80) {
            slice = &slice[1..];
        }
    }
    String::from_utf8_lossy(slice).replace('\0', "␀")
}

pub fn hex(data: &[u8], start: u64) -> String {
    let mut out = String::new();
    for (i, line) in data[..data.len().min(HEX_PAGE as usize)]
        .chunks(16)
        .enumerate()
    {
        write!(out, "{:08X}  ", start + i as u64 * 16).unwrap();
        for j in 0..16 {
            if let Some(b) = line.get(j) {
                write!(out, "{b:02X} ").unwrap()
            } else {
                out.push_str("   ")
            }
        }
        out.push(' ');
        for &b in line {
            out.push(if b.is_ascii_graphic() || b == 32 {
                b as char
            } else {
                '.'
            })
        }
        out.push('\n');
    }
    out
}

pub fn find(
    file: &mut File,
    start: u64,
    needle: &[u8],
    cancel: impl Fn() -> bool,
) -> io::Result<Option<u64>> {
    if needle.is_empty() || needle.len() > PAGE as usize {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let size = file.metadata()?.len();
    let start = start.min(size);
    file.seek(SeekFrom::Start(start))?;
    if let Some(hit) = scan(file.take(size - start), needle, &cancel)? {
        return Ok(Some(start + hit));
    }
    if start == 0 || cancel() {
        return Ok(None);
    }
    // Wrap once. Include the tail of a match beginning just before start.
    file.rewind()?;
    scan(
        file.take((start + needle.len() as u64 - 1).min(size)),
        needle,
        cancel,
    )
}

fn scan(mut file: impl Read, needle: &[u8], cancel: impl Fn() -> bool) -> io::Result<Option<u64>> {
    let finder = memchr::memmem::Finder::new(needle);
    let mut buf = vec![0; BLOCK + needle.len()];
    let mut tail = 0;
    let mut base = 0;
    while !cancel() {
        let n = file.read(&mut buf[tail..tail + BLOCK])?;
        if n == 0 {
            break;
        }
        let end = tail + n;
        if let Some(at) = finder.find(&buf[..end]) {
            return Ok(Some(base + at as u64));
        }
        tail = end.min(needle.len() - 1);
        buf.copy_within(end - tail..end, 0);
        base += (end - tail) as u64;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn gigabyte() {
        let mut f = tempfile::tempfile().unwrap();
        let size = 1 << 30;
        f.set_len(size).unwrap();
        f.seek(SeekFrom::End(-3)).unwrap();
        f.write_all(b"end").unwrap();
        assert_eq!(read(&mut f, 0, PAGE).unwrap().len(), 4099);
        assert_eq!(read(&mut f, size - 3, PAGE).unwrap(), b"end");
        assert_eq!(
            find(&mut f, size - 100, b"end", || false).unwrap(),
            Some(size - 3)
        );
    }
    #[test]
    fn boundary() {
        let mut f = tempfile::tempfile().unwrap();
        f.seek(SeekFrom::Start(BLOCK as u64 - 1)).unwrap();
        f.write_all(b"ababa").unwrap();
        assert_eq!(
            find(&mut f, 0, b"aba", || false).unwrap(),
            Some(BLOCK as u64 - 1)
        );
        assert_eq!(
            find(&mut f, BLOCK as u64, b"aba", || false).unwrap(),
            Some(BLOCK as u64 + 1)
        );
        assert_eq!(find(&mut f, 0, b"aba", || true).unwrap(), None);
        assert_eq!(find(&mut f, 0, b"xyz", || false).unwrap(), None);
    }
    #[test]
    fn unicode_pages() {
        let s = "a".repeat(4095) + "🙂b";
        assert_eq!(
            text(&s.as_bytes()[..4099], 0) + &text(&s.as_bytes()[4096..], 4096),
            s
        );
    }
    #[test]
    fn dump() {
        let h = hex(b"A\0\xff", 512);
        assert!(h.starts_with("00000200  41 00 FF"));
        assert!(h.ends_with("A..\n"));
        assert_eq!(hex(&[0; 515], 0).lines().count(), 32);
    }
}
