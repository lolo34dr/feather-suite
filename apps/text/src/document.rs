use std::io;

pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Eol {
    #[default]
    CrLf,
    Lf,
    Cr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Format {
    encoding: Encoding,
    eol: Eol,
}

impl Format {
    #[cfg(windows)]
    pub fn label(self) -> (&'static str, &'static str) {
        let encoding = match self.encoding {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        };
        let endings = match self.eol {
            Eol::CrLf => "CRLF",
            Eol::Lf => "LF",
            Eol::Cr => "CR",
        };
        (encoding, endings)
    }
}

pub fn decode(bytes: &[u8]) -> io::Result<(String, Format)> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected UTF-8 or UTF-16 with a byte-order mark. The file was left untouched.",
        )
    };
    let (text, encoding) = if let Some(bytes) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (
            String::from_utf8(bytes.to_vec()).map_err(|_| invalid())?,
            Encoding::Utf8Bom,
        )
    } else if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let little = bytes[0] == 0xFF;
        let (words, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(invalid());
        }
        let text = char::decode_utf16(words.iter().copied().map(|pair| {
            if little {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        }))
        .collect::<Result<String, _>>()
        .map_err(|_| invalid())?;
        (
            text,
            if little {
                Encoding::Utf16Le
            } else {
                Encoding::Utf16Be
            },
        )
    } else {
        (
            String::from_utf8(bytes.to_vec()).map_err(|_| invalid())?,
            Encoding::Utf8,
        )
    };
    if text.chars().any(|character| {
        character.is_control() && !matches!(character, '\r' | '\n' | '\t' | '\u{000c}')
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "This file contains binary control characters and cannot be edited as plain text.",
        ));
    }

    let eol = match text
        .find(['\r', '\n'])
        .map(|index| &text.as_bytes()[index..])
    {
        Some([b'\r', b'\n', ..]) => Eol::CrLf,
        Some([b'\r', ..]) => Eol::Cr,
        Some([b'\n', ..]) => Eol::Lf,
        _ => Eol::CrLf,
    };
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    Ok((normalized, Format { encoding, eol }))
}

pub fn encode(edit_text: &[u16], format: Format) -> io::Result<Vec<u8>> {
    let text = String::from_utf16(edit_text).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "The document contains an incomplete Unicode character.",
        )
    })?;
    let text = match format.eol {
        Eol::CrLf => text,
        Eol::Lf => text.replace("\r\n", "\n"),
        Eol::Cr => text.replace("\r\n", "\r"),
    };
    let bytes = match format.encoding {
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf8Bom => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let little = format.encoding == Encoding::Utf16Le;
            let mut bytes = if little {
                vec![0xFF, 0xFE]
            } else {
                vec![0xFE, 0xFF]
            };
            for word in text.encode_utf16() {
                bytes.extend(if little {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                });
            }
            bytes
        }
    };
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other(
            "The encoded document exceeds the 8 MiB limit.",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_formats_round_trip() {
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            for eol in [Eol::Lf, Eol::CrLf, Eol::Cr] {
                let text = "café \u{1d11e}\r\nsecond\r\n";
                let format = Format { encoding, eol };
                let bytes = encode(&text.encode_utf16().collect::<Vec<_>>(), format).unwrap();
                assert_eq!(decode(&bytes).unwrap(), (text.to_owned(), format));
            }
        }
    }

    #[test]
    fn invalid_encodings_are_rejected() {
        for bytes in [
            &[0xFF][..],
            &[0xFF, 0xFE, 0x00],
            &[0xFE, 0xFF, 0xD8, 0x00],
            b"a\0b",
        ] {
            assert!(decode(bytes).is_err());
        }
    }

    #[test]
    fn mixed_line_endings_follow_the_first_ending_on_save() {
        let (text, format) = decode(b"first\nsecond\r\nthird\rfourth").unwrap();
        assert_eq!(
            encode(&text.encode_utf16().collect::<Vec<_>>(), format).unwrap(),
            b"first\nsecond\nthird\nfourth"
        );
    }
}
