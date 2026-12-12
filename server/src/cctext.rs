//! Text for the CC:Tweaked terminal font. It has 256 glyphs: ASCII, and ISO-8859-1 in
//! 160..255 (äöüß, é, ñ, ...). Everything else (Cyrillic, Greek, CJK, Arabic, typographic
//! punctuation, ...) is transliterated to ASCII; emoji and invisible marks are dropped.
//! The result is still a normal Rust (UTF-8) string; the Lua client maps U+00A0..U+00FF
//! to single bytes.

fn is_emoji_or_mark(c: char) -> bool {
    matches!(c as u32,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF
        | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x1F000..=0x1FAFF | 0xE0000..=0xE007F
        | 0x0300..=0x036F)
}

pub fn cc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    // NFC-like: base letter + combining accent (e.g. "e\u{301}") -> keep base, accent dropped
    for c in s.chars() {
        let cp = c as u32;
        if c == '\t' || c == '\n' || c == '\r' {
            out.push(' ');
        } else if cp < 0x20 || cp == 0x7F || (0x80..0xA0).contains(&cp) || is_emoji_or_mark(c) {
            continue;
        } else if cp < 0x100 {
            out.push(c);
        } else if let Some(t) = deunicode::deunicode_char(c) {
            // CJK gives "Ri " per character: separate from the previous word only once
            if t.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                && out.ends_with(|ch: char| ch.is_ascii_alphanumeric())
                && t.ends_with(' ')
            {
                out.push(' ');
            }
            out.push_str(t);
        }
    }
    // collapse whitespace
    let mut res = String::with_capacity(out.len());
    for w in out.split_whitespace() {
        if !res.is_empty() {
            res.push(' ');
        }
        res.push_str(w);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::cc_text;

    #[test]
    fn samples() {
        for (a, b) in [
            ("Für Elise – Beethoven", "Für Elise - Beethoven"),
            ("Café ñandú ß", "Café ñandú ß"),
            ("Кино – Группа крови", "Kino - Gruppa krovi"),
            ("“Quotes” … ok", "\"Quotes\" ... ok"),
            ("🔥 Fire 🔥 Mix", "Fire Mix"),
            ("Ελληνικά", "Ellenika"),
        ] {
            assert_eq!(cc_text(a), b, "input {a}");
        }
        for s in ["米津玄師 - Lemon", "YOASOBI「アイドル」", "BTS (방탄소년단) 'Dynamite'", "عمرو دياب"] {
            let o = cc_text(s);
            println!("{s} -> {o}");
            assert!(o.chars().all(|c| (c as u32) < 0x100) && !o.contains('?'), "{o}");
        }
    }
}
