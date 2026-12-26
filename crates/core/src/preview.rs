//! Quick-look (Space). Blocking — run on a worker thread.

use crate::{
    entry::{perms_string, FileEntry},
    fmt::{format_date, format_size, group_digits},
};
use std::{fs, io::Read, path::Path};

pub enum PreviewBody {
    Text {
        text: String,
        truncated: bool,
    },
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// folders, binaries: metadata only
    None,
    Error(String),
}

pub struct PreviewData {
    pub title: String,
    pub info: String,
    pub body: PreviewBody,
}

const TEXT_LIMIT: usize = 64 * 1024;
const IMAGE_FILE_LIMIT: u64 = 48 * 1024 * 1024;
const IMAGE_MAX_DIM: u32 = 1280;

const ARCHIVE_EXTS: &[&str] = &[
    "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "iso", "deb", "rpm", "jar",
];
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];

pub fn is_image(path: &Path, size: u64) -> bool {
    size <= IMAGE_FILE_LIMIT
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn build(path: &Path) -> PreviewData {
    let title = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let entry = match FileEntry::from_path(path) {
        Ok(e) => e,
        Err(e) => {
            return PreviewData {
                title,
                info: String::new(),
                body: PreviewBody::Error(e.to_string()),
            }
        }
    };

    let mut info = crate::local_format!(
        "Path: {}\nType: {}\n",
        "Putanja: {}\nTip: {}\n",
        path.display(),
        entry.type_label()
    );
    if entry.is_symlink {
        if let Ok(t) = fs::read_link(path) {
            info.push_str(&crate::local_format!(
                "Link to: {}\n",
                "Veza ka: {}\n",
                t.display()
            ));
        }
    }
    if !entry.is_dir() {
        info.push_str(&crate::local_format!(
            "Size: {} ({} bytes)\n",
            "Veličina: {} (bajtova — {})\n",
            format_size(entry.size),
            group_digits(entry.size as usize)
        ));
    }
    if let Some(m) = entry.modified {
        info.push_str(&crate::local_format!(
            "Modified: {}\n",
            "Izmenjeno: {}\n",
            format_date(m)
        ));
    }
    info.push_str(&crate::local_format!(
        "Permissions: {} ({:o})\n",
        "Dozvole: {} ({:o})\n",
        perms_string(entry.mode),
        entry.mode & 0o7777
    ));

    if entry.is_dir() {
        let n = fs::read_dir(path)
            .map(|rd| rd.take(100_001).count())
            .unwrap_or(0);
        let count = if n > 100_000 {
            "100,000+".to_string()
        } else {
            group_digits(n)
        };
        info.push_str(&crate::local_format!(
            "Contains: {count} item(s)\n",
            "Broj stavki: {count}\n"
        ));
        return PreviewData {
            title,
            info,
            body: PreviewBody::None,
        };
    }

    // A FIFO would block `open` until a writer shows up: only regular files are read
    // (this also covers a FIFO that is merely *named* `x.png`).
    if !fs::metadata(path).map(|m| m.is_file()).unwrap_or(false) {
        info.push_str(crate::i18n::text(
            "Special file — no preview\n",
            "Poseban fajl — bez pregleda\n",
        ));
        return PreviewData {
            title,
            info,
            body: PreviewBody::None,
        };
    }

    let ext = entry.extension().unwrap_or("");
    use crate::thumbs::media;
    // .ts is also TypeScript. Keep the text fallback when probing fails.
    let video = media::video(&title);
    if video || media::pdf(&title) {
        if let Some((image, _)) = media::render(path, IMAGE_MAX_DIM, video) {
            let img = image.into_rgba8();
            return PreviewData {
                title,
                info,
                body: PreviewBody::Image {
                    width: img.width(),
                    height: img.height(),
                    rgba: img.into_raw(),
                },
            };
        }
        if ext != "ts" {
            let tool = if video { "ffmpeg" } else { "pdftoppm" };
            return PreviewData {
                title,
                info,
                body: PreviewBody::Error(crate::local_format!(
                    "Preview unavailable. Check the file and {tool}.",
                    "Pregled nije dostupan. Proverite fajl i {tool}."
                )),
            };
        }
    }

    if is_image(path, entry.size) {
        return match crate::thumbs::decode_limited(path) {
            Ok(img) => {
                info.push_str(&crate::local_format!(
                    "Dimensions: {}×{}\n",
                    "Dimenzije: {}×{}\n",
                    img.width(),
                    img.height()
                ));
                let img = if img.width() > IMAGE_MAX_DIM || img.height() > IMAGE_MAX_DIM {
                    img.resize(
                        IMAGE_MAX_DIM,
                        IMAGE_MAX_DIM,
                        image::imageops::FilterType::Triangle,
                    )
                } else {
                    img
                };
                let rgba = img.to_rgba8();
                PreviewData {
                    title,
                    info,
                    body: PreviewBody::Image {
                        width: rgba.width(),
                        height: rgba.height(),
                        rgba: rgba.into_raw(),
                    },
                }
            }
            Err(e) => PreviewData {
                title,
                info,
                body: PreviewBody::Error(crate::local_format!(
                    "Cannot decode image: {e}",
                    "Ne mogu da učitam sliku — {e}"
                )),
            },
        };
    }

    if ARCHIVE_EXTS.contains(&ext) {
        let body = match media::archive_names(path, TEXT_LIMIT as u64) {
            Some(mut names) => {
                let truncated = names.len() > TEXT_LIMIT;
                names.truncate(TEXT_LIMIT);
                let text = if names.is_empty() {
                    crate::i18n::text("Empty archive", "Prazna arhiva").to_string()
                } else {
                    String::from_utf8_lossy(&names).into_owned()
                };
                PreviewBody::Text { text, truncated }
            }
            None => PreviewBody::Error(
                crate::i18n::text(
                    "Cannot list archive. Check the file and bsdtar.",
                    "Ne mogu da prikažem arhivu. Proverite fajl i bsdtar.",
                )
                .into(),
            ),
        };
        return PreviewData { title, info, body };
    }

    match crate::entry::open_regular(path) {
        Ok(f) => {
            let mut buf = Vec::with_capacity(TEXT_LIMIT);
            if let Err(e) = f.take(TEXT_LIMIT as u64 + 1).read_to_end(&mut buf) {
                return PreviewData {
                    title,
                    info,
                    body: PreviewBody::Error(e.to_string()),
                };
            }
            let truncated = buf.len() > TEXT_LIMIT;
            buf.truncate(TEXT_LIMIT);
            if buf.contains(&0) {
                info.push_str(crate::i18n::text("Binary file\n", "Binarni fajl\n"));
                return PreviewData {
                    title,
                    info,
                    body: PreviewBody::None,
                };
            }
            let mut text = String::from_utf8_lossy(&buf).into_owned();
            if matches!(ext, "md" | "markdown" | "mdown" | "mkd") {
                text = markdown(&text);
            }
            text = text.replace('\t', "    ").replace('\r', "");
            PreviewData {
                title,
                info,
                body: PreviewBody::Text { text, truncated },
            }
        }
        Err(e) => PreviewData {
            title,
            info,
            body: PreviewBody::Error(e.to_string()),
        },
    }
}

// Render only local text. Links and images contribute their labels.
fn markdown(source: &str) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut lists = Vec::new();
    for event in Parser::new(source) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::Start(Tag::List(start)) => lists.push(start),
            Event::Start(Tag::Item) => {
                if let Some(Some(n)) = lists.last_mut() {
                    out.push_str(&format!("{n}. "));
                    *n += 1;
                } else {
                    out.push_str("• ");
                }
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
            }
            Event::HardBreak | Event::SoftBreak => out.push('\n'),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => out.push_str("\n\n"),
            Event::End(TagEnd::Item | TagEnd::CodeBlock) => out.push('\n'),
            Event::Rule => out.push_str("────────\n"),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_binary_and_dir() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.rs"), "fn main() {}\n").unwrap();
        fs::write(d.path().join("b.bin"), [1u8, 0, 2]).unwrap();
        assert!(matches!(
            build(&d.path().join("a.rs")).body,
            PreviewBody::Text { .. }
        ));
        assert!(matches!(
            build(&d.path().join("b.bin")).body,
            PreviewBody::None
        ));
        let p = build(d.path());
        assert!(p.info.contains("Contains: 2"));
    }

    #[test]
    fn big_text_is_truncated() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("big.txt"), "x".repeat(200_000)).unwrap();
        match build(&d.path().join("big.txt")).body {
            PreviewBody::Text { text, truncated } => {
                assert!(truncated);
                assert_eq!(text.len(), TEXT_LIMIT);
            }
            _ => panic!(),
        }
    }
}

