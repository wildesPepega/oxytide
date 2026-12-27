//! What LRCLIB knows about a song. An answer comes from the net and is hostile until it has passed.

mod client;
mod yaml;

use serde_json::Value;

use crate::model::Lyrics;
pub use client::{Answer, Ask, Client};
use yaml::Node;

const BODY: usize = 1024 * 1024;
const LYRICSFILE: usize = 512 * 1024;
const PLAIN: usize = 64 * 1024;
const LINES: usize = 2000;
const LINE_CHARS: usize = 1000;
/// A fast rap of 20 minutes in Cyrillic, the longest song whose words are checked, takes some 50 KiB.
const ALL_LINES: usize = 64 * 1024;
const WORDS: usize = 20_000;
const WORD_CHARS: usize = 200;
const LATEST_MS: u32 = 60 * 60 * 1000;
const SHORT_GAP_MS: u32 = 100;

pub struct Record {
    /// Lines, text and, if the record has them, the times of the words, as the views take them.
    pub lyrics: Lyrics,
    pub words: Option<Words>,
}

pub struct Words {
    /// The start of every word LRCLIB times, in seconds, for the check.
    pub starts: Vec<f64>,
    /// The share of gaps under 100 ms between neighbouring words of a line.
    pub short_gaps: f32,
}

/// `None`: nothing to show (instrumental, no text, no JSON).
pub fn read(body: &[u8]) -> Option<Record> {
    if body.len() > BODY {
        return None;
    }
    let answer: Value = serde_json::from_slice(body).ok()?;
    if answer["instrumental"] == true {
        return None;
    }
    let field = |name: &str| answer[name].as_str().unwrap_or("");
    let plain = plain_text(field("plainLyrics"));
    let lyricsfile = field("lyricsfile");
    let timed = if lyricsfile.is_empty() || lyricsfile.len() > LYRICSFILE { None } else { read_lyricsfile(lyricsfile) };
    if let Some(record) = timed {
        return Some(Record { lyrics: Lyrics { plain, ..record.lyrics }, ..record });
    }
    let synced = synced_lines(field("syncedLyrics"));
    let has_something = !synced.is_empty() || !plain.is_empty();
    has_something.then(|| Record { lyrics: Lyrics { plain, synced, word_times: Vec::new() }, words: None })
}

fn plain_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut text: String = text.chars().filter_map(|c| if c == '\n' { Some(c) } else { without_control(c) }).collect();
    text.truncate(text.floor_char_boundary(PLAIN));
    // Every line is laid out in every frame.
    if let Some((end, _)) = text.match_indices('\n').nth(LINES - 1) {
        text.truncate(end + 1);
    }
    if text.trim().is_empty() { String::new() } else { text }
}

fn synced_lines(text: &str) -> Vec<(f64, String)> {
    let mut lines: Vec<(f64, &str)> = Vec::new();
    for line in text.lines() {
        let first = lines.len();
        let mut rest = line.trim();
        while let Some((stamp, after)) = rest.find(']').map(|end| rest.split_at(end + 1)) {
            let Some((at, _)) = crate::tidal::parse_synced_lyrics(stamp).pop() else { break };
            lines.push((at, ""));
            rest = after.trim_start();
        }
        lines[first..].iter_mut().for_each(|(_, text)| *text = rest);
    }
    lines.retain(|(at, _)| (0.0..=seconds(LATEST_MS)).contains(at));
    // Before the texts are copied: many times can share one long text.
    if !are_within_limits(lines.iter().map(|&(_, text)| text)) {
        return Vec::new();
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let lines: Vec<(f64, String)> = lines.into_iter().map(|(at, text)| (at, line_text(text))).collect();
    if lines.iter().any(|(_, text)| !text.is_empty()) { lines } else { Vec::new() }
}

/// A tab or a line break parts words, so a space takes its place.
fn without_control(c: char) -> Option<char> {
    if c.is_control() { c.is_whitespace().then_some(' ') } else { Some(c) }
}

fn line_text(text: &str) -> String {
    text.chars().filter_map(without_control).collect::<String>().trim().to_string()
}

fn are_within_limits<'a>(lines: impl Iterator<Item = &'a str> + Clone) -> bool {
    lines.clone().count() <= LINES && lines.clone().all(|line| line.chars().count() <= LINE_CHARS) && lines.map(str::len).sum::<usize>() <= ALL_LINES
}

fn seconds(ms: u32) -> f64 {
    f64::from(ms) / 1000.0
}

