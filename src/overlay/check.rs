//! Looks for the faults that cost more than their line: something that is never closed, which breaks all of a CSS
//! file after it, and an `@import` of another address, with which the page gets no theme at all.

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

    /// Whether this word stands right after the byte just read, in any case of letters.
    fn is_followed_by(&self, word: &[u8]) -> bool {
        let is_of_a_name = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'\\' | 0x80..);
        after_word(&self.bytes[self.at..], word).is_some_and(|rest| !rest.first().is_some_and(is_of_a_name))
    }

    /// Whether the `@` just read begins an import of an address outside of the page's own server. The page's
    /// policy blocks that, and a browser then drops the whole theme.
    fn is_outside_import(&self) -> bool {
        if !self.is_followed_by(b"import") {
            return false;
        }
        let mut rest = self.bytes[self.at + b"import".len()..].trim_ascii_start();
        while let Some(comment) = rest.strip_prefix(b"/*") {
            let end = comment.windows(2).position(|end| end == b"*/");
            rest = end.map_or_default(|end| comment[end + 2..].trim_ascii_start());
        }
        let rest = after_word(rest, b"url(").map_or(rest, <[u8]>::trim_ascii_start);
        let address = rest.strip_prefix(b"\"").or_else(|| rest.strip_prefix(b"'")).unwrap_or(rest).trim_ascii_start();
        let scheme = address.iter().take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')).count();
        let has_scheme = address.first().is_some_and(u8::is_ascii_alphabetic) && address.get(scheme) == Some(&b':');
        has_scheme || address.starts_with(b"//")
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

/// What follows `word`, in any case of letters.
fn after_word<'a>(text: &'a [u8], word: &[u8]) -> Option<&'a [u8]> {
    let (start, rest) = text.split_at_checked(word.len())?;
    start.eq_ignore_ascii_case(word).then_some(rest)
}

/// The rules are those of <https://www.w3.org/TR/css-syntax-3/>.
pub fn check(css: &str) -> Result<(), Problem> {
    let bytes = css.as_bytes();
    let byte_order_mark = b"\xef\xbb\xbf";
    let mut text = Text { bytes: bytes.strip_prefix(byte_order_mark).unwrap_or(bytes), at: 0, line: 1 };
    // A browser ignores an `@import` that a rule has come before.
    let (mut may_import, mut in_statement) = (true, false);
    let mut open = Vec::new();
    let unclosed = |line, what: &str| Err(Problem { line, text: format!("{what} is never closed") });
    while let Some(byte) = text.next() {
        let line = text.line;
        let is_comment = byte == b'/' && text.peek() == Some(b'*');
        if may_import && open.is_empty() && !is_comment && !byte.is_ascii_whitespace() {
            if in_statement {
                (may_import, in_statement) = (byte != b'{', byte != b';');
            } else if byte == b'@' {
                if text.is_outside_import() {
                    return Err(Problem { line, text: "a theme cannot @import from another address".into() });
                }
                in_statement = [b"charset".as_slice(), b"import", b"layer"].iter().any(|word| text.is_followed_by(word));
                may_import = in_statement;
            } else {
                may_import = false;
            }
        }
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
    fn an_import_of_another_address_is_found_with_its_line() {
        for (css, line) in [
            ("@import \"https://fonts.example/css\";", 1),
            ("@import url(\"https://fonts.example/css?family=X\");", 1),
            ("@import url(https://fonts.example/css);", 1),
            ("@IMPORT URL( 'HTTP://fonts.example' );", 1),
            ("@import \"//fonts.example/css\";", 1),
            ("@import url(//fonts.example/css);", 1),
            ("@import\"https://x\";", 1),
            ("@import/* a */ /* b */\"https://x\";", 1),
            ("@import \" \thttps://x\";", 1),
            ("@import url(data:text/css,);", 1),
            ("/* a */\r\n\r\n@import\n\nurl( \n \"ftp://x\");", 3),
            ("\u{feff}@import \"https://x\";", 1),
            ("@charset \"utf-8\";\n@layer a, b;\n@import url(\"a;b.css\");\n@import \"c.css\" layer(x) supports(display: grid) screen;\n@import \"https://x\";", 5),
            ("/* @import \"a.css\"; */\n@import \"a.css\";\n@import \"https://x\";", 3),
        ] {
            let text = "a theme cannot @import from another address".to_owned();
            assert_eq!(check(css), Err(Problem { line, text }), "{css:?}");
        }
        for css in [
            "@import \"part.css\";",
            "@import url(\"part.css\"); @import url(part.css); @import './part.css' screen; @import url(\"/page/base.css\");",
            "@import \"https.css\"; @import \"a/https://x\";",
            "@import part.css; @import; @import url(); @import",
            "/* @import \"https://x\"; */",
            ".a::before { content: \"@import 'https://x'\"; }",
            ".a { background: url(https://x/a.png); } @font-face { src: url(\"//x/f.woff2\"); }",
            "@imports \"https://x\"; @import-x \"https://x\"; .\\@import{}",
            // a browser ignores it in these places
            ".a { } @import \"https://x\";",
            "@font-face { } @import \"https://x\";",
            "@media print { @import \"https://x\"; }",
            "@layer a { } @import \"https://x\";",
            "@namespace url(x); @import \"https://x\";",
            "; @import \"https://x\";",
            ".a { @import \"https://x\"; }",
        ] {
            assert_eq!(check(css), Ok(()), "{css:?}");
        }
    }

    #[test]
    fn a_large_file_is_checked_quickly() {
        for piece in ["{", "/*", "'", "url(", "\\", "(]", "ä", "@import ", "@import/**/"] {
            let _ = check(&piece.repeat(256 * 1024 / piece.len()));
        }
    }
}
