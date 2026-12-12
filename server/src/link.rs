//! YouTube link parser. Handles every common link form without calling yt-dlp:
//!
//!   youtu.be/ID?t=90                      youtube.com/watch?v=ID&t=1m30s
//!   youtube.com/shorts/ID                 youtube.com/live/ID, /embed/ID, /v/ID, /e/ID
//!   m.youtube.com / music.youtube.com     youtube-nocookie.com/embed/ID?start=30
//!   youtube.com/playlist?list=PL..        youtube.com/watch?v=ID&list=PL..&index=4
//!   youtube.com/watch?v=ID#t=2m           links without scheme, e.g. "youtu.be/ID"
//!   attribution_link?u=/watch%3Fv%3DID    bare video IDs are handled by the caller

use crate::ytdlp::valid_id;

#[derive(Debug, Default, PartialEq)]
pub struct YtLink {
    pub video: Option<String>,
    pub list: Option<String>,
    /// start position in seconds (t=, start=, time_continue=, #t=)
    pub start: Option<f64>,
}

fn valid_list(id: &str) -> bool {
    (2..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// "90", "90s", "1m30s", "1h2m3s", "1:30", "1:02:03", "90.5" -> seconds
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Ok(v) = s.parse::<f64>() {
        return (v >= 0.0).then_some(v);
    }
    if s.contains(':') {
        let mut total = 0.0;
        for part in s.split(':') {
            total = total * 60.0 + part.parse::<f64>().ok()?;
        }
        return Some(total);
    }
    let (mut total, mut num) = (0.0, String::new());
    for c in s.chars() {
        match c {
            '0'..='9' | '.' => num.push(c),
            'h' | 'm' | 's' => {
                let v: f64 = num.parse().ok()?;
                total += v * match c { 'h' => 3600.0, 'm' => 60.0, _ => 1.0 };
                num.clear();
            }
            _ => return None,
        }
    }
    if !num.is_empty() {
        total += num.parse::<f64>().ok()?;
    }
    Some(total)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn params(q: &str) -> Vec<(String, String)> {
    q.split(['&', ';'])
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.to_ascii_lowercase(), percent_decode(v)),
            None => (p.to_ascii_lowercase(), String::new()),
        })
        .collect()
}

/// Returns None if the input is not a YouTube link.
pub fn parse(input: &str) -> Option<YtLink> {
    let mut s = input.trim();
    for scheme in ["https://", "http://"] {
        if s.len() >= scheme.len() && s[..scheme.len()].eq_ignore_ascii_case(scheme) {
            s = &s[scheme.len()..];
        }
    }
    // split host | path | query | fragment
    let host_end = s.find(['/', '?', '#']).unwrap_or(s.len());
    let mut host = s[..host_end].to_ascii_lowercase();
    if let Some((h, _port)) = host.split_once(':') {
        host = h.to_string();
    }
    let host = host
        .trim_start_matches("www.")
        .trim_start_matches("m.")
        .trim_start_matches("music.")
        .to_string();
    let rest = &s[host_end..];
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let segs: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let mut q = params(query);
    q.extend(params(fragment));

    let mut link = YtLink::default();
    match host.as_str() {
        "youtu.be" => link.video = segs.first().map(|s| s.to_string()),
        "youtube.com" | "youtube-nocookie.com" => match segs.first().copied() {
            Some("watch") | None => {}
            Some("shorts" | "live" | "embed" | "v" | "e") => link.video = segs.get(1).map(|s| s.to_string()),
            Some("playlist") => {}
            Some("attribution_link") => {
                // attribution_link?u=/watch%3Fv%3DID%26feature%3Dshare
                if let Some((_, u)) = q.iter().find(|(k, _)| k == "u") {
                    return parse(&format!("youtube.com{u}"));
                }
            }
            _ => {}
        },
        _ => return None,
    }

    for (k, v) in &q {
        match k.as_str() {
            "v" if link.video.is_none() => link.video = Some(v.clone()),
            "list" => link.list = Some(v.clone()),
            "t" | "start" | "time_continue" => {
                if link.start.is_none() {
                    link.start = parse_time(v).filter(|t| *t > 0.0);
                }
            }
            _ => {}
        }
    }
    link.video = link.video.filter(|v| valid_id(v));
    link.list = link.list.filter(|l| valid_list(l));
    if link.video.is_none() && link.list.is_none() {
        return None;
    }
    Some(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, start: Option<f64>) -> Option<YtLink> {
        Some(YtLink { video: Some(id.into()), list: None, start })
    }

    #[test]
    fn video_links() {
        let id = "dQw4w9WgXcQ";
        assert_eq!(parse("https://youtu.be/dQw4w9WgXcQ"), v(id, None));
        assert_eq!(parse("youtu.be/dQw4w9WgXcQ?si=abc&t=43"), v(id, Some(43.0)));
        assert_eq!(parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1m30s"), v(id, Some(90.0)));
        assert_eq!(parse("http://m.youtube.com/watch?feature=share&v=dQw4w9WgXcQ"), v(id, None));
        assert_eq!(parse("https://music.youtube.com/watch?v=dQw4w9WgXcQ&feature=share"), v(id, None));
        assert_eq!(parse("https://youtube.com/shorts/dQw4w9WgXcQ?feature=share"), v(id, None));
        assert_eq!(parse("https://www.youtube.com/live/dQw4w9WgXcQ?t=3600"), v(id, Some(3600.0)));
        assert_eq!(parse("https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?start=30"), v(id, Some(30.0)));
        assert_eq!(parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ#t=2m5s"), v(id, Some(125.0)));
        assert_eq!(parse("HTTPS://WWW.YOUTUBE.COM/watch?v=dQw4w9WgXcQ&t=1:02:03"), v(id, Some(3723.0)));
        assert_eq!(
            parse("https://www.youtube.com/attribution_link?a=x&u=/watch%3Fv%3DdQw4w9WgXcQ%26feature%3Dshare"),
            v(id, None)
        );
    }

    #[test]
    fn playlist_links() {
        let p = parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG&index=4").unwrap();
        assert_eq!(p.video.as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(p.list.as_deref(), Some("PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG"));
        let p = parse("youtube.com/playlist?list=OLAK5uy_abc-123").unwrap();
        assert_eq!((p.video, p.list.as_deref()), (None, Some("OLAK5uy_abc-123")));
    }

    #[test]
    fn not_youtube() {
        assert_eq!(parse("never gonna give you up"), None);
        assert_eq!(parse("https://example.com/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(parse("https://youtu.be/short"), None);
        assert_eq!(parse("https://www.youtube.com/@channel"), None);
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("90s"), Some(90.0));
        assert_eq!(parse_time("1h2m3s"), Some(3723.0));
        assert_eq!(parse_time("2:05"), Some(125.0));
        assert_eq!(parse_time("abc"), None);
    }
}
