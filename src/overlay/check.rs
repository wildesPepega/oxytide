//! Looks for the one kind of fault that breaks all of a CSS file after it: something that is never closed.

use crate::theme::reader::Problem;

struct Text<'a> {
    bytes: &'a [u8],
    at: usize,
    line: usize,
}

impl Text<'_> {
    /// The next byte. All line ends are `\n`.
    fn next(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        if byte == b'\r' && self.peek() == Some(b'\n') {
            self.at += 1;
        }
        self.line += usize::from(matches!(byte, b'\r' | b'\n'));
        Some(if matches!(byte, b'\r' | b'\x0c') { b'\n' } else { byte })
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Whether the bracket just read begins an address without quotes, in which nothing but its end counts.
    fn is_in_bare_url(&self) -> bool {
        let (before, after) = self.bytes.split_at(self.at);
        let is_of_a_name = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | 0x80..);
        let name = before[..before.len() - 1].rsplit(|byte| !is_of_a_name(byte)).next();
        name.is_some_and(|name| name.eq_ignore_ascii_case(b"url")) && !matches!(after.trim_ascii_start().first(), Some(b'"' | b'\''))
    }

    /// Goes on behind `end`, over all that is escaped. False if the text ends before, or the line with `in_line`.
    fn skip_to(&mut self, end: u8, in_line: bool) -> bool {
        while let Some(byte) = self.next() {
            match byte {
                b'\\' => drop(self.next()),
                b'\n' if in_line => return false,
                byte if byte == end => return true,
                _ => {}
            }
        }
        false
    }
}

/// The rules are those of <https://www.w3.org/TR/css-syntax-3/>.
pub fn check(css: &str) -> Result<(), Problem> {
    let mut text = Text { bytes: css.as_bytes(), at: 0, line: 1 };
    let mut open = Vec::new();
    let unclosed = |line, what: &str| Err(Problem { line, text: format!("{what} is never closed") });
    while let Some(byte) = text.next() {
        let line = text.line;
        match byte {
            b'\\' => drop(text.next()),
            b'"' | b'\'' if !text.skip_to(byte, true) => return unclosed(line, "this string"),
            b'/' if text.peek() == Some(b'*') => {
                let start = text.at + 1;
                let Some(length) = text.bytes[start..].windows(2).position(|end| end == b"*/") else { return unclosed(line, "this comment") };
                while text.at < start + length + 2 {
                    text.next();
                }
            }
            b'(' if text.is_in_bare_url() => {
                if !text.skip_to(b')', false) {
                    return unclosed(line, "this \"(\"");
                }
            }
            b'{' | b'[' | b'(' => open.push((byte, line)),
            // One that closes nothing changes nothing either.
            b'}' | b']' | b')' if matches!((open.last(), byte), (Some((b'{', _)), b'}') | (Some((b'[', _)), b']') | (Some((b'(', _)), b')')) => drop(open.pop()),
            _ => {}
        }
    }
    // The outer ones may only be open because this one swallows what would close them.
    open.last().map_or(Ok(()), |(bracket, line)| unclosed(*line, &format!("this \"{}\"", char::from(*bracket))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_never_closed_is_found_with_its_line() {
        for css in [
            "",
            "\u{feff}",
            ".a { color: red; }\n.b { color: blue; }\n",
            ".card {\r\n  color: red;\r\n}\r\n",
            ".a { .b { color: red; } &:hover { color: blue; } }",
            "@media (min-width: 10px) { .a[title=\"x\"] { width: calc((1px + 2px) * 3); } }",
            ".a::before { content: \"}\"; } .b::before { content: '{ ( ['; }",
            "/* } { ( [ \" ' */ .a { } /**/ /***/ /* // */",
            ".a::before { content: \"\\\"\"; } .b::before { content: '\\''; }",
            ".a::before { content: \"one \\\n two\"; } .b::before { content: 'one \\\r\n two'; }",
            ".a::before { content: \"it's\"; } .b::before { content: '\"'; }",
            ".a { background: url(a'b); }",
            ".a { background: URL( a\"b{[( ); }",
            ".a { background: url(a\\)b'c); }",
            ".a { background: url(//example/a.png) } .b { background: url(data:image/png;base64,/*AA==) }",
            ".a { background: url( \"a)b.png\" ); }",
            ".\\{a { } .b\\\"c { } .ä\\ö { }",
            ".a { } } .b { ) ] } .c { }",
            "{ ( } ] ) }",
        ] {
            assert_eq!(check(css), Ok(()), "{css:?}");
        }
        for (css, line, what) in [
            (".a {", 1, "\"{\""),
            (".a { }\n\n.b {\n  color: red;\n.c { }\n", 3, "\"{\""),
            (".a { }\r\n\r\n.b {\r\n  color: red;\r\n", 3, "\"{\""),
            (".a { }\r\r.b {", 3, "\"{\""),
            (".a {\n  width: calc(1px + (2px);\n}\n.b { }\n", 2, "\"(\""),
            (".a {\n}\n.b[title {\n  color: red;\n}\n", 3, "\"[\""),
            (".a {\n  background: url(a.png;\n}\n", 2, "\"(\""),
            (".a { background: my-url(it's); }", 1, "this string"),
            (".a { }\n/* one\n two\n * /\n.b { }", 2, "this comment"),
            ("/*/", 1, "this comment"),
            (".a {\n  content: \"one;\n}\n.b::before { content: \"\"; }", 2, "this string"),
            (".a {\n  content: 'one;\r\n}\r\n.b::before { content: ''; }", 2, "this string"),
            ("\n\n'", 3, "this string"),
            ("\n'one \\\n two", 2, "this string"),
            ("\n'one \\\n two\n'", 2, "this string"),
            ("'\\", 1, "this string"),
            (".a { content: 'x\\\\\n'; }", 1, "this string"),
            (".a::before { content: \"\\\"; }", 1, "this string"),
            ("/* \n\n */ .a::before { content: 'one \\\n two'; }\n.b {", 5, "\"{\""),
            ("\\\n{", 2, "\"{\""),
        ] {
            let text = if what.starts_with('"') { format!("this {what} is never closed") } else { format!("{what} is never closed") };
            assert_eq!(check(css), Err(Problem { line, text }), "{css:?}");
        }
        assert_eq!(check("\n.a {").unwrap_err().to_string(), "line 2: this \"{\" is never closed");
    }

    #[test]
    fn a_large_file_is_checked_quickly() {
        for piece in ["{", "/*", "'", "url(", "\\", "(]", "ä"] {
            let _ = check(&piece.repeat(256 * 1024 / piece.len()));
        }
    }
}
