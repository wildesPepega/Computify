//! Console output for the Pterodactyl console / terminal:
//!
//!   14:03:22  audio    ▶ "Never Gonna Give You Up" from 0:00 · stereo · from cache
//!   14:06:35  audio    ■ "Never Gonna Give You Up" stopped after 3:13
//!   14:06:40  web      ✓ wildesPepega signed in (code from "Wohnzimmer")
//!
//! Colours are off with NO_COLOR=1 or CCYT_COLOR=0.

use std::fmt::Arguments;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq)]
pub enum Level {
    Info,
    Good,
    Warn,
    Error,
}

fn colour() -> bool {
    static C: OnceLock<bool> = OnceLock::new();
    *C.get_or_init(|| {
        std::env::var_os("NO_COLOR").is_none() && std::env::var("CCYT_COLOR").map_or(true, |v| v != "0")
    })
}

fn area_colour(area: &str) -> &'static str {
    match area {
        "audio" | "video" => "\x1b[36m",          // cyan
        "search" | "link" | "linkhop" => "\x1b[94m", // light blue
        "cache" => "\x1b[34m",                    // blue
        "web" => "\x1b[35m",                      // magenta
        "update" | "yt-dlp" => "\x1b[33m",        // yellow
        _ => "\x1b[37m",
    }
}

pub fn write(level: Level, area: &str, args: Arguments) {
    let time = chrono::Local::now().format("%H:%M:%S");
    let (mark, lc) = match level {
        Level::Info => ("", ""),
        Level::Good => ("✓ ", "\x1b[32m"),
        Level::Warn => ("! ", "\x1b[33m"),
        Level::Error => ("✗ ", "\x1b[31m"),
    };
    if colour() {
        eprintln!("\x1b[90m{time}\x1b[0m  {}{area:<7}\x1b[0m  {lc}{mark}{args}\x1b[0m", area_colour(area));
    } else {
        eprintln!("{time}  {area:<7}  {mark}{args}");
    }
}

/// "3:05", "1:02:03"
pub fn dur(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}

/// Shortens long text for one console line.
pub fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}

#[macro_export]
macro_rules! info { ($area:expr, $($a:tt)*) => { $crate::log::write($crate::log::Level::Info, $area, format_args!($($a)*)) } }
#[macro_export]
macro_rules! good { ($area:expr, $($a:tt)*) => { $crate::log::write($crate::log::Level::Good, $area, format_args!($($a)*)) } }
#[macro_export]
macro_rules! warn { ($area:expr, $($a:tt)*) => { $crate::log::write($crate::log::Level::Warn, $area, format_args!($($a)*)) } }
#[macro_export]
macro_rules! fail { ($area:expr, $($a:tt)*) => { $crate::log::write($crate::log::Level::Error, $area, format_args!($($a)*)) } }
