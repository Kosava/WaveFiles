//! One entry point that feeds arbitrary bytes to every parser of untrusted input
//! (file contents, file names, tool output, config files). The rule: whatever comes in,
//! nothing panics, loops forever or eats unbounded memory.
//!
//! Used two ways:
//! * `cargo test` runs a few thousand mutated inputs per parser (`FUZZ_ITERS` raises it);
//! * `fuzz/` holds a cargo-fuzz target (`cargo +nightly fuzz run parsers`) for long runs.
//!
//! The first byte picks the parser, the rest is its input.

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

pub const TARGETS: u8 = 16;

pub fn exercise(data: &[u8]) {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let t = text.as_ref();
    match sel % TARGETS {
        0 => {
            let _ = crate::gallery::exif_date_text(rest);
        }
        1 => {
            let _ = crate::trashbin::percent_decode_os(t);
            let _ = crate::trashbin::path_of_uri(t);
            // Recent: other programs' lists and our own
            let _ = crate::recent::parse_xbel(t);
            let _ = crate::recent::parse_kde_desktop(t);
            let _ = crate::recent::parse_tsv(t);
            let _ = crate::recent::path_of_file_uri(t);
        }
        2 => {
            let _ = crate::appmenu::parse(t);
            let _ = crate::appmenu::launch_args(t);
            let _ = crate::appmenu::path_of_uri(t);
        }
        3 => {
            let _ = crate::apps::parse_desktop(t);
            let _ = crate::apps::parse_mimeapps(t, "image/png");
            let _ = crate::apps::split_exec(t);
            let once = crate::apps::with_default(t, "image/png", "viewer.desktop");
            // writing the choice again changes nothing more
            let twice = crate::apps::with_default(&once, "image/png", "viewer.desktop");
            assert_eq!(twice, once);
            assert_eq!(
                crate::apps::parse_mimeapps(&twice, "image/png")
                    .default
                    .first()
                    .map(String::as_str),
                Some("viewer.desktop")
            );
        }
        4 => {
            let s = crate::session::Session::parse(t);
            let _ = crate::session::Session::parse(&s.to_text());
        }
        5 => {
            let s = crate::tools::Settings::parse(t);
            let _ = crate::tools::Settings::parse(&s.to_text());
            let _ = crate::places::PlaceConfig::parse(t);
            let _ = crate::grouping::parse(t);
        }
        6 => {
            let _ = crate::search::Query::parse(t);
        }
        7 => {
            // tool output of tar / unzip / 7z: split the input into the parts
            let mut parts = t.splitn(3, '\u{1}');
            let (a, b, c) = (
                parts.next().unwrap_or(""),
                parts.next().unwrap_or(""),
                parts.next().unwrap_or(""),
            );
            for l in [
                crate::archive::parse_tar_listing(a, b, true),
                crate::archive::parse_tar_listing(a, b, false),
                crate::archive::parse_zip_listing(a, b, c),
                crate::archive::parse_7z_listing(t),
            ] {
                let _ = crate::archive::writes_through_link(&l.names, &l.links);
                for n in l.names.iter().chain(&l.link_targets) {
                    let _ = crate::archive::unsafe_name(n);
                }
            }
        }
        8 => {
            let _ = crate::icons::parse_index(t);
            let mut db = crate::icons::MimeDb::default();
            db.add_globs(t);
            for name in ["a.png", "Makefile", "x.tar.gz", t] {
                let _ = db.mime_of(name);
            }
        }
        9 => {
            let _ = crate::volumes::parse_lsblk(t);
            let _ = crate::volumes::parse_udisks_mounted(t);
            let _ = crate::volumes::parse_gio_mounts(t);
            let _ = crate::volumes::parse_pairs(t);
            let _ = crate::places::parse_mounts(t);
            let _ = crate::places::gvfs_label(t);
            let _ = crate::volumes::explain_mount_error(t, "/dev/sdz1");
        }
        10 => {
            // batch rename with a hostile rule set and file name
            let mut f = t.splitn(4, '\u{1}');
            let rules = crate::batchrename::Rules {
                pattern: f.next().unwrap_or("").to_owned(),
                find: f.next().unwrap_or("").to_owned(),
                replace: f.next().unwrap_or("").chars().take(64).collect(),
                start: rest.first().copied().unwrap_or(0) as u64,
                digits: rest.get(1).copied().unwrap_or(0) as usize % 12,
            };
            let name = f.next().unwrap_or("");
            let _ = crate::batchrename::new_name(&rules, &Path::new("/d").join(name), 3, false);
        }
        11 => {
            // names: display form, shell quoting, sorting, rename preselection
            let os = OsStr::from_bytes(rest);
            let (shown, raw) = crate::entry::display_name(os);
            assert_eq!(raw.is_some(), os.to_str().is_none());
            let q = crate::tools::shell_quote(os);
            assert!(!q.contains('\n'), "a quoted path never holds a raw newline");
            let mut mid = t.len() / 2;
            while !t.is_char_boundary(mid) {
                mid -= 1;
            }
            let (a, b) = t.split_at(mid);
            let _ = crate::sort::natural_cmp(a, b);
            let n = crate::fmt::stem_len(&shown, false);
            assert!(shown.is_char_boundary(n));
        }
        12 => {
            // any timestamp, also absurd ones
            let mut b = [0u8; 8];
            for (i, x) in rest.iter().take(8).enumerate() {
                b[i] = *x;
            }
            let secs = i64::from_le_bytes(b);
            let now = chrono::Local::now();
            for by in [
                crate::grouping::GroupBy::Date,
                crate::grouping::GroupBy::Month,
            ] {
                let g = crate::grouping::gid(by, Some(secs), now);
                let _ = crate::grouping::label(by, g);
            }
            let _ = crate::fmt::format_date(secs);
        }
        13 => {
            let _ = crate::volumes::is_network_uri(t);
            let _ = crate::archive::is_browsable(t);
            let _ = crate::tools::is_archive_name(t);
            let _ = crate::thumbs::is_image_name(t);
        }
        14 => {
            let _ = crate::trashbin::uri_of(Path::new(OsStr::from_bytes(rest)));
            let _ = crate::tab::breadcrumbs(Path::new(OsStr::from_bytes(rest)));
        }
        _ => {
            let _ = crate::apps::split_exec(t);
            let _ = crate::appmenu::launch_args(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift: deterministic, so a failure is reproducible from the printed input
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Realistic starting points, so mutations reach the deep parts of each parser.
    fn seeds() -> Vec<(u8, Vec<u8>)> {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x3E];
        jpeg.extend(b"Exif\0\0II*\0\x08\0\0\0\x01\0\x32\x01\x02\0\x14\0\0\0\x1a\0\0\0");
        jpeg.extend(b"2019:07:14 18:30:05\0");
        jpeg.extend([0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
        let s = |sel: u8, t: &str| (sel, t.as_bytes().to_vec());
        vec![
            (0, jpeg),
            s(1, "/home/a/Moje%20slike/%C4%8Da%FF.png"),
            s(1, "<xbel><bookmark href=\"file:///home/a/x%20y.pdf\" added=\"2026-12-01T10:00:00.5Z\" visited=\"2026-12-08T21:30:00Z\"/></xbel>"),
            s(1, "[Desktop Entry]\nURL[$e]=file:///home/a/x%20y.odt\n12\t/tmp/a%09b\n"),
            s(2, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot -e %f \"a b\" 'c'\nCategories=System;TerminalEmulator;\nIcon=foot\n"),
            s(3, "[Default Applications]\nimage/png=a.desktop;b.desktop\n[Added Associations]\ntext/plain=c.desktop;\n"),
            s(4, "dual=true\nactive=1\npane0=0\ntab0=/home/a\ntab0=/tmp\npane1=1\ntab1=/\n"),
            s(5, "terminal = foot\ngallery-folders = ~/Pictures; /x\n+/home/a\n-/tmp\ndate\t/home/a/Downloads\n"),
            s(6, "\"tačna fraza\" IMG_*.jpg ext:pdf,docx size:>10M newer:7d type:file text:\"x\""),
            s(7, "a\nl\nl/x\n\u{1}-rw-r--r--  0 u g  5 Jan  1 00:00 a\nlrwxrwxrwx  0 u g  0 Jan  1 00:00 l -> /etc\nhrw-r--r-- u/g 0 2026 h link to ../x\n\u{1}Path = a\nSize = 12\nAttributes = A -rw-r--r--\nSymbolic Link = /etc\n"),
            s(8, "[Icon Theme]\nName=X\nInherits=hicolor\nDirectories=16x16/apps,scalable/apps\n[16x16/apps]\nSize=16\nType=Fixed\n[scalable/apps]\nSize=64\nMinSize=8\nMaxSize=512\nType=Scalable\n50:image/png:*.png\n50:text/x-makefile:Makefile\n"),
            s(9, "NAME=\"sdb1\" PATH=\"/dev/sdb1\" FSTYPE=\"vfat\" LABEL=\"USB \\x20\" MOUNTPOINT=\"\" RM=\"1\" SIZE=\"14.9G\"\n/dev/sdb1 /run/media/a/USB\\040X vfat rw 0 0\nMounted /dev/sdb1 at /run/media/a/USB.\nDrive(0): Phone\n  Volume(0): Phone\n    activation_root=mtp://Phone/\n"),
            s(10, "[N]_[C].[E]\u{1}foo\u{1}bar\u{1}Moja slika.jpeg"),
            (11, b"bad\xffname\n'x'\\.tar.gz".to_vec()),
            (12, vec![0xff; 8]),
            s(13, "smb://server/share x.tar.zst a.PNG"),
            (14, b"/home/a/.local/share/Trash/files/x\xff".to_vec()),
            s(15, "sh -c \"echo $HOME\" %U '%f' \\\""),
        ]
    }

    fn mutate(r: &mut Rng, v: &mut Vec<u8>) {
        const MAGIC: &[&[u8]] = &[
            b"%", b"\\", b"\"", b"'", b"=", b"\n", b"/../", b"\xff", b"\0", b"[", b":", b"\x01",
            b"\xc4", b" -> ",
        ];
        for _ in 0..1 + r.below(4) {
            let n = v.len();
            match r.below(7) {
                0 if n > 0 => v[r.below(n)] ^= 1 << r.below(8),
                1 if n > 0 => v[r.below(n)] = r.next() as u8,
                2 if n > 0 => v.truncate(r.below(n)),
                3 => v.insert(r.below(n + 1), r.next() as u8),
                4 => {
                    let m = MAGIC[r.below(MAGIC.len())];
                    let at = r.below(n + 1);
                    v.splice(at..at, m.iter().copied());
                }
                5 if n > 0 => {
                    // duplicate a slice (repeats lines and sections)
                    let a = r.below(n);
                    let b = (a + r.below(64)).min(n);
                    let chunk: Vec<u8> = v[a..b].to_vec();
                    let at = r.below(n + 1);
                    v.splice(at..at, chunk);
                }
                _ if n > 0 => {
                    v.remove(r.below(n));
                }
                _ => v.push(r.next() as u8),
            }
        }
        v.truncate(4096);
    }

    #[test]
    fn parsers_survive_garbage() {
        let iters: usize = std::env::var("FUZZ_ITERS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3_000);
        let mut r = Rng(0x5eed_1234_abcd_0001);
        for (sel, seed) in seeds() {
            // the seed itself, pure noise, and mutations of the seed
            let mut inputs = vec![seed.clone(), Vec::new()];
            for _ in 0..iters {
                if r.below(10) == 0 {
                    inputs.push((0..r.below(300)).map(|_| r.next() as u8).collect());
                } else {
                    let mut v = seed.clone();
                    mutate(&mut r, &mut v);
                    inputs.push(v);
                }
            }
            for input in inputs {
                let mut data = vec![sel];
                data.extend(&input);
                let res = std::panic::catch_unwind(|| exercise(&data));
                assert!(
                    res.is_ok(),
                    "parser {sel} panicked on {:?}",
                    String::from_utf8_lossy(&data)
                );
            }
        }
    }
}
