//! Serialize file clipboard access off the event loop. Keep the X11 selection owner alive.
use fm_core::{paste::PasteFile, Clipboard};
pub enum Content {
    Files(Clipboard),
    New(PasteFile),
}
fn preferred(types: &std::collections::HashSet<String>) -> Option<&'static str> {
    [
        GNOME,
        URI,
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/bmp",
        "text/plain;charset=utf-8",
        "text/plain;charset=UTF-8",
        "UTF8_STRING",
        "text/plain",
    ]
    .into_iter()
    .find(|t| types.contains(*t))
}
use percent_encoding::{percent_decode, percent_encode, NON_ALPHANUMERIC};
use std::{
    io::Read,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::{mpsc, OnceLock},
};
use wl_clipboard_rs::{copy, paste};
const KDE: &str = "application/x-kde-cutselection";
fn own_cut() -> String {
    format!("application/x-slintcommander-cut-{}", std::process::id())
}
const URI: &str = "text/uri-list";
const GNOME: &str = "x-special/gnome-copied-files";
const LIMIT: u64 = 8 * 1024 * 1024;
const EMPTY: &str = "Clipboard has no supported files, image or text";
const UNAVAILABLE: &str = "System clipboard unavailable";
type Result<T> = std::result::Result<T, &'static str>;
pub(crate) fn encode(paths: &[PathBuf]) -> String {
    const SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'.')
        .remove(b'-')
        .remove(b'_')
        .remove(b'~');
    paths
        .iter()
        .map(|p| format!("file://{}", percent_encode(p.as_os_str().as_bytes(), SET)))
        .collect::<Vec<_>>()
        .join("\n")
}
pub(crate) fn decode(raw: &[u8], gnome: bool) -> Result<Vec<PathBuf>> {
    let mut lines = raw
        .split(|&b| b == b'\n')
        .map(|s| s.strip_suffix(b"\r").unwrap_or(s));
    if gnome && !matches!(lines.next(), Some(b"copy" | b"cut")) {
        return Err(EMPTY);
    }
    let mut paths = Vec::new();
    for line in lines.filter(|l| !l.is_empty() && !l.starts_with(b"#")) {
        let rest = line.strip_prefix(b"file://").ok_or(EMPTY)?;
        let rest = if rest.starts_with(b"localhost/") {
            &rest[9..]
        } else {
            rest
        };
        if !rest.starts_with(b"/") || rest.contains(&b'?') || rest.contains(&b'#') {
            return Err(EMPTY);
        }
        let bytes: Vec<u8> = percent_decode(rest).collect();
        if bytes.contains(&0)
            || bytes
                .split(|b| *b == b'/')
                .any(|part| matches!(part, b"." | b".."))
            || bytes.iter().all(|b| *b == b'/')
        {
            return Err(EMPTY);
        }
        paths.push(PathBuf::from(std::ffi::OsString::from_vec(bytes)));
    }
    if paths.is_empty() {
        return Err(EMPTY);
    }
    Ok(paths)
}
fn read_mime(mime: &str) -> Result<Vec<u8>> {
    let (stream, _) = paste::get_contents(
        paste::ClipboardType::Regular,
        paste::Seat::Unspecified,
        paste::MimeType::Specific(mime),
    )
    .map_err(|_| EMPTY)?;
    let limit = if mime.starts_with("image/") {
        fm_core::paste::MAX_IMAGE as u64
    } else {
        LIMIT
    };
    let mut data = Vec::new();
    stream
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| EMPTY)?;
    if data.len() as u64 > limit {
        return Err("Clipboard contents too large");
    }
    Ok(data)
}
fn parse_files(data: &[u8], gnome: bool, kde: bool) -> Result<Clipboard> {
    let paths = decode(data, gnome)?;
    let cut = if gnome {
        data.starts_with(b"cut\n") || data.starts_with(b"cut\r\n")
    } else {
        kde
    };
    Ok(Clipboard { paths, cut })
}
#[derive(Default)]
struct Backend {
    x: Option<arboard::Clipboard>,
    local: bool,
}
impl Backend {
    fn x(&mut self) -> Result<&mut arboard::Clipboard> {
        if self.x.is_none() {
            self.x = Some(arboard::Clipboard::new().map_err(|_| UNAVAILABLE)?);
        }
        Ok(self.x.as_mut().unwrap())
    }
    fn write(&mut self, paths: &[PathBuf], cut: bool) -> Result<()> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let list = encode(paths);
            let mut sources: Vec<_> = [
                (URI, format!("{}\r\n", list.replace('\n', "\r\n"))),
                (
                    GNOME,
                    format!("{}\n{list}", if cut { "cut" } else { "copy" }),
                ),
                (KDE, if cut { "1" } else { "0" }.into()),
            ]
            .into_iter()
            .map(|(mime, data)| copy::MimeSource {
                source: copy::Source::Bytes(data.into_bytes().into_boxed_slice()),
                mime_type: copy::MimeType::Specific(mime.into()),
            })
            .collect();
            if cut {
                sources.push(copy::MimeSource {
                    source: copy::Source::Bytes(vec![1].into_boxed_slice()),
                    mime_type: copy::MimeType::Specific(own_cut()),
                });
            }
            if copy::Options::new().copy_multi(sources).is_ok() {
                return Ok(());
            }
        }
        if cut {
            return Err(UNAVAILABLE);
        }
        // arboard canonicalizes paths. Never export a symlink as its target.
        if paths
            .iter()
            .any(|p| p.canonicalize().as_ref().ok() != Some(p))
        {
            return Err(UNAVAILABLE);
        }
        self.x()?.set().file_list(paths).map_err(|_| UNAVAILABLE)
    }
    fn read(&mut self) -> Result<Option<Content>> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            use paste::{ClipboardType::Regular, Seat::Unspecified};
            match paste::get_mime_types(Regular, Unspecified) {
                Ok(types) => {
                    if types.contains(&own_cut()) {
                        return Ok(None);
                    }
                    let mime = preferred(&types).ok_or(EMPTY)?;
                    let bytes = read_mime(mime)?;
                    let content = match mime {
                        GNOME => Content::Files(parse_files(&bytes, true, false)?),
                        URI => Content::Files(parse_files(
                            &bytes,
                            false,
                            types.contains(KDE) && read_mime(KDE)? == b"1",
                        )?),
                        m if m.starts_with("image/") => Content::New(PasteFile::image(bytes)?),
                        _ => Content::New(PasteFile::text(
                            String::from_utf8(bytes).map_err(|_| "Clipboard text is not UTF-8")?,
                        )?),
                    };
                    return Ok(Some(content));
                }
                Err(paste::Error::ClipboardEmpty) => return Err(EMPTY),
                Err(_) => {}
            }
        }
        let x = self.x()?;
        if let Ok(paths) = x.get().file_list() {
            if paths.is_empty() || paths.iter().any(|p| !p.is_absolute()) {
                return Err(EMPTY);
            }
            return Ok(Some(Content::Files(Clipboard { paths, cut: false })));
        }
        let data = if let Ok(pixels) = x.get_image() {
            PasteFile::rgba(pixels.bytes.into_owned(), pixels.width, pixels.height)?
        } else {
            PasteFile::text(x.get_text().map_err(|_| EMPTY)?)?
        };
        Ok(Some(Content::New(data)))
    }
}
type Task = Box<dyn FnOnce(&mut Backend) + Send>;
fn queue(task: Task) {
    static TX: OnceLock<mpsc::Sender<Task>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Task>();
        std::thread::spawn(move || {
            let mut backend = Backend::default();
            for f in rx {
                f(&mut backend)
            }
        });
        tx
    });
    let _ = tx.send(task);
}
pub fn publish(paths: Vec<PathBuf>, cut: bool, done: impl FnOnce(bool) + Send + 'static) {
    queue(Box::new(move |b| {
        b.local = b.write(&paths, cut).is_err();
        done(!b.local)
    }))
}
pub fn fetch(done: impl FnOnce(Result<Option<Content>>) + Send + 'static) {
    queue(Box::new(move |b| {
        done(if b.local { Ok(None) } else { b.read() })
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paste_order() {
        let mut types = std::collections::HashSet::from(["text/plain".to_string()]);
        assert_eq!(preferred(&types), Some("text/plain"));
        types.insert("image/png".into());
        assert_eq!(preferred(&types), Some("image/png"));
        types.insert(URI.into());
        assert_eq!(preferred(&types), Some(URI));
        types.insert(GNOME.into());
        assert_eq!(preferred(&types), Some(GNOME));
    }
    #[test]
    fn cut_formats() {
        assert!(parse_files(b"cut\nfile:///tmp/a", true, false).unwrap().cut);
        assert!(parse_files(b"file:///tmp/a", false, true).unwrap().cut);
        assert!(
            !parse_files(b"copy\nfile:///tmp/a", true, false)
                .unwrap()
                .cut
        );
        assert!(decode(b"file:///tmp/%2E%2E/home", false).is_err());
        assert!(decode(b"file:///", false).is_err());
    }
    #[test]
    fn dolphin_and_thunar() {
        let p = vec![
            PathBuf::from("/tmp/č #%.txt"),
            PathBuf::from("/tmp/sub folder"),
        ];
        let list = encode(&p);
        assert_eq!(
            decode(
                format!("{}\r\n", list.replace('\n', "\r\n")).as_bytes(),
                false
            )
            .unwrap(),
            p
        );
        assert_eq!(decode(format!("copy\n{list}").as_bytes(), true).unwrap(), p);
        assert_eq!(
            decode(b"file://localhost/tmp/A%20B", false).unwrap(),
            [PathBuf::from("/tmp/A B")]
        );
    }
    #[test]
    fn reject_remote_and_plain_text() {
        for input in [
            "file://server/share",
            "https://example.org",
            "file:///tmp/%00",
            "/tmp/file",
        ] {
            assert!(decode(input.as_bytes(), false).is_err())
        }
    }
}
