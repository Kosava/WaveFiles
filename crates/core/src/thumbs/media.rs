//! Render untrusted media in short-lived helpers. Only pass an already opened
//! regular file. No filename interpretation, network inputs or shell.
use super::*;
use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn video(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        [
            "mp4", "mkv", "webm", "mov", "avi", "m4v", "mpg", "mpeg", "wmv", "flv", "ts", "mts",
            "m2ts", "ogv", "3gp", "vob",
        ]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s))
    })
}
pub(crate) fn pdf(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"))
}

fn run(path: &Path, exe: &str, args: &[&str], limit: u64, timeout: Duration) -> Option<Vec<u8>> {
    run_bounded(path, exe, args, limit, timeout, false)
}

pub(crate) fn archive_names(path: &Path, limit: u64) -> Option<Vec<u8>> {
    run_bounded(
        path,
        "bsdtar",
        &["-tf", "-"],
        limit,
        Duration::from_secs(6),
        true,
    )
}

fn run_bounded(
    path: &Path,
    exe: &str,
    args: &[&str],
    limit: u64,
    timeout: Duration,
    allow_prefix: bool,
) -> Option<Vec<u8>> {
    let input = crate::entry::open_regular(path).ok()?;
    let mut child = Command::new(exe)
        .args(args)
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?.take(limit + 1);
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).ok()?;
        (allow_prefix || bytes.len() as u64 <= limit).then_some(bytes)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok()??;
                // Closing the pipe after limit+1 bytes can terminate bsdtar with SIGPIPE.
                return (status.success() || (allow_prefix && bytes.len() as u64 > limit))
                    .then_some(bytes);
            }
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(12)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
fn probe(path: &Path) -> Option<f64> {
    let bytes = run(
        path,
        "ffprobe",
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "fd,pipe",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            "fd:",
        ],
        256,
        Duration::from_secs(3),
    )?;
    let t = std::str::from_utf8(&bytes)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()?;
    (t.is_finite() && t > 0. && t <= u32::MAX as f64).then_some(t)
}
pub(crate) fn render(path: &Path, px: u32, is_video: bool) -> Option<(DynamicImage, Option<u32>)> {
    let limit = 8 * 1024 * 1024;
    let timeout = Duration::from_secs(6);
    let mut duration = None;
    let bytes = if is_video {
        let seconds = probe(path);
        duration = seconds.map(|t| t.round().max(1.) as u32);
        let scale = format!("scale=w='if(gt(dar,1),{px},max(1,round({px}*dar)))':h='if(gt(dar,1),max(1,round({px}/dar)),{px})'");
        let frame = |at: &str| {
            run(
                path,
                "ffmpeg",
                &[
                    "-v",
                    "error",
                    "-nostdin",
                    "-protocol_whitelist",
                    "fd,pipe",
                    "-threads",
                    "1",
                    "-filter_threads",
                    "1",
                    "-ss",
                    at,
                    "-i",
                    "fd:",
                    "-map",
                    "0:V:0",
                    "-frames:v",
                    "1",
                    "-vf",
                    &scale,
                    "-threads",
                    "1",
                    "-f",
                    "image2pipe",
                    "-c:v",
                    "png",
                    "pipe:1",
                ],
                limit,
                timeout,
            )
        };
        let seek = seconds.map_or(0., |t| (t * 0.15).min(120.));
        let first = frame(&format!("{seek:.3}"))?;
        if first.is_empty() && seek > 0. {
            frame("0")?
        } else {
            first
        }
    } else {
        run(
            path,
            "pdftoppm",
            &[
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-scale-to",
                &px.to_string(),
                "-png",
                "/proc/self/fd/0",
            ],
            limit,
            timeout,
        )?
    };
    let img = super::disk::decode_png(&bytes, px)?;
    Some((img, duration))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    fn key(p: &Path) -> ThumbKey {
        ThumbKey {
            path: p.into(),
            mtime: 1,
            size: fs::metadata(p).unwrap().len(),
            px: THUMB_PX,
        }
    }
    #[test]
    fn video_frame_and_cached_duration() {
        if !crate::tools::on_path("ffmpeg") || !crate::tools::on_path("ffprobe") {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("movie 1.MP4");
        let cache = d.path().join("cache");
        assert!(Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x180:d=2",
                "-threads",
                "1",
                "-c:v",
                "mpeg4"
            ])
            .arg(&p)
            .status()
            .unwrap()
            .success());
        assert!(matches!(
            crate::preview::build(&p).body,
            crate::preview::PreviewBody::Image {
                width: 1280,
                height: 720,
                ..
            }
        ));
        let k = key(&p);
        let t = make_thumb(&k, Some(&cache)).unwrap();
        assert_eq!((t.width, t.height, t.duration), (128, 72, Some(2)));
        assert!(t.rgba[2] > 200);
        fs::remove_file(p).unwrap();
        assert_eq!(make_thumb(&k, Some(&cache)).unwrap().duration, Some(2));
    }
    #[test]
    fn pdf_first_page() {
        if !crate::tools::on_path("pdftoppm") {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("sample.pdf");
        let mut doc = String::from("%PDF-1.4\n");
        let mut table = String::from("xref\n0 5\n0000000000 65535 f \n");
        for (i, object) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 100 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 200 100] >>",
        ]
        .iter()
        .enumerate()
        {
            table.push_str(&format!("{:010} 00000 n \n", doc.len()));
            doc.push_str(&format!("{} 0 obj\n{object}\nendobj\n", i + 1));
        }
        let offset = doc.len();
        doc.push_str(&format!(
            "{table}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n"
        ));
        fs::write(&path, doc).unwrap();
        assert!(matches!(
            crate::preview::build(&path).body,
            crate::preview::PreviewBody::Image {
                width: 640,
                height: 1280,
                ..
            }
        ));
        let t = make_thumb(&key(&path), None).unwrap();
        assert_eq!((t.width, t.height, t.duration), (64, 128, None));
    }
    #[test]
    fn timeout_and_output_cap() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("media");
        fs::write(&path, b"hello").unwrap();
        assert!(run(&path, "cat", &[], 3, Duration::from_secs(1)).is_none());
        assert!(run(&path, "sleep", &["2"], 100, Duration::from_millis(50)).is_none());
    }
}
