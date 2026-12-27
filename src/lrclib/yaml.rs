//! The part of YAML that the writers of a `lyricsfile` use: LRCGET's, which folds at 80 columns, and LRCLIB's own.
//! A scalar is always the text that stands there, never a number, a date or a truth value. Whatever else YAML knows
//! makes the file unreadable: nothing is guessed.

use std::collections::HashSet;
use std::iter::Peekable;
use std::str::{Chars, Lines};

#[derive(Debug, PartialEq)]
pub(super) enum Node {
    None,
    /// Text after a `|` or `>`, which is not read.
    Block,
    Text(String),
    Map(Vec<(String, Node)>),
    List(Vec<Node>),
}

impl Node {
    /// The value of `key` in a map.
    pub(super) fn get(&self, key: &str) -> Option<&Node> {
        let Node::Map(entries) = self else { return None };
        entries.iter().find(|(name, _)| name == key).map(|(_, value)| value)
    }

    pub(super) fn text(&self) -> Option<&str> {
        if let Node::Text(text) = self { Some(text) } else { None }
    }
}

/// How many maps and lists may lie in each other.
const DEPTH: usize = 8;
/// A number for the reason that stands in `escaped`.
const BYTE_ORDER_MARK: u32 = 0xfeff;

pub(super) fn read(text: &str) -> Option<Node> {
    let text = text.strip_prefix(|c| u32::from(c) == BYTE_ORDER_MARK).unwrap_or(text);
    // YAML ends a line at a lone carriage return too, `str::lines` does not.
    if text.split('\r').skip(1).any(|after| !after.starts_with('\n')) {
        return None;
    }
    let mut lines = text.lines().peekable();
    lines.next_if(|first| first.trim_end() == "---");
    let mut reader = Reader { lines, line: None };
    reader.advance()?;
    let node = reader.block(1)?;
    reader.line.is_none().then_some(node)
}

struct Reader<'a> {
    lines: Peekable<Lines<'a>>,
    /// The indentation and the rest of the line that is read next.
    line: Option<(usize, &'a str)>,
}

impl<'a> Reader<'a> {
    fn advance(&mut self) -> Option<()> {
        self.line = None;
        for line in self.lines.by_ref() {
            let (indent, rest) = split_indent(line);
            if is_empty(rest) || rest.starts_with('#') {
                continue;
            }
            let ends_document = indent == 0 && ["---", "..."].iter().any(|mark| rest.strip_prefix(mark).is_some_and(starts_apart));
            if rest.starts_with('\t') || ends_document {
                return None;
            }
            self.line = Some((indent, rest));
            break;
        }
        Some(())
    }

    /// The map or list that begins at the line that is read next.
    fn block(&mut self, depth: usize) -> Option<Node> {
        let (indent, line) = self.line?;
        if depth > DEPTH {
            None
        } else if item(line).is_some() {
            self.list(indent, depth)
        } else {
            self.map(indent, depth)
        }
    }

    fn list(&mut self, indent: usize, depth: usize) -> Option<Node> {
        let mut items = Vec::new();
        while let Some((at, line)) = self.line.filter(|&(at, _)| at >= indent) {
            if at > indent {
                return None;
            }
            let Some(rest) = item(line) else { break };
            let (spaces, value) = split_indent(rest);
            items.push(if value.is_empty() || value.starts_with('#') {
                self.advance()?;
                self.nested(indent + 1, depth)?
            } else if value.starts_with('\t') {
                return None;
            } else if item(value).is_some() || key(value).is_some() {
                self.line = Some((indent + 1 + spaces, value));
                self.block(depth + 1)?
            } else {
                self.value(value, indent, depth)?
            });
        }
        Some(Node::List(items))
    }

    fn map(&mut self, indent: usize, depth: usize) -> Option<Node> {
        let mut entries = Vec::new();
        let mut keys = HashSet::new();
        while let Some((at, line)) = self.line.filter(|&(at, _)| at >= indent) {
            if at > indent {
                return None;
            }
            let (key, value) = key(line)?;
            if !keys.insert(key.clone()) {
                return None;
            }
            let value = if value.is_empty() || value.starts_with('#') {
                self.advance()?;
                let is_list_beside_key = self.line.is_some_and(|(at, line)| at == indent && item(line).is_some());
                self.nested(if is_list_beside_key { indent } else { indent + 1 }, depth)?
            } else {
                self.value(value, indent, depth)?
            };
            entries.push((key, value));
        }
        Some(Node::Map(entries))
    }

