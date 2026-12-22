use std::io;
use std::io::Read;
use std::path::Path;

pub struct Cue {
    pub start: i64,
    pub end: i64,
    pub text: String,
}

fn time(value: &str) -> Option<i64> {
    let (main, fraction) = value.trim().split_once([',', '.'])?;
    if fraction.is_empty()
        || fraction.len() > 3
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mut fields = main.rsplit(':');
    let seconds = fields.next()?.parse::<i64>().ok()?;
    let minutes = fields.next()?.parse::<i64>().ok()?;
    let hours = fields.next().unwrap_or("0").parse::<i64>().ok()?;
    if fields.next().is_some()
        || !(0..60).contains(&seconds)
        || !(0..60).contains(&minutes)
        || !(0..1000).contains(&hours)
    {
        return None;
    }
    let millis = fraction.parse::<i64>().ok()? * 10i64.pow(3 - fraction.len() as u32);
    Some((hours * 3600 + minutes * 60 + seconds) * 10_000_000 + millis * 10_000)
}

fn strip_styles(text: &str, ass: bool) -> String {
    let (open, close) = if ass { ('{', '}') } else { ('<', '>') };
    let mut plain = String::new();
    let mut remaining = text;
    while let Some((before, tag)) = remaining.split_once(open) {
        plain.push_str(before);
        if let Some((_, after)) = tag.split_once(close) {
            remaining = after;
        } else {
            plain.push(open);
            remaining = tag;
            break;
        }
    }
    plain.push_str(remaining);
    if ass {
        plain
            .replace("\\N", "\n")
            .replace("\\n", "\n")
            .replace("\\h", " ")
    } else {
        plain
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&nbsp;", " ")
            .replace("&amp;", "&")
    }
}

fn parse(source: &str, ass: bool) -> Vec<Cue> {
    let source = source
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let clean = |start: &str, end: &str, text: &str| {
        let (start, end) = (time(start)?, time(end)?);
        if end <= start {
            return None;
        }
        let text = strip_styles(text.trim(), ass);
        (!text.is_empty()).then_some(Cue { start, end, text })
    };
    let mut cues: Vec<_> = if ass {
        source
            .lines()
            .filter_map(|line| {
                let mut fields = line.strip_prefix("Dialogue:")?.splitn(10, ',');
                let start = fields.nth(1)?;
                let end = fields.next()?;
                clean(start, end, fields.nth(6)?)
            })
            .take(10000)
            .collect()
    } else {
        source
            .split("\n\n")
            .filter_map(|block| {
                let mut lines = block.lines().filter(|line| !line.trim().is_empty());
                let first = lines.next()?;
                let timing = if first.contains("-->") {
                    first
                } else {
                    lines.next()?
                };
                let (start, end) = timing.split_once("-->")?;
                clean(
                    start,
                    end.split_whitespace().next()?,
                    &lines.collect::<Vec<_>>().join("\n"),
                )
            })
            .take(10000)
            .collect()
    };
    cues.sort_by_key(|cue| cue.start);
    cues
}

pub fn load(path: &Path) -> io::Result<Vec<Cue>> {
    let mut file = String::new();
    std::fs::File::open(path)?
        .take(1_048_577)
        .read_to_string(&mut file)?;
    if file.len() > 1_048_576 {
        return Err(io::Error::other("Subtitle files are limited to 1 MiB."));
    }
    let ass = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ass"));
    let cues = parse(&file, ass);
    if cues.is_empty() {
        return Err(io::Error::other(
            "No timed text was detected. Choose a UTF-8 SRT, WebVTT, or ASS file.",
        ));
    }
    Ok(cues)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_three_timed_text_formats() {
        let examples = [
            (
                "1\r\n00:00:01,250 --> 00:00:03,000\r\n<i>First</i>\r\nSecond",
                false,
            ),
            (
                "WEBVTT\n\n00:01.250 --> 00:03.000 align:middle\n<i>First</i>\nSecond",
                false,
            ),
            (
                "Dialogue: 0,0:00:01.25,0:00:03.00,Default,,0,0,0,,{\\i1}First\\NSecond",
                true,
            ),
        ];
        for (text, ass) in examples {
            let cues = parse(text, ass);
            assert_eq!(cues.len(), 1);
            assert_eq!((cues[0].start, cues[0].end), (12_500_000, 30_000_000));
            assert_eq!(cues[0].text, "First\nSecond");
        }
    }

    #[test]
    fn load_rejects_missing_file() {
        assert!(load(Path::new("missing-test-subtitles.srt")).is_err());
    }
}
