//! Runtime theme overrides, so the palette can follow your WM without a rebuild.
//!
//! File: `~/.config/slintcommander/theme.conf` (or `--theme FILE`), one `key = value` per line:
//!
//! ```text
//! # comments allowed
//! bg        = #18181b
//! accent    = #3b82f6
//! selection = #3b82f640     # 8-digit = with alpha
//! font-size = 14
//! ```
//! Keys: bg panel elevated border text text-dim accent selection hover danger folder archive
//!       font-size row-height

use crate::{MainWindow, Palette, Theme};
use slint::language::ColorScheme;
use slint::{Color, ComponentHandle};
use std::path::{Path, PathBuf};

pub fn parse_color(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    match h.len() {
        6 => Some(Color::from_rgb_u8(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color::from_argb_u8(byte(6)?, byte(0)?, byte(2)?, byte(4)?)),
        _ => None,
    }
}

fn apply(t: &Theme, key: &str, value: &str) -> bool {
    if let Some(c) = parse_color(value) {
        match key {
            "bg" => t.set_bg(c),
            "panel" => t.set_panel(c),
            "elevated" => t.set_elevated(c),
            "border" => t.set_border(c),
            "text" => t.set_text(c),
            "text-dim" => t.set_text_dim(c),
            "accent" => t.set_accent(c),
            "selection" => t.set_selection(c),
            "hover" => t.set_hover(c),
            "danger" => t.set_danger(c),
            "folder" => t.set_folder(c),
            "archive" => t.set_archive(c),
            _ => return false,
        }
        return true;
    }
    if let Ok(px) = value.trim().trim_end_matches("px").parse::<f32>() {
        match key {
            "font-size" => t.set_font_size(px),
            "row-height" => t.set_row_height(px),
            _ => return false,
        }
        return true;
    }
    false
}

pub fn load(win: &MainWindow, explicit: Option<PathBuf>) {
    let mut files = Vec::new();
    // `--theme light` / `--theme dark` pick a built-in preset; anything else is a file path
    let mut explicit = explicit;
    if let Some(name) = explicit
        .as_ref()
        .and_then(|p| p.to_str())
        .map(str::to_owned)
    {
        if let Some(text) = preset(&name) {
            explicit = None;
            apply_text(win, text, &name);
        }
    }
    if let Some(dirs) = directories::ProjectDirs::from("", "", "slintcommander") {
        files.push(dirs.config_dir().join("theme.conf"));
    }
    files.extend(explicit);
    for f in files {
        load_file(win, &f);
    }
}

fn load_file(win: &MainWindow, path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    apply_text(win, &text, &path.display().to_string());
}

pub fn preset(name: &str) -> Option<&'static str> {
    match name {
        "light" => Some(include_str!("../themes/light.conf")),
        "dark" => Some(include_str!("../themes/dark.conf")),
        _ => None,
    }
}

fn apply_text(win: &MainWindow, text: &str, origin: &str) {
    let theme = win.global::<Theme>();
    for line in text.lines() {
        let raw = line_without_comment(line);
        let Some((k, v)) = raw.split_once('=') else {
            continue;
        };
        if k.trim() == "scheme" {
            let scheme = match v.trim() {
                "light" => ColorScheme::Light,
                _ => ColorScheme::Dark,
            };
            win.global::<Palette>().set_color_scheme(scheme);
            continue;
        }
        if !apply(&theme, k.trim(), v.trim()) {
            eprintln!("theme: ignoring `{}` in {}", raw.trim(), origin);
        }
    }
}

/// Strip `# comment` but keep `#rrggbb` values: a comment `#` is preceded by whitespace
/// *after* the `=`, or starts the line.
fn line_without_comment(line: &str) -> &str {
    let t = line.trim_start();
    if t.starts_with('#') {
        return "";
    }
    if let Some(eq) = line.find('=') {
        let (head, tail) = line.split_at(eq + 1);
        // a value looks like `#abc… # comment`; cut at the first " #" after the value starts
        let tail_trim = tail.trim_start();
        let offset = tail.len() - tail_trim.len();
        if let Some(pos) = tail_trim.find(" #").or_else(|| tail_trim.find("\t#")) {
            return &line[..head.len() + offset + pos];
        }
        return line;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let c = parse_color("#3b82f6").unwrap();
        assert_eq!(
            (c.red(), c.green(), c.blue(), c.alpha()),
            (0x3b, 0x82, 0xf6, 0xff)
        );
        let c = parse_color("3b82f640").unwrap();
        assert_eq!(c.alpha(), 0x40);
        assert!(parse_color("#12345").is_none());
        assert!(parse_color("#zzzzzz").is_none());
    }

    #[test]
    fn comments() {
        assert_eq!(line_without_comment("# whole line"), "");
        assert_eq!(line_without_comment("accent = #3b82f6"), "accent = #3b82f6");
        assert_eq!(
            line_without_comment("accent = #3b82f6   # my blue").trim_end(),
            "accent = #3b82f6"
        );
    }
}