struct Line {
    text: String,
    start: u32,
    end: Option<u32>,
    words: Vec<Word>,
}

struct Word {
    /// With the spaces that part it from its neighbours.
    text: String,
    start: u32,
}

/// The lines and words of a `lyricsfile`, without the plain text. `None` unless all of it can be believed.
fn read_lyricsfile(text: &str) -> Option<Record> {
    let Some(file) = yaml::read(text) else {
        log::info!("LRCLIB: a lyricsfile in a form that is not known, its word times are left out");
        return None;
    };
    if file.get("version")?.text() != Some("1.0") || has_offset(&file) || file.get("metadata").is_some_and(has_offset) {
        return None;
    }
    let Node::List(lines) = file.get("lines")? else { return None };
    let lines = lines.iter().map(line).collect::<Option<Vec<Line>>>()?;
    let count: usize = lines.iter().map(|line| line.words.len()).sum();
    if count > WORDS || !are_within_limits(lines.iter().map(|line| line.text.as_str())) || !lines.is_sorted_by_key(|line| line.start) {
        return None;
    }

    let nexts = lines.iter().skip(1).map(|line| Some(line.start)).chain([None]);
    let word_times: Vec<_> = lines.iter().zip(nexts).map(|(line, next)| line.word_times(next)).collect();
    if word_times.iter().all(Vec::is_empty) {
        return None;
    }
    let words = Words { starts: lines.iter().flat_map(|line| &line.words).map(|word| seconds(word.start)).collect(), short_gaps: short_gaps(&lines) };
    let synced = lines.into_iter().map(|line| (seconds(line.start), line.text)).collect();
    Some(Record { lyrics: Lyrics { plain: String::new(), synced, word_times }, words: Some(words) })
}

/// The format does not settle which way an offset moves the times.
fn has_offset(map: &Node) -> bool {
    let is_set = map.get("offset_ms").is_some_and(|offset| !matches!(offset, Node::None) && offset.text() != Some("0"));
    is_set || matches!(map, Node::Block)
}

fn line(node: &Node) -> Option<Line> {
    let words = match node.get("words") {
        None | Some(Node::None) => Vec::new(),
        Some(Node::List(words)) => words.iter().map(word).collect::<Option<Vec<Word>>>()?,
        Some(_) => return None,
    };
    let end = match node.get("end_ms") {
        None | Some(Node::None) => None,
        Some(end) => Some(milliseconds(end)?),
    };
    let line = Line { text: line_text(node.get("text")?.text()?), start: milliseconds(node.get("start_ms")?)?, end, words };
    let spelled: String = line.words.iter().map(|word| word.text.as_str()).collect();
    let is_spelled = spelled.split_whitespace().eq(line.text.split_whitespace());
    (is_spelled && line.words.is_sorted_by_key(|word| word.start)).then_some(line)
}

fn word(node: &Node) -> Option<Word> {
    let text: String = node.get("text")?.text()?.chars().filter_map(without_control).collect();
    let start = milliseconds(node.get("start_ms")?)?;
    (text.chars().count() <= WORD_CHARS).then_some(Word { text, start })
}

fn milliseconds(node: &Node) -> Option<u32> {
    let digits = node.text().filter(|text| text.bytes().all(|b| b.is_ascii_digit()))?;
    digits.parse().ok().filter(|&ms| ms <= LATEST_MS)
}

impl Line {
    /// Start and end of every piece of the line that stands between spaces. LRCLIB's words can hold several of
    /// them, or only a part of one.
    fn word_times(&self, next_line: Option<u32>) -> Vec<(f64, f64)> {
        let mut times: Vec<(f64, f64)> = Vec::new();
        let mut is_inside = false;
        for (i, word) in self.words.iter().enumerate() {
            let end = match self.words.get(i + 1) {
                Some(next) => next.start,
                None => [self.end, next_line].into_iter().flatten().find(|&end| end >= word.start).unwrap_or(word.start),
            };
            let (start, end) = (seconds(word.start), seconds(end));
            for c in word.text.chars() {
                match times.last_mut() {
                    _ if c.is_whitespace() => {}
                    Some(piece) if is_inside => piece.1 = end,
                    _ => times.push((start, end)),
                }
                is_inside = !c.is_whitespace();
            }
        }
        times
    }
}

/// The share of gaps between neighbouring words of a line that are too short to be sung.
fn short_gaps(lines: &[Line]) -> f32 {
    let gaps = lines.iter().flat_map(|line| line.words.windows(2)).map(|pair| pair[1].start - pair[0].start);
    let (short, all) = gaps.fold((0, 0), |(short, all), gap| (short + u32::from(gap < SHORT_GAP_MS), all + 1));
    if all == 0 { 0.0 } else { short as f32 / all as f32 }
}