    /// What stands below a key or a dash, from the indentation `least` on.
    fn nested(&mut self, least: usize, depth: usize) -> Option<Node> {
        match self.line {
            Some((at, _)) if at >= least => self.block(depth + 1),
            _ => Some(Node::None),
        }
    }

    /// The value that begins on the rest of the line, inside a map or list at `indent`.
    fn value(&mut self, written: &'a str, indent: usize, depth: usize) -> Option<Node> {
        let node = if let Some(inside) = written.strip_prefix('[') {
            let rest = inside.trim_start_matches(is_blank).strip_prefix(']')?;
            if !ends(rest) || depth == DEPTH {
                return None;
            }
            Node::List(Vec::new())
        } else if let Some(header) = written.strip_prefix(['|', '>']) {
            let rest = header.trim_start_matches(|c| matches!(c, '+' | '-' | '1'..='9'));
            let signs = &header[..header.len() - rest.len()];
            let digits = signs.chars().filter(char::is_ascii_digit).count();
            if !ends(rest) || digits > 1 || signs.len() - digits > 1 {
                return None;
            }
            while self.lines.next_if(|line| { let (at, rest) = split_indent(line); rest.is_empty() || at > indent }).is_some() {}
            Node::Block
        } else {
            let quote = written.chars().next().filter(|c| ['\'', '"'].contains(c));
            let (text, rest) = match quote {
                Some(quote) => self.quoted(quote, &written[1..], indent)?,
                None => self.plain(written, indent)?,
            };
            if !ends(rest) {
                return None;
            }
            if quote.is_none() && ["null", "~"].contains(&text.as_str()) { Node::None } else { Node::Text(text) }
        };
        self.advance()?;
        Some(node)
    }

    fn quoted(&mut self, quote: char, mut written: &'a str, indent: usize) -> Option<(String, &'a str)> {
        let mut text = String::new();
        loop {
            let is_joined = match quoted_line(quote, written, &mut text)? {
                Quoted::Closed(rest) => return Some((text, rest)),
                Quoted::GoesOn { is_joined } => is_joined,
            };
            let empty = self.pass_empty_lines();
            written = self.lines.next_if(|line| split_indent(line).0 > indent)?.trim_start_matches(is_blank);
            fold(&mut text, empty, is_joined);
        }
    }

    fn plain(&mut self, written: &'a str, indent: usize) -> Option<(String, &'a str)> {
        let (first, mut rest) = plain(written)?;
        let mut text = first.to_string();
        while is_empty(rest) {
            let empty = self.pass_empty_lines();
            let is_more = |line: &&str| split_indent(line).0 > indent && !line.trim_start_matches(is_blank).starts_with('#');
            let Some(line) = self.lines.next_if(is_more) else { break };
            let (more, after) = plain_line(line.trim_start_matches(is_blank));
            fold(&mut text, empty, false);
            text.push_str(more);
            rest = after;
        }
        Some((text, rest))
    }

    fn pass_empty_lines(&mut self) -> usize {
        std::iter::from_fn(|| self.lines.next_if(|line| is_empty(line))).count()
    }
}

/// What a line break inside a value becomes, with `empty` empty lines after it.
fn fold(text: &mut String, empty: usize, is_joined: bool) {
    if empty > 0 {
        text.extend(std::iter::repeat_n('\n', empty));
    } else if !is_joined {
        text.push(' ');
    }
}

fn is_empty(line: &str) -> bool {
    line.trim_start_matches(is_blank).is_empty()
}

fn split_indent(line: &str) -> (usize, &str) {
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len(), rest)
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Is this set apart from what stands before it, by a space or the end of the line?
fn starts_apart(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(is_blank)
}

/// Does nothing but a comment follow?
fn ends(rest: &str) -> bool {
    let after = rest.trim_start_matches(is_blank);
    after.is_empty() || after.starts_with('#') && after.len() < rest.len()
}

/// What follows the dash of a list.
fn item(line: &str) -> Option<&str> {
    line.strip_prefix('-').filter(|rest| starts_apart(rest))
}

/// The key a line begins with, and its value.
fn key(line: &str) -> Option<(String, &str)> {
    let (key, rest) = match line.chars().next()? {
        quote @ ('\'' | '"') => {
            let mut text = String::new();
            let Quoted::Closed(rest) = quoted_line(quote, &line[1..], &mut text)? else { return None };
            (text, rest)
        }
        _ => plain(line).map(|(text, rest)| (text.to_string(), rest))?,
    };
    let value = rest.trim_start_matches(is_blank).strip_prefix(':')?;
    starts_apart(value).then(|| (key, value.trim_start_matches(is_blank)))
}

