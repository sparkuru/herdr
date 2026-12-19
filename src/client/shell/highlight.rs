//! Bounded lexical highlighting for read-only previews. Offsets always refer
//! to the source, before the reader expands tabs or wraps graphemes.
use ratatui::style::Color;
use std::{ops::Range, path::Path};

const MAX_BYTES: usize = 512 * 1024;
const MAX_SPANS: usize = 32 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Language {
    Rust,
    C,
    Script,
    Go,
    Python,
    Shell,
    Json,
    Config,
}

impl Language {
    fn detect(path: &str) -> Option<Self> {
        Some(
            match Path::new(path)
                .extension()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str()
            {
                "rs" => Self::Rust,
                "c" | "h" | "cc" | "cpp" | "hpp" | "java" | "cs" => Self::C,
                "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => Self::Script,
                "go" => Self::Go,
                "py" | "pyi" => Self::Python,
                "sh" | "bash" | "zsh" => Self::Shell,
                "json" | "jsonl" => Self::Json,
                "toml" | "yaml" | "yml" => Self::Config,
                _ => return None,
            },
        )
    }

    fn keyword(self, word: &str) -> bool {
        match self {
            Self::Rust => matches!(
                word,
                "as" | "async"
                    | "await"
                    | "break"
                    | "const"
                    | "continue"
                    | "crate"
                    | "dyn"
                    | "else"
                    | "enum"
                    | "extern"
                    | "false"
                    | "fn"
                    | "for"
                    | "if"
                    | "impl"
                    | "in"
                    | "let"
                    | "loop"
                    | "match"
                    | "mod"
                    | "move"
                    | "mut"
                    | "pub"
                    | "ref"
                    | "return"
                    | "self"
                    | "Self"
                    | "static"
                    | "struct"
                    | "super"
                    | "trait"
                    | "true"
                    | "type"
                    | "unsafe"
                    | "use"
                    | "where"
                    | "while"
            ),
            Self::C => matches!(
                word,
                "abstract"
                    | "auto"
                    | "bool"
                    | "break"
                    | "case"
                    | "catch"
                    | "char"
                    | "class"
                    | "const"
                    | "continue"
                    | "default"
                    | "do"
                    | "double"
                    | "else"
                    | "enum"
                    | "extends"
                    | "false"
                    | "final"
                    | "float"
                    | "for"
                    | "if"
                    | "implements"
                    | "import"
                    | "int"
                    | "interface"
                    | "long"
                    | "namespace"
                    | "new"
                    | "null"
                    | "nullptr"
                    | "package"
                    | "private"
                    | "protected"
                    | "public"
                    | "return"
                    | "short"
                    | "signed"
                    | "sizeof"
                    | "static"
                    | "struct"
                    | "switch"
                    | "template"
                    | "this"
                    | "throw"
                    | "true"
                    | "try"
                    | "typedef"
                    | "union"
                    | "unsigned"
                    | "using"
                    | "virtual"
                    | "void"
                    | "while"
            ),
            Self::Script => matches!(
                word,
                "as" | "async"
                    | "await"
                    | "break"
                    | "case"
                    | "catch"
                    | "class"
                    | "const"
                    | "continue"
                    | "default"
                    | "delete"
                    | "do"
                    | "else"
                    | "enum"
                    | "export"
                    | "extends"
                    | "false"
                    | "finally"
                    | "for"
                    | "from"
                    | "function"
                    | "if"
                    | "implements"
                    | "import"
                    | "in"
                    | "instanceof"
                    | "interface"
                    | "let"
                    | "new"
                    | "null"
                    | "of"
                    | "private"
                    | "public"
                    | "return"
                    | "static"
                    | "switch"
                    | "this"
                    | "throw"
                    | "true"
                    | "try"
                    | "type"
                    | "typeof"
                    | "undefined"
                    | "var"
                    | "void"
                    | "while"
                    | "yield"
            ),
            Self::Go => matches!(
                word,
                "break"
                    | "case"
                    | "chan"
                    | "const"
                    | "continue"
                    | "default"
                    | "defer"
                    | "else"
                    | "fallthrough"
                    | "false"
                    | "for"
                    | "func"
                    | "go"
                    | "goto"
                    | "if"
                    | "import"
                    | "interface"
                    | "map"
                    | "nil"
                    | "package"
                    | "range"
                    | "return"
                    | "select"
                    | "struct"
                    | "switch"
                    | "true"
                    | "type"
                    | "var"
            ),
            Self::Python => matches!(
                word,
                "False"
                    | "None"
                    | "True"
                    | "and"
                    | "as"
                    | "assert"
                    | "async"
                    | "await"
                    | "break"
                    | "class"
                    | "continue"
                    | "def"
                    | "del"
                    | "elif"
                    | "else"
                    | "except"
                    | "finally"
                    | "for"
                    | "from"
                    | "global"
                    | "if"
                    | "import"
                    | "in"
                    | "is"
                    | "lambda"
                    | "nonlocal"
                    | "not"
                    | "or"
                    | "pass"
                    | "raise"
                    | "return"
                    | "try"
                    | "while"
                    | "with"
                    | "yield"
            ),
            Self::Shell => matches!(
                word,
                "case"
                    | "do"
                    | "done"
                    | "elif"
                    | "else"
                    | "esac"
                    | "export"
                    | "fi"
                    | "for"
                    | "function"
                    | "if"
                    | "in"
                    | "local"
                    | "return"
                    | "then"
                    | "until"
                    | "while"
            ),
            Self::Config | Self::Json => matches!(word, "true" | "false" | "null"),
        }
    }
}