#[cfg(test)]
pub mod tests {
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;

    pub const EXAMPLE: &str = r#"{"id": 1, "trackName": "Paper Boats", "artistName": "Nobody", "albumName": "Examples",
 "duration": 181.0, "instrumental": false,
 "plainLyrics": "Green lamps hum\n", "syncedLyrics": "[00:12.50] Green lamps hum",
 "lyricsfile": "version: '1.0'\nmetadata:\n  title: Paper Boats\n  duration_ms: 181000\n  instrumental: false\nlines:\n- text: Green lamps hum\n  start_ms: 12500\n  end_ms: 14900\n  words:\n  - text: 'Green '\n    start_ms: 12500\n  - text: 'lamps '\n    start_ms: 13010\n  - text: hum\n    start_ms: 13640\nplain: |\n  Green lamps hum\n"}"#;

    fn example_file() -> String {
        serde_json::from_str::<Value>(EXAMPLE).unwrap()["lyricsfile"].as_str().unwrap().to_string()
    }

    fn answer(lyricsfile: &str) -> Vec<u8> {
        json!({ "plainLyrics": "First\nSecond", "syncedLyrics": "[00:02.00] Second\n[00:01.00] First", "lyricsfile": lyricsfile }).to_string().into()
    }

    fn line_with(text: &str, start: u32, end: Option<u32>, words: &[(&str, u32)]) -> String {
        let end = end.map_or(String::new(), |end| format!("  end_ms: {end}\n"));
        let words: String = words.iter().map(|(word, at)| format!("  - text: '{word}'\n    start_ms: {at}\n")).collect();
        format!("- text: '{text}'\n  start_ms: {start}\n{end}  words:\n{words}")
    }

    /// A line whose words spell it.
    fn line(start: u32, end: Option<u32>, words: &[(&str, u32)]) -> String {
        let text: String = words.iter().map(|(word, _)| *word).collect();
        line_with(text.trim_end(), start, end, words)
    }

    fn file(lines: &[String]) -> String {
        format!("version: '1.0'\nlines:\n{}", lines.concat())
    }

    #[track_caller]
    fn with_words(lyricsfile: &str) -> (Lyrics, Words) {
        let record = read(&answer(lyricsfile)).expect("a record");
        (record.lyrics, record.words.expect("words"))
    }

    #[track_caller]
    fn assert_only_lines(lyricsfile: &str) {
        let record = read(&answer(lyricsfile)).expect("a record");
        assert!(record.words.is_none() && record.lyrics.word_times.is_empty());
        assert_eq!(record.lyrics.synced, [(1.0, "First".into()), (2.0, "Second".into())]);
        assert_eq!(record.lyrics.plain, "First\nSecond");
    }

    fn synced(text: &str) -> Vec<(f64, String)> {
        read(json!({ "plainLyrics": "la", "syncedLyrics": text }).to_string().as_bytes()).expect("a record").lyrics.synced
    }

    #[test]
    fn the_example_has_three_words() {
        let Record { lyrics, words } = read(EXAMPLE.as_bytes()).expect("a record");
        let words = words.expect("words");
        assert_eq!(lyrics.synced, [(12.5, "Green lamps hum".into())]);
        assert_eq!(lyrics.word_times, [[(12.5, 13.01), (13.01, 13.64), (13.64, 14.9)]]);
        assert_eq!(lyrics.plain, "Green lamps hum\n");
        assert_eq!(words.starts, [12.5, 13.01, 13.64]);
        assert_eq!(words.short_gaps, 0.0);
    }

    #[test]
    fn a_file_of_lrcget_has_words() {
        // Written by the library LRCGET uses, npm's `yaml` 2.8.3.
        let written = include_str!("lrclib/lrcget.yaml");
        let (lyrics, words) = with_words(written);
        let lines = [
            (1.0, "Seven wooden kettles sing below the attic stairs, and every one of them - so they say: is tuned to rain"),
            (8.0, ""),
            (9.0, "Seven wooden kettles sing below the attic stairs and nobody has ever learned - not one - to pour the tea"),
            (22.0, "\"Paint the harbour yellow,\" said the cat, \"and paint it twice: once for luck, and once for Tuesday night\""),
            (28.0, "Möhren und 雨の日 #1"),
        ];
        assert_eq!(lyrics.synced, lines.map(|(at, text)| (at, text.to_string())));
        assert_eq!(words.starts.len(), 5 + 5 + 4 + 6);
        assert_eq!(lyrics.word_times[4], [(28.0, 28.25), (28.25, 28.5), (28.5, 29.0), (29.0, 30.0)]);
        assert_only_lines(&written.replace("\n      so they say", "\n   so they say"));
    }

    #[test]
    fn a_word_is_what_stands_between_spaces() {
        let (lyrics, words) = with_words(&file(&[
            line(1000, Some(3000), &[("la la ", 1000), ("oh", 2000)]),
            line(4000, Some(9000), &[("Hal", 4000), ("le", 4500), ("lu", 5000), ("jah ", 5500), ("a", 6000), (" b", 6500), ("c", 7000)]),
        ]));
        assert_eq!(lyrics.synced, [(1.0, "la la oh".into()), (4.0, "Hallelujah a bc".into())]);
        assert_eq!(lyrics.word_times, [vec![(1.0, 2.0), (1.0, 2.0), (2.0, 3.0)], vec![(4.0, 6.0), (6.0, 6.5), (6.5, 9.0)]]);
        assert_eq!(words.starts, [1.0, 2.0, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0]);
    }

    #[test]
    fn the_last_word_ends_with_its_line_or_at_the_next_or_at_once() {
        let ends = |lines: &[String]| -> Vec<(f64, f64)> { with_words(&file(lines)).0.word_times.into_iter().map(|line| *line.last().unwrap()).collect() };
        assert_eq!(ends(&[line(1000, None, &[("a ", 1000), ("b", 2000)]), line(5000, None, &[("c", 5000)])]), [(2.0, 5.0), (5.0, 5.0)]);
        assert_eq!(ends(&[line(1000, Some(1500), &[("a", 2000)]), line(5000, Some(4000), &[("b", 5000)])]), [(2.0, 5.0), (5.0, 5.0)], "a line that ends before its last word");
        assert_eq!(ends(&[line(1000, None, &[("a", 6000)]), line(5000, None, &[("b", 5000)])]), [(6.0, 6.0), (5.0, 5.0)], "a word after the start of the next line");
        let null = file(&[line(1000, None, &[("a", 1000)]).replace("  words", "  end_ms: null\n  words")]);
        assert_eq!(with_words(&null).0.word_times, [[(1.0, 1.0)]]);
    }

    #[test]
    fn short_gaps_are_counted_within_a_line() {
        let share = |lines: &[String]| with_words(&file(lines)).1.short_gaps;
        let four = line(0, None, &[("a ", 0), ("b ", 50), ("c ", 200), ("d", 260)]);
        assert_eq!(share(std::slice::from_ref(&four)), 2.0 / 3.0);
        assert_eq!(share(&[four, line(300, None, &[("e", 300)])]), 2.0 / 3.0);
        assert_eq!(share(&[line(0, None, &[("a", 0)]), line(50, None, &[("b", 50)])]), 0.0);
        assert_eq!(share(&[line(0, None, &[("a ", 0), ("b ", 99), ("c", 199)])]), 0.5);
    }

    #[test]
    fn a_line_without_text_needs_no_words() {
        let breaks = ["- text: ''\n  start_ms: 3000\n", "- text: ''\n  start_ms: 3000\n  words:\n"];
        for pause in breaks {
            let (lyrics, _) = with_words(&file(&[line(1000, None, &[("a", 1000)]), pause.into(), line(5000, None, &[("b", 5000)])]));
            assert_eq!(lyrics.synced, [(1.0, "a".into()), (3.0, String::new()), (5.0, "b".into())]);
            assert_eq!(lyrics.word_times, [vec![(1.0, 3.0)], vec![], vec![(5.0, 5.0)]]);
            assert_only_lines(&file(&[pause.into()]));
        }
        assert_only_lines(&file(&[line(1000, None, &[(" ", 1000)])]));
    }

    #[test]
    fn a_lyricsfile_that_is_not_believed_leaves_the_lines() {
        let good = example_file();
        with_words(&good);
        for (part, instead) in [
            ("'lamps '", "'lamp '"),
            ("'lamps '", "lamps"),
            ("- text: hum\n    start_ms: 13640", "- text: hum\n    start_ms: 13640\n  - text: '!'\n    start_ms: 13700"),
            ("text: hum", "text: |\n      hum"),
            ("text: hum", "text: null"),
            ("text: hum", "sung: hum"),
            ("text: Green lamps hum", "text: null"),
            ("    start_ms: 13640", "    end_ms: 13640"),
            ("  start_ms: 12500\n  end", "  end"),
            ("version: '1.0'", "version: '2.0'"),
            ("version: '1.0'", "version: '1'"),
            ("version: '1.0'\n", ""),
            ("metadata:\n", "metadata:\n  offset_ms: 40\n"),
            ("metadata:\n", "offset_ms: 40\nmetadata:\n"),
            ("metadata:\n", "metadata:\n  offset_ms: -40\n"),
            ("metadata:\n", "metadata:\n  offset_ms: >-\n    4000\n"),
            ("metadata:\n", "offset_ms: |\n  4000\nmetadata:\n"),
            ("metadata:\n", "metadata: |\n"),
            ("end_ms: 14900", "end_ms: |\n    14900"),
            ("lines:\n", "lines:\n- la\n"),
            ("lines:\n", "words:\n"),
            ("Paper Boats", "[Paper Boats]"),
        ] {
            assert!(good.contains(part), "{part}");
            assert_only_lines(&good.replacen(part, instead, 1));
        }
        assert_only_lines(&file(&[line(1000, None, &[("a", 1000)]), "- text: b\n  start_ms: 2000\n".into()]));
        assert_only_lines(&file(&[line(1000, None, &[("a", 1000)]), "- text: b\n  start_ms: 2000\n  words: b\n".into()]));
        assert_only_lines(&file(&[line(1000, None, &[("a", 1000)]), "- text: ''\n  start_ms: 2000\n  words: |\n    b\n".into()]));
        with_words(&("\u{feff}".to_string() + &good));
        for nothing in ["", "lines:", "version: '1.0'", "version: '1.0'\nlines:\n", "- a", "la"] {
            assert_only_lines(nothing);
        }
        with_words(&good.replace("metadata:\n", "offset_ms: null\nmetadata:\n  offset_ms: 0\n"));
    }

    #[test]
    fn a_body_and_a_lyricsfile_have_a_largest_size() {
        let mut body = answer(&example_file());
        body.resize(1024 * 1024, b' ');
        assert!(read(&body).is_some());
        body.push(b' ');
        assert!(read(&body).is_none());

        let good = example_file();
        let largest = good.clone() + "#" + &"-".repeat(512 * 1024 - good.len() - 1);
        with_words(&largest);
        assert_only_lines(&(largest + "-"));
    }

    #[test]
    fn lines_have_a_largest_number_and_length() {
        let lines = |count| file(&vec![line(0, None, &[("a", 0)]); count]);
        assert_eq!(with_words(&lines(2000)).0.synced.len(), 2000);
        assert_only_lines(&lines(2001));

        let word = "ö".repeat(200);
        let long = |last: &str| line(0, None, &[(&word, 0), (&word, 0), (&word, 0), (&word, 0), (last, 0)]);
        assert_eq!(with_words(&file(&[long(&word)])).0.synced[0].1.chars().count(), 1000);
        let spaced = line_with(&(word.clone() + &" ".repeat(800) + "a"), 0, None, &[(&word, 0), (" a", 0)]);
        assert_only_lines(&file(&[spaced]));

        let word = "a".repeat(200);
        let full = line(0, None, &[(&word, 0), (&word, 0), (&word, 0), (&word, 0), (&word, 0)]);
        // 65 full lines and one of 400 letters and the rest make 64 KiB with a rest of 136
        let together = |rest: usize| file(&[vec![full.clone(); 65], vec![line(0, None, &[(&word, 0), (&word, 0), (&word[..rest], 0)])]].concat());
        with_words(&together(136));
        assert_only_lines(&together(137));
    }

    #[test]
    fn words_have_a_largest_number_and_length() {
        // So many words need a file that is larger than `read` takes.
        let words = |count: usize| file(&vec![vec![("a", 0); 1000]; count / 1000].iter().map(|words| line(0, None, words)).collect::<Vec<_>>());
        let most = words(20_000);
        assert_eq!(read_lyricsfile(&most).expect("words").words.expect("words").starts.len(), 20_000);
        assert!(read_lyricsfile(&(most + &line(0, None, &[("a", 0)]))).is_none());

        let word = |length| file(&[line(0, None, &[(&"ö".repeat(length), 0)])]);
        with_words(&word(200));
        assert_only_lines(&word(201));
    }

    #[test]
    fn times_are_whole_milliseconds_within_an_hour() {
        let at = |line: &str, end: &str, word: &str| format!("version: '1.0'\nlines:\n- text: a\n  start_ms: {line}\n  end_ms: {end}\n  words:\n  - text: a\n    start_ms: {word}\n");
        with_words(&at("0", "0", "0"));
        assert_eq!(with_words(&at("3600000", "3600000", "3600000")).0.word_times, [[(3600.0, 3600.0)]]);
        for time in ["3600001", "-1", "+1", "1.5", "1e3", "0x1F", "1_000", "nan", "99999999999999999999", "''", "' 1'", "١"] {
            assert_only_lines(&at(time, "1", "1"));
            assert_only_lines(&at("1", time, "1"));
            assert_only_lines(&at("1", "1", time));
        }
    }

    #[test]
    fn starts_do_not_go_back() {
        let two = |first, second| file(&[line(first, None, &[("a", first)]), line(second, None, &[("b", second)])]);
        with_words(&two(1000, 1000));
        assert_only_lines(&two(1000, 999));
        let words = |first, second| file(&[line(0, None, &[("a ", first), ("b", second)])]);
        with_words(&words(1000, 1000));
        assert_only_lines(&words(1000, 999));
    }

    #[test]
    fn control_characters_are_removed() {
        let (lyrics, _) = with_words("version: '1.0'\nlines:\n- text: \"\\x1b[1mla\\0 la\\n\"\n  start_ms: 0\n  words:\n  - text: \"\\x1b[1mla \"\n    start_ms: 0\n  - text: \"l\\u009ba\\t\"\n    start_ms: 1\n");
        assert_eq!(lyrics.synced, [(0.0, "[1mla la".into())]);
        assert_eq!(synced("[00:01.00] l\u{7}a\u{9b}"), [(1.0, "la".into())]);
        assert_eq!(read(br#"{"plainLyrics": "l\u0000a\r\nla\u001b"}"#).expect("a record").lyrics.plain, "la\nla");
    }

    #[test]
    fn a_tab_or_a_line_break_parts_words() {
        let two = |line: &str, word: &str| format!("version: '1.0'\nlines:\n- text: {line}\n  start_ms: 0\n  words:\n  - text: {word}\n    start_ms: 0\n  - text: lamps\n    start_ms: 500\n");
        for blank in ["\\t", "\\n", "\\r\\n", "\\v", "\\f", "\\N", " "] {
            for (line, word) in [(blank, blank), (" ", blank), (blank, " ")] {
                let (lyrics, _) = with_words(&two(&format!("\"green{line}lamps\""), &format!("\"green{word}\"")));
                assert_eq!(lyrics.synced[0].1.split_whitespace().collect::<Vec<_>>(), ["green", "lamps"], "{blank}");
                assert_eq!(lyrics.word_times, [[(0.0, 0.5), (0.5, 0.5)]]);
            }
        }
        assert_eq!(with_words(&two("green\n\n    lamps", "'green '")).0.synced, [(0.0, "green lamps".into())]);
        assert_only_lines(&two("\"green\\tlamps\"", "green"));
        assert_eq!(synced("[00:01.00] green\tlamps\u{85}hum"), [(1.0, "green lamps hum".into())]);
        assert_eq!(read(br#"{"plainLyrics": "green\tlamps\r\nhum\rla\n"}"#).expect("a record").lyrics.plain, "green lamps\nhum\nla\n");
    }

    #[test]
    fn a_synced_line_can_have_several_times() {
        assert_eq!(synced("[00:01.00][00:05.00] green lamps\n[00:03.00] hum"), [(1.0, "green lamps".into()), (3.0, "hum".into()), (5.0, "green lamps".into())]);
        assert_eq!(synced("[00:01.00] [00:02.00]\t[61:00.00] [la] hum [00:09.00]"), [1.0, 2.0].map(|at| (at, "[la] hum [00:09.00]".to_string())));
        assert_eq!(synced(&("[00:01.00]".repeat(2000) + "a")).len(), 2000);
        assert_eq!(synced(&("[00:01.00]".repeat(2001) + "a")), []);
        for hostile in ["[0:0]".repeat(200_000), "[0:0]".repeat(100_000) + &"a".repeat(500_000), "[0:0]a\n".repeat(140_000), "[".repeat(1_000_000), "]".repeat(1_000_000)] {
            assert!(!has_words(json!({ "syncedLyrics": hostile }).to_string().as_bytes()));
        }
    }

    #[test]
    fn synced_lines_are_sorted_and_have_times_that_can_be() {
        let lines = synced("[00:30.00] c\n[00:10.00] a\n[inf:00] x\n[nan:00] x\n[00:nan] x\n[60:00.01] x\n[-1:00] x\n[ar: x]\nx\n[60:00.00] d\n[00:20.00] b1\n[00:20.00] b2\n[00:25.00]");
        assert_eq!(lines, [(10.0, "a"), (20.0, "b1"), (20.0, "b2"), (25.0, ""), (30.0, "c"), (3600.0, "d")].map(|(at, text)| (at, text.to_string())));
        assert_eq!(synced("[00:01.00]\n[00:02.00] \n"), [], "no line has a text");
    }

    #[test]
    fn synced_lines_keep_to_the_same_limits() {
        assert_eq!(synced(&"[00:01.00] a\n".repeat(2000)).len(), 2000);
        assert_eq!(synced(&"[00:01.00] a\n".repeat(2001)), []);
        assert_eq!(synced(&format!("[00:01.00] {}", "ö".repeat(1000))).len(), 1);
        assert_eq!(synced(&format!("[00:01.00] {}", "ö".repeat(1001))), []);
        let full = format!("[00:01.00] {}\n", "a".repeat(1000)).repeat(65);
        assert_eq!(synced(&format!("{full}[00:01.00] {}", "a".repeat(536))).len(), 66);
        assert_eq!(synced(&format!("{full}[00:01.00] {}", "a".repeat(537))), []);
    }

    #[test]
    fn text_without_times_is_text_without_lines() {
        let plain = |text: &str| read(json!({ "plainLyrics": text, "syncedLyrics": null, "lyricsfile": null }).to_string().as_bytes()).expect("a record");
        let record = plain("la\nla");
        assert!(record.words.is_none() && record.lyrics.synced.is_empty() && record.lyrics.word_times.is_empty());
        assert_eq!(record.lyrics.plain, "la\nla");
        assert_eq!(plain(&"a".repeat(64 * 1024)).lyrics.plain.len(), 64 * 1024);
        assert_eq!(plain(&"a".repeat(64 * 1024 + 1)).lyrics.plain.len(), 64 * 1024);
        assert_eq!(plain(&("a".to_string() + &"ö".repeat(64 * 1024))).lyrics.plain.len(), 64 * 1024 - 1);
        assert_eq!(plain(&"a\n".repeat(2000)).lyrics.plain, "a\n".repeat(2000));
        assert_eq!(plain(&"a\n".repeat(2001)).lyrics.plain, "a\n".repeat(2000));
        assert_eq!(plain(&("a\r".repeat(2000) + "b")).lyrics.plain, "a\n".repeat(2000));
    }

    #[test]
    fn nothing_to_show_is_no_record() {
        let instrumental = EXAMPLE.replacen("\"instrumental\": false", "\"instrumental\": true", 1);
        let blank = json!({ "plainLyrics": " \n", "syncedLyrics": "", "lyricsfile": "" }).to_string();
        for body in [&instrumental, "{}", "[]", "null", "3", "\"la\"", "", "la", "{\"plainLyrics\": \"la\"", "{\"plainLyrics\": 3}", &blank] {
            assert!(read(body.as_bytes()).is_none(), "{body}");
        }
        assert!(read(b"\xff").is_none());
    }

    struct Dice(u64);

    impl Dice {
        fn below(&mut self, count: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 11) as f64 / (1_u64 << 53) as f64 * count as f64) as usize
        }

        fn mutate(&mut self, bytes: &mut Vec<u8>) {
            let from = self.below(bytes.len());
            let to = (from + 1 + self.below(40)).min(bytes.len());
            match self.below(3) {
                0 => bytes[from] = if self.below(2) == 0 { b"'\"\\:- \n\t#|[0129a"[self.below(16)] } else { self.below(256) as u8 },
                1 => bytes.splice(to..to, bytes[from..to].to_vec()).for_each(drop),
                _ => bytes.drain(from..to).for_each(drop),
            }
        }
    }

    /// The best of three, because other programs may take the processor away.
    #[track_caller]
    fn within_2_s<T>(mut work: impl FnMut() -> T) -> T {
        for _ in 0..3 {
            let began = Instant::now();
            let result = work();
            if began.elapsed() < Duration::from_secs(2) {
                return result;
            }
        }
        panic!("takes longer than 2 s");
    }

    /// Reads the body and says whether it has words. Whatever comes back must keep to the limits and be of use to the views.
    #[track_caller]
    fn has_words(body: &[u8]) -> bool {
        let Some(Record { lyrics, words }) = within_2_s(|| read(body)) else { return false };
        assert!(!lyrics.synced.is_empty() || !lyrics.plain.is_empty());
        assert!(lyrics.plain.len() <= 64 * 1024 && !lyrics.plain.contains(|c: char| c.is_control() && c != '\n'));
        assert!(lyrics.plain.lines().count() <= 2000);
        assert!(lyrics.synced.len() <= 2000 && lyrics.synced.iter().map(|(_, text)| text.len()).sum::<usize>() <= 64 * 1024);
        assert!(lyrics.synced.iter().all(|(at, text)| (0.0..=3600.0).contains(at) && text.chars().count() <= 1000 && !text.contains(char::is_control)));
        assert!(lyrics.synced.is_sorted_by_key(|(at, _)| *at));
        let Some(words) = words else {
            assert!(lyrics.word_times.is_empty());
            return false;
        };
        assert!((1..=20_000).contains(&words.starts.len()) && words.starts.iter().all(|at| (0.0..=3600.0).contains(at)));
        assert!((0.0..=1.0).contains(&words.short_gaps));
        assert_eq!(lyrics.word_times.len(), lyrics.synced.len());
        assert!(crate::lyrics::build(&lyrics, 200.0).iter().all(|line| line.sung.is_some() != line.words.is_empty()));
        true
    }

    #[test]
    fn random_bytes_do_no_harm() {
        let mut dice = Dice(1);
        for _ in 0..20_000 {
            let bytes: Vec<u8> = (0..dice.below(4097)).map(|_| dice.below(256) as u8).collect();
            assert!(!has_words(&bytes));
            assert!(!has_words(&answer(&String::from_utf8_lossy(&bytes))));
        }
    }

    #[test]
    fn a_damaged_answer_does_no_harm() {
        let mut dice = Dice(2);
        let mut with_words = [0; 2];
        for round in 0..20_000 {
            let is_file = round % 2 == 0;
            let mut bytes = if is_file { example_file() } else { EXAMPLE.to_string() }.into_bytes();
            for _ in 0..1 + dice.below(3) {
                dice.mutate(&mut bytes);
            }
            let body = if is_file { answer(&String::from_utf8_lossy(&bytes)) } else { bytes };
            with_words[usize::from(is_file)] += usize::from(has_words(&body));
        }
        assert!(with_words.iter().all(|count| (500..9500).contains(count)), "the damage is too great or too small: {with_words:?}");
    }

    #[test]
    fn an_answer_that_stops_does_no_harm() {
        for end in 0..EXAMPLE.len() {
            assert!(!has_words(&EXAMPLE.as_bytes()[..end]));
        }
        let file = example_file();
        let with_words = (0..=file.len()).filter(|&end| has_words(&answer(&file[..end]))).count();
        assert!((1..100).contains(&with_words), "{with_words}");
    }

    #[test]
    fn large_and_deep_files_do_no_harm() {
        let signs = ["a", " ", "'", "''", "\"", "\\", "- ", "-", ": ", "a: ", ":", "#", " #", "|", "[", "\t", "\r", "ö", "\n", "a\n   ", "''\n   ", "\\\n   ", "\\ \n   ", "\n   #"];
        for sign in signs {
            for start in ["", "a: ", "a: '", "a: \"", "- ", "version: '1.0'\nlines:\n- text: "] {
                let line = start.to_string() + &sign.repeat((512 * 1024 - start.len()) / sign.len());
                assert!(!has_words(&answer(&line)));
            }
        }
        for line in ["- - - -", "- - - - - - - -", "- a: 1", "- ", "a: |", "#", ""] {
            let lines = format!("{line}\n").repeat(100_000);
            within_2_s(|| yaml::read(&lines));
            assert!(!has_words(&answer(&lines[..lines.len().min(512 * 1024)])));
        }
        let keys: String = (0..60_000).map(|key| format!("{key:x}:\n")).collect();
        assert!(within_2_s(|| yaml::read(&keys)).is_some());

        let deep_maps: String = (0..3000).map(|level| format!("{}a:\n", " ".repeat(level))).collect();
        let deep_lists: String = (0..3000).map(|level| format!("{}-\n", " ".repeat(level))).collect();
        for deep in [deep_maps, deep_lists, "- ".repeat(3000)] {
            assert!(within_2_s(|| yaml::read(&deep)).is_none());
        }
        for deep in ["[".repeat(3000), "{\"a\":".repeat(3000), "[".repeat(3000) + &"]".repeat(3000)] {
            assert!(!has_words(deep.as_bytes()));
        }
        assert!(!has_words(format!("[{}0]", "0,".repeat(500_000)).as_bytes()));
    }
}