#[cfg(test)]
mod fifo_tests {
    use super::*;

    #[test]
    fn fifo_does_not_block_the_preview() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pipe.png");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &p,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(matches!(build(&p).body, PreviewBody::None));
        });
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(true));
    }
}

#[cfg(test)]
mod quick_look_tests {
    use super::*;

    #[test]
    fn markdown_labels_and_code() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("Readme.MD");
        fs::write(
            &path,
            "# Naslov\n\n- **tekst** [link](https://example.org)\n\n`x < y`",
        )
        .unwrap();
        let PreviewBody::Text { text, .. } = build(&path).body else {
            panic!()
        };
        assert_eq!(markdown("3. a\n4. b").trim(), "3. a\n4. b");
        assert_eq!(text.trim(), "Naslov\n\n• tekst link\n\nx < y");
    }

    #[test]
    fn lists_archive_without_extracting() {
        if !crate::tools::on_path("bsdtar") {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("čitanje.txt");
        let archive = d.path().join("test.zip");
        fs::write(&file, "test").unwrap();
        assert!(std::process::Command::new("bsdtar")
            .current_dir(d.path())
            .args(["-acf", "test.zip", "čitanje.txt"])
            .status()
            .unwrap()
            .success());
        fs::remove_file(&file).unwrap();
        let PreviewBody::Text { text, truncated } = build(&archive).body else {
            panic!()
        };
        assert_eq!(text.trim(), "čitanje.txt");
        assert!(!truncated && !file.exists());
        assert_eq!(
            crate::thumbs::media::archive_names(&archive, 3)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn invalid_documents_report_errors() {
        let d = tempfile::tempdir().unwrap();
        for name in ["broken.pdf", "broken.zip", "broken.mp4"] {
            let path = d.path().join(name);
            fs::write(&path, "invalid").unwrap();
            assert!(matches!(build(&path).body, PreviewBody::Error(_)));
        }
    }
}