pub(super) fn highlight(path: &str, text: &str) -> Vec<(Range<usize>, Color)> {
    let Some(lang) = Language::detect(path) else {
        return Vec::new();
    };
    if text.len() > MAX_BYTES {
        return Vec::new();
    }
    let slash = matches!(
        lang,
        Language::C | Language::Rust | Language::Script | Language::Go
    );
    let hash = matches!(lang, Language::Python | Language::Shell | Language::Config);
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let rest = &bytes[i..];
        let c = rest[0];
        i += 1;
        let color = if (slash && rest.starts_with(b"//")) || (hash && c == b'#') {
            i += bytes[i..].iter().take_while(|&&b| b != b'\n').count();
            Color::DarkGray
        } else if slash && rest.starts_with(b"/*") {
            i += 1;
            let mut depth = 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else if lang == Language::Rust && bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Color::DarkGray
        } else if c == b'"'
            || (c == b'\'' && lang != Language::Json)
            || (c == b'`' && matches!(lang, Language::Go | Language::Script | Language::Shell))
        {
            // A Rust lifetime or label has no closing quote after its identifier.
            if lang == Language::Rust && c == b'\'' {
                let mut chars = text[i..].chars();
                if chars
                    .next()
                    .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
                    && chars.next() != Some('\'')
                {
                    continue;
                }
            }
            let triple =
                matches!(lang, Language::Python | Language::Config) && rest.starts_with(&[c; 3]);
            let delimiter = &rest[..if triple { 3 } else { 1 }];
            i = start + delimiter.len();
            while i < bytes.len() {
                if bytes[i..].starts_with(delimiter) {
                    i += delimiter.len();
                    break;
                }
                if bytes[i] == b'\n'
                    && !triple
                    && c != b'`'
                    && !matches!(lang, Language::Rust | Language::Shell)
                {
                    break;
                }
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                i += 1;
            }
            Color::Green
        } else if c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii() {
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || !bytes[i].is_ascii())
            {
                i += 1;
            }
            if c.is_ascii_digit() {
                Color::Yellow
            } else if lang.keyword(&text[start..i]) {
                Color::Magenta
            } else {
                continue;
            }
        } else {
            continue;
        };
        if spans.len() == MAX_SPANS {
            return Vec::new();
        }
        spans.push((start..i, color));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens<'a>(path: &str, text: &'a str) -> Vec<(&'a str, Color)> {
        highlight(path, text)
            .into_iter()
            .map(|(r, c)| (&text[r], c))
            .collect()
    }

    #[test]
    fn multiline_tokens_keep_source_offsets_and_resume_after_delimiters() {
        let text = "fn 名<'a>() { /* 外\n /* 内 */ */ let café = \"// 文\"; }";
        assert_eq!(
            tokens("src/lib.rs", text),
            [
                ("fn", Color::Magenta),
                ("/* 外\n /* 内 */ */", Color::DarkGray),
                ("let", Color::Magenta),
                ("\"// 文\"", Color::Green),
            ]
        );
        assert_eq!(
            tokens("x.py", "'''x\n# y''' # z\npass"),
            [
                ("'''x\n# y'''", Color::Green),
                ("# z", Color::DarkGray),
                ("pass", Color::Magenta),
            ]
        );
    }

    #[test]
    fn unknown_or_excessive_input_stays_plain() {
        assert!(highlight("notes.txt", "let x = 1").is_empty());
        assert!(highlight("x.ts", &"let ".repeat(MAX_BYTES / 4 + 1)).is_empty());
        assert!(highlight("x.py", &"1 ".repeat(MAX_SPANS + 1)).is_empty());
    }
}