/// A plain text on one line, and what follows it.
fn plain(written: &str) -> Option<(&str, &str)> {
    let is_sign = written.starts_with([',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '%', '@', '`']);
    if is_sign || written.strip_prefix(['-', '?', ':']).is_some_and(starts_apart) {
        return None;
    }
    Some(plain_line(written))
}

fn plain_line(written: &str) -> (&str, &str) {
    let mut is_after_blank = false;
    let end = written.char_indices().find(|&(i, c)| {
        let is_end = c == '#' && is_after_blank || c == ':' && starts_apart(&written[i + 1..]);
        is_after_blank = is_blank(c);
        is_end
    });
    let text = written[..end.map_or(written.len(), |(i, _)| i)].trim_end_matches(is_blank);
    (text, &written[text.len()..])
}

enum Quoted<'a> {
    /// The quote was closed, and this follows it.
    Closed(&'a str),
    /// `is_joined`: the line break stands for nothing.
    GoesOn { is_joined: bool },
}

/// Appends what one line of a quoted text says.
fn quoted_line<'a>(quote: char, written: &'a str, text: &mut String) -> Option<Quoted<'a>> {
    let mut chars = written.chars();
    // Blanks before a line break do not count, unless they are written as an escape.
    let mut end = text.len();
    while let Some(c) = chars.next() {
        if c == quote && !(quote == '\'' && chars.as_str().starts_with('\'')) {
            return Some(Quoted::Closed(chars.as_str()));
        }
        if c == quote {
            chars.next();
        }
        if quote == '"' && c == '\\' {
            let Some(sign) = chars.next() else { return Some(Quoted::GoesOn { is_joined: true }) };
            text.push(escaped(sign, &mut chars)?);
        } else {
            text.push(c);
            if is_blank(c) {
                continue;
            }
        }
        end = text.len();
    }
    text.truncate(end);
    Some(Quoted::GoesOn { is_joined: false })
}

fn escaped(sign: char, rest: &mut Chars) -> Option<char> {
    Some(match sign {
        '\\' | '"' | '/' | ' ' => sign,
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        'v' => '\u{b}',
        'f' => '\u{c}',
        'e' => '\u{1b}',
        // As numbers, because a test in `theme::font_file` takes a character written here for a text of the app.
        'N' => char::from(0x85),
        '_' => char::from(0xa0),
        'L' => char::from_u32(0x2028)?,
        'P' => char::from_u32(0x2029)?,
        'x' => by_number(rest, 2)?,
        'u' => by_number(rest, 4)?,
        'U' => by_number(rest, 8)?,
        _ => return None,
    })
}

fn by_number(chars: &mut Chars, digits: usize) -> Option<char> {
    let mut number = 0;
    for _ in 0..digits {
        number = number * 16 + chars.next()?.to_digit(16)?;
    }
    char::from_u32(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(of: &str) -> Node {
        Node::Text(of.into())
    }

    fn map<const N: usize>(entries: [(&str, Node); N]) -> Node {
        Node::Map(entries.map(|(key, value)| (key.into(), value)).into())
    }

    fn list<const N: usize>(items: [Node; N]) -> Node {
        Node::List(items.into())
    }

    /// What `text: <scalar>` reads as.
    fn scalar(written: &str) -> Option<Node> {
        match read(&format!("text: {written}\n"))? {
            Node::Map(entries) => entries.into_iter().next().map(|(_, value)| value),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_lyricsfile_becomes_a_tree() {
        let file = "version: '1.0'\nmetadata:\n  title: Paper Boats\n  duration_ms: 181000\n  instrumental: false\nlines:\n- text: Green lamps hum\n  start_ms: 12500\n  end_ms: 14900\n  words:\n  - text: 'Green '\n    start_ms: 12500\n  - text: 'lamps '\n    start_ms: 13010\n  - text: hum\n    start_ms: 13640\nplain: |\n  Green lamps hum\n";
        let word = |of, at| map([("text", text(of)), ("start_ms", text(at))]);
        let line = map([
            ("text", text("Green lamps hum")),
            ("start_ms", text("12500")),
            ("end_ms", text("14900")),
            ("words", list([word("Green ", "12500"), word("lamps ", "13010"), word("hum", "13640")])),
        ]);
        let metadata = map([("title", text("Paper Boats")), ("duration_ms", text("181000")), ("instrumental", text("false"))]);
        let tree = map([("version", text("1.0")), ("metadata", metadata), ("lines", list([line])), ("plain", Node::Block)]);
        assert_eq!(read(file).as_ref(), Some(&tree));
        assert_eq!(read(&format!("\u{feff}{file}")).as_ref(), Some(&tree));
        assert_eq!(read(&format!("\u{feff}---\n{file}")).as_ref(), Some(&tree));
        assert_eq!(read(&file.replace('\n', "\r\n")).as_ref(), Some(&tree));
        assert_eq!(read(&format!("---\n{file}")).as_ref(), Some(&tree));
    }

    #[test]
    fn a_scalar_is_the_text_that_stands_there() {
        for plain in ["No", "yes", "on", "true", "1.0", "0x1F", "012", "1e3", "2026-12-27", "12:30", "-1", "-a", "?a", ":a", "a#b", "it's", "a \"b\" c", "a, b [c] {d}", "a & b * c!", "nullx", "---", "Ä 愛 🎵"] {
            assert_eq!(scalar(plain), Some(text(plain)), "{plain}");
        }
        assert_eq!(scalar("  la la \t "), Some(text("la la")));
    }

    #[test]
    fn quoted_text_keeps_its_spaces_and_signs() {
        for (written, read) in [
            ("''", ""),
            ("' la '", " la "),
            ("'it''s'", "it's"),
            ("''''", "'"),
            (r"'a\n: # b'", r"a\n: # b"),
            ("'null'", "null"),
            ("'~'", "~"),
            (r#""""#, ""),
            (r#"" la: # 'b' ""#, " la: # 'b' "),
            (r#""\\ \" \/ \n \t \r \0""#, "\\ \" / \n \t \r \0"),
            (r#""\x41\xe4\u00e4\u611B""#, "Aää愛"),
            (r#""\a\b\e\f\v\ \N\_\L\P\U0001F3B5""#, "\u{7}\u{8}\u{1b}\u{c}\u{b} \u{85}\u{a0}\u{2028}\u{2029}🎵"),
            (r#""null""#, "null"),
        ] {
            assert_eq!(scalar(written), Some(text(read)), "{written}");
        }
    }

    #[test]
    fn nothing_is_not_a_text() {
        for written in ["", "null", "~", "null # why", "# why"] {
            assert_eq!(scalar(written), Some(Node::None), "{written}");
        }
        assert_eq!(read("-\n- null\n-   # why\n- a"), Some(list([Node::None, Node::None, Node::None, text("a")])));
    }

    #[test]
    fn comments_and_empty_lines_are_passed_over() {
        let file = "# one\n\na: 1 # two\n   # three\nb:   # four\n\n  - 'x # y'   # five\n# six\n  - z#\n   \n";
        assert_eq!(read(file), Some(map([("a", text("1")), ("b", list([text("x # y"), text("z#")]))])));
    }

    #[test]
    fn indentation_nests() {
        let same = Some(map([("a", list([text("1"), text("2")])), ("b", text("3"))]));
        assert_eq!(read("a:\n- 1\n- 2\nb: 3"), same);
        assert_eq!(read("a:\n    - 1\n    -   2\nb: 3"), same);
        assert_eq!(read("-   a: 1\n    b:\n     c: 2\n- - 3\n  - 4\n-\n  d: 5"), Some(list([map([("a", text("1")), ("b", map([("c", text("2"))]))]), list([text("3"), text("4")]), map([("d", text("5"))])])));
        assert_eq!(read("- a:\n- b"), Some(list([map([("a", Node::None)]), text("b")])));
        assert_eq!(read("'a b' : 1\n\"c\": 2"), Some(map([("a b", text("1")), ("c", text("2"))])));
    }

    #[test]
    fn a_block_of_text_is_passed_over() {
        for head in ["|", ">", "|-", ">+", "|2", "|2-", ">-2", "| # why"] {
            let file = format!("a: {head}\n  one: [\n\n  \t{{\n    two\n  # three\n  ---\nb: 1");
            assert_eq!(read(&file), Some(map([("a", Node::Block), ("b", text("1"))])), "{head}");
        }
        assert_eq!(read("- a: |\n    one\n  b: 1\n- >\n one\n- 2"), Some(list([map([("a", Node::Block), ("b", text("1"))]), Node::Block, text("2")])));
        assert_eq!(read("a: |"), Some(map([("a", Node::Block)])));
    }

    #[test]
    fn a_value_goes_on_over_deeper_lines() {
        for (written, read) in [
            ("a\n b", "a b"),
            ("a \t\n   \tb  \n  c # why", "a b c"),
            ("a\n\n  \n b\n\n c", "a\n\nb\nc"),
            ("a\n - b\n 'c'\n [d]\n e#", "a - b 'c' [d] e#"),
            ("null\n a", "null a"),
            ("a\n\n# why", "a"),
            ("a\n  # why", "a"),
            ("a\n\t", "a"),
            ("'a \t\n   \tb'", "a b"),
            ("'a\n # b: c\n\n  it''s'  # why", "a # b: c\nit's"),
            ("' a\n b '", " a b "),
            ("'\n a\n '", " a "),
            ("\"a \n   b: c\n\n\n  # d\"", "a b: c\n\n# d"),
            ("\"a \\\n   b\\\n c\"", "a bc"),
            ("\"a\\\n\n b\"", "a\nb"),
            ("\"a\\ \n \\  b\\t \n c\"", "a    b\t c"),
        ] {
            assert_eq!(scalar(written), Some(text(read)), "{written:?}");
            assert_eq!(scalar(&written.replace('\n', "\r\n")), Some(text(read)), "{written:?}");
        }
        let nested = map([("a", list([text("1 2"), map([("b", text("3 4")), ("c", text("5 6"))])])), ("d", text("7"))]);
        assert_eq!(read("a:\n- 1\n 2\n- b: '3\n   4'\n  c: 5\n   6\nd: 7"), Some(nested));
    }

    #[test]
    fn two_brackets_are_an_empty_list() {
        for written in ["[]", "[  ]", "[\t]  # why"] {
            assert_eq!(scalar(written), Some(list([])), "{written}");
        }
        assert_eq!(read("- []\n- a: []\n  b: 1"), Some(list([list([]), map([("a", list([])), ("b", text("1"))])])));
        assert!(read(&("- ".repeat(7) + "[]")).is_some() && read(&("- ".repeat(8) + "[]")).is_none());
    }

    #[test]
    fn what_is_not_known_makes_the_file_unreadable() {
        for written in [
            "[", "[a]", "[[]]", "[,]", "[] a", "[]# a", "[]: a", "[\n ]", "[]\n a", "{}","{a: 1}", "&a b", "*a", "!a b", "!!str a", "%a", "@a", "`a", ",a", "]", "}", "- a", "-", "? a", "?", ": a", ":",
            "a: b", "a:", "'a': b", "'a' b", "'a'# b", "'a", "'a''", "\"a", "\"a\\\"", "\"a\" b", "|x", "|0", "|22", "|--", "| a", "|# a",
            r#""\q""#, r#""\x4""#, r#""\x+4""#, r#""\u004""#, r#""\ud83d""#, r#""\U0001F3B""#, r#""\U00110000""#, r#""\xä""#, r#""\"#,
            "a\n b: c", "a\n b:", "a\n : b", "a # why\n b", "a\n # why\n b", "a\nb", "a\n\n  b\nc", "'a\nb'", "\"a\nb\"", "\"a\n---\n b\"", "'a\n\tb'", "'a\n b", "\"a\\\n", "\"a\n b\" c", "'a'\n b", "'a\n b': c",
        ] {
            assert_eq!(scalar(written), None, "{written}");
        }
        for file in [
            "", "\n", "# a", "a", "'a'", "|\n a", "a: 1\nb", "a: 1\na: 2", "a: 1\n'a': 2", "a: 1\n- b", "- a\nb: 1", "- a\n b: 1", "a: 1\n b: 2", "a:\n  b: 1\n c: 2", " a: 1\nb: 2",
            "a:\n  b", "'a\n b': 1", "a\n b: 1", "- - a\n  b", "- - a\n  b: 1", "- a: 1\n  b", "a: |\n  b\n c\nd", "\ta: 1", "a:\n\tb: 1", "a:\n  \tb: 1", "-\ta: 1", "- \ta: 1", "a: 1\rb: 2", "a: 1\r",
            "a: 1\n---\nb: 2", "a: 1\n---", "--- a: 1", "---\n---\na: 1", "a: 1\n...", "a: 1\n... b: 2", "%YAML 1.2\n---\na: 1", "[a]: 1", "? a\n: 1", "<<: *a", "&a b: 1", "a:b", "a:\n- b: 1\n - 2",
        ] {
            assert_eq!(read(file), None, "{file:?}");
        }
    }

    #[test]
    fn eight_levels_and_no_more() {
        let lists = |levels: usize| "- ".repeat(levels) + "a";
        let maps = |levels: usize| (0..levels).map(|level| format!("{}a:\n", " ".repeat(level))).collect::<String>();
        assert!(read(&lists(8)).is_some() && read(&maps(8)).is_some());
        assert!(read(&lists(9)).is_none() && read(&maps(9)).is_none());
    }
}
