//! Decoding file bytes into displayable lines, and mapping positions between
//! the raw text and what the viewer shows (tabs expanded, controls visible).

use crate::model::{Line, StyledText, TextDoc, char_width};

pub const TAB_WIDTH: usize = 4;

/// How a text file was stored (kept when saving it back).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// UTF-8 with a byte-order mark.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }

    /// `text` in this encoding, with its byte-order mark.
    pub fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf8Bom => [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat(),
            Self::Utf16Le | Self::Utf16Be => {
                let be = self == Self::Utf16Be;
                let mut out = if be {
                    vec![0xFE, 0xFF]
                } else {
                    vec![0xFF, 0xFE]
                };
                for unit in text.encode_utf16() {
                    out.extend(if be {
                        unit.to_be_bytes()
                    } else {
                        unit.to_le_bytes()
                    });
                }
                out
            }
        }
    }
}

/// Decoded file text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// Without the byte-order mark.
    pub text: String,
    pub encoding: Encoding,
    /// Decoding replaced invalid bytes: saving it back would change them.
    pub lossy: bool,
}

/// Decodes text (UTF-8, or UTF-16 with a BOM). `None` if it looks binary.
pub fn decode(bytes: &[u8]) -> Option<Decoded> {
    let utf16 = |be: bool| {
        let (units, rest) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = units
            .iter()
            .map(|&c| {
                if be {
                    u16::from_be_bytes(c)
                } else {
                    u16::from_le_bytes(c)
                }
            })
            .collect();
        let strict = String::from_utf16(&units);
        let lossy = strict.is_err() || !rest.is_empty();
        Decoded {
            text: strict.unwrap_or_else(|_| String::from_utf16_lossy(&units)),
            encoding: if be {
                Encoding::Utf16Be
            } else {
                Encoding::Utf16Le
            },
            lossy,
        }
    };
    match bytes {
        [0xFF, 0xFE, ..] => return Some(utf16(false)),
        [0xFE, 0xFF, ..] => return Some(utf16(true)),
        _ => {}
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return None;
    }
    let (body, encoding) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(rest) => (rest, Encoding::Utf8Bom),
        None => (bytes, Encoding::Utf8),
    };
    Some(match std::str::from_utf8(body) {
        Ok(text) => Decoded {
            text: text.to_owned(),
            encoding,
            lossy: false,
        },
        Err(_) => Decoded {
            text: String::from_utf8_lossy(body).into_owned(),
            encoding,
            lossy: true,
        },
    })
}

/// How one raw character is shown: expanded tab, visible control, or itself.
fn shown(c: char, col: usize) -> (usize, Option<char>) {
    match c {
        '\t' => (TAB_WIDTH - col % TAB_WIDTH, None),
        '\u{0}'..='\u{1f}' => (1, Some(char::from_u32(0x2400 + c as u32).unwrap_or('?'))),
        '\u{7f}' => (1, Some('␡')),
        _ => (char_width(c), Some(c)),
    }
}

/// Expands tabs and makes control characters visible (`␛`, `␀`…).
pub fn clean_line(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for c in line.chars() {
        let (w, glyph) = shown(c, col);
        match glyph {
            Some(g) => out.push(g),
            None => out.extend(std::iter::repeat_n(' ', w)),
        }
        col += w;
    }
    out
}

/// Byte offset in `clean_line(raw)` of raw byte `raw_byte` (a char boundary).
pub fn display_offset(raw: &str, raw_byte: usize) -> usize {
    let mut col = 0;
    let mut out = 0;
    for (at, c) in raw.char_indices() {
        if at >= raw_byte {
            break;
        }
        let (w, glyph) = shown(c, col);
        out += glyph.map_or(w, char::len_utf8);
        col += w;
    }
    out
}

