//! Clipboard snapshots are held in memory until the naming dialog is confirmed.
use crate::ops::{Ctx, OpResult};
use image::{ImageEncoder, ImageReader};
use std::{
    io::{Cursor, Write},
    path::Path,
    sync::Arc,
};

#[derive(Clone, Debug)]
pub struct PasteFile(Arc<Data>);
#[derive(Debug)]
enum Data {
    Text(String),
    Image(Vec<u8>),
    Rgba(Vec<u8>, u32, u32),
}
pub const MAX_TEXT: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE: usize = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
type Validation<T> = Result<T, &'static str>;
fn dimensions(w: u32, h: u32) -> Validation<()> {
    if w == 0 || h == 0 || w > 32768 || h > 32768 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(crate::i18n::text(
            "Unsupported clipboard image dimensions",
            "Dimenzije slike iz ostave nisu podržane",
        ));
    }
    Ok(())
}
impl PasteFile {
    pub fn text(s: String) -> Validation<Self> {
        if s.is_empty() || s.contains('\0') {
            return Err(crate::i18n::text(
                "Clipboard has no usable text",
                "Privremena memorija ne sadrži upotrebljiv tekst",
            ));
        }
        if s.len() > MAX_TEXT {
            return Err(crate::i18n::text(
                "Clipboard text exceeds 8 MiB",
                "Tekst u ostavi je veći od 8 MiB",
            ));
        }
        Ok(Self(Arc::new(Data::Text(s))))
    }
    pub fn image(bytes: Vec<u8>) -> Validation<Self> {
        if bytes.len() > MAX_IMAGE {
            return Err(crate::i18n::text(
                "Clipboard image exceeds 64 MiB",
                "Slika u ostavi je veća od 64 MiB",
            ));
        }
        let (w, h) = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .and_then(|r| r.into_dimensions().map_err(std::io::Error::other))
            .map_err(|_| "Invalid clipboard image")?;
        dimensions(w, h)?;
        Ok(Self(Arc::new(Data::Image(bytes))))
    }
    pub fn rgba(bytes: Vec<u8>, width: usize, height: usize) -> Validation<Self> {
        let w = width.try_into().map_err(|_| "Invalid image width")?;
        let h = height.try_into().map_err(|_| "Invalid image height")?;
        dimensions(w, h)?;
        if bytes.len() != width * height * 4 {
            return Err(crate::i18n::text(
                "Invalid clipboard pixels",
                "Neispravni pikseli slike u ostavi",
            ));
        }
        Ok(Self(Arc::new(Data::Rgba(bytes, w, h))))
    }
    pub fn extension(&self) -> &'static str {
        if matches!(&*self.0, Data::Text(_)) {
            "txt"
        } else {
            "png"
        }
    }
    pub fn suggested(&self) -> String {
        let ext = self.extension();
        let kind = if ext == "txt" {
            crate::i18n::text("Text", "Tekst")
        } else {
            crate::i18n::text("Image", "Slika")
        };
        format!(
            "{kind} {}.{ext}",
            chrono::Local::now().format("%Y-%m-%d %H-%M-%S")
        )
    }
    pub fn filename(&self, input: &str) -> Validation<String> {
        let name = input.trim();
        if matches!(name, "" | "." | "..")
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err(crate::i18n::text(
                "Enter a file name without path separators",
                "Unesi naziv fajla bez separatora putanje",
            ));
        }
        let ext = self.extension();
        let name = if Path::new(name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            name.to_owned()
        } else {
            format!("{name}.{ext}")
        };
        if name.len() > 255 {
            return Err(crate::i18n::text(
                "File name is too long",
                "Naziv fajla je predugačak",
            ));
        }
        Ok(name)
    }
    fn write(&self, file: &mut std::fs::File) -> OpResult<()> {
        match &*self.0 {
            Data::Text(s) => file.write_all(s.as_bytes()).map_err(|e| e.to_string()),
            Data::Rgba(bytes, w, h) => image::codecs::png::PngEncoder::new(file)
                .write_image(bytes, *w, *h, image::ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string()),
            Data::Image(bytes) => {
                let mut reader = ImageReader::new(Cursor::new(bytes))
                    .with_guessed_format()
                    .map_err(|e| e.to_string())?;
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(320 * 1024 * 1024);
                limits.max_image_width = Some(32768);
                limits.max_image_height = Some(32768);
                reader.limits(limits);
                let img = reader.decode().map_err(|e| e.to_string())?;
                img.write_to(file, image::ImageFormat::Png)
                    .map_err(|e| e.to_string())
            }
        }
    }
    pub(crate) fn save(&self, path: &Path, ctx: &Ctx) -> OpResult<()> {
        ctx.check()?;
        let dir = path.parent().ok_or(crate::i18n::text(
            "Missing destination folder",
            "Nedostaje odredišni folder",
        ))?;
        let mut tmp = tempfile::Builder::new()
            .prefix(".slint-paste-")
            .tempfile_in(dir)
            .map_err(|e| e.to_string())?;
        self.write(tmp.as_file_mut())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        ctx.check()?;
        tmp.persist_noclobber(path).map_err(|e| {
            crate::local_format!(
                "Cannot save {}: {}",
                "Ne mogu da sačuvam {} — {}",
                path.display(),
                e.error
            )
        })?;
        Ok(())
    }
}