/// Raw byte offset for a byte offset in `clean_line(raw)`: a position inside an
/// expanded tab maps to the tab's start, or its end past the middle.
pub fn raw_offset(raw: &str, display_byte: usize) -> usize {
    let mut col = 0;
    let mut shown_at = 0;
    for (at, c) in raw.char_indices() {
        let (w, glyph) = shown(c, col);
        let len = glyph.map_or(w, char::len_utf8);
        if display_byte < shown_at + len {
            let past_middle = glyph.is_none() && display_byte - shown_at >= w.div_ceil(2);
            return if past_middle { at + c.len_utf8() } else { at };
        }
        shown_at += len;
        col += w;
    }
    raw.len()
}

/// Display column (cells) of raw byte `raw_byte` in `raw`.
pub fn display_col(raw: &str, raw_byte: usize) -> usize {
    let mut col = 0;
    for (at, c) in raw.char_indices() {
        if at >= raw_byte {
            break;
        }
        col += shown(c, col).0;
    }
    col
}

/// Raw byte offset nearest to display column `target` (for moving up/down).
pub fn byte_at_display_col(raw: &str, target: usize) -> usize {
    let mut col = 0;
    for (at, c) in raw.char_indices() {
        let w = shown(c, col).0;
        if col + w > target {
            return if target - col > w / 2 && w > 1 {
                at + c.len_utf8()
            } else {
                at
            };
        }
        col += w;
    }
    raw.len()
}

/// Splits text into cleaned lines (a final newline doesn't add an empty line).
pub fn lines(text: &str) -> Vec<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n').map(clean_line).collect()
}

pub fn plain_doc(lines: &[String]) -> TextDoc {
    TextDoc {
        lines: lines
            .iter()
            .map(|l| Line::new(StyledText::plain(l.as_str())))
            .collect(),
        gutter: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(d: Option<Decoded>) -> Option<String> {
        d.map(|d| d.text)
    }

    #[test]
    fn detects_binary_and_decodes_utf16() {
        assert_eq!(decode(b"\x7fELF\x00\x01"), None);
        assert_eq!(text(decode(b"\xEF\xBB\xBFhi")).as_deref(), Some("hi"));
        assert_eq!(text(decode(b"\xFF\xFEh\x00i\x00")).as_deref(), Some("hi"));
        assert_eq!(text(decode(b"caf\xC3\xA9")).as_deref(), Some("café"));
        let d = decode(b"caf\xE9").unwrap();
        assert!(d.lossy);
        assert!(!decode(b"ok").unwrap().lossy);
    }

    #[test]
    fn encodings_round_trip() {
        for bytes in [
            b"plain\r\n".to_vec(),
            b"\xEF\xBB\xBFbom".to_vec(),
            b"\xFF\xFEh\x00i\x00".to_vec(),
            b"\xFE\xFF\x00h\x00i".to_vec(),
        ] {
            let d = decode(&bytes).unwrap();
            assert_eq!(d.encoding.encode(&d.text), bytes, "{:?}", d.encoding);
        }
    }

    #[test]
    fn cleans_tabs_and_controls() {
        assert_eq!(clean_line("a\tb"), "a   b");
        assert_eq!(clean_line("\tx\r"), "    x");
        assert_eq!(clean_line("\x1b[0m"), "␛[0m");
    }

    #[test]
    fn maps_raw_and_display_offsets() {
        let raw = "a\tbé\x1bc";
        let shown = clean_line(raw);
        assert_eq!(shown, "a   bé␛c");
        for (r, d) in [(0, 0), (1, 1), (2, 4), (3, 5), (5, 7), (6, 10), (7, 11)] {
            assert_eq!(display_offset(raw, r), d, "raw {r}");
            assert_eq!(raw_offset(raw, d), r, "display {d}");
        }
        // Inside the expanded tab: its start, or its end past the middle.
        assert_eq!(raw_offset(raw, 2), 1);
        assert_eq!(raw_offset(raw, 3), 2);
        assert_eq!(display_col(raw, 2), 4);
        assert_eq!(byte_at_display_col(raw, 4), 2);
        assert_eq!(byte_at_display_col(raw, 99), raw.len());
    }

    #[test]
    fn splits_lines() {
        assert_eq!(lines("a\r\nb\n"), ["a", "b"]);
        assert_eq!(lines(""), [""]);
    }
}
