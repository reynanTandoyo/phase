//! A small JSONC reader for `tsconfig.json` and friends (T-183).
//!
//! JSONC is JSON plus `//` and `/* */` comments and trailing commas, which is
//! what TypeScript accepts in its config files. [`strip`] turns JSONC into
//! plain JSON (comments become spaces, trailing commas are dropped, string
//! contents are kept exactly) and [`parse`] reads the result with
//! `serde_json`. A leading byte order mark is ignored.

use serde_json::Value;

/// Parses JSONC text into a JSON value. The error is a short description of
/// what `serde_json` refused after comments and trailing commas were removed.
pub fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(&strip(text)).map_err(|error| error.to_string())
}

/// Turns JSONC into JSON: comments become spaces (line breaks are kept, so
/// error positions still point at the right line) and a comma followed only
/// by whitespace or comments before `}` or `]` is dropped.
pub fn strip(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let without_comments = strip_comments(text);
    strip_trailing_commas(&without_comments)
}

fn strip_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '"' => {
                let end = string_end(&chars, i);
                out.extend(&chars[i..end]);
                i = end;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
                    out.push(' ');
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                out.push_str("  ");
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    out.push(if chars[i] == '\n' || chars[i] == '\r' {
                        chars[i]
                    } else {
                        ' '
                    });
                    i += 1;
                }
                if i < chars.len() {
                    out.push_str("  ");
                    i += 2;
                }
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// Drops commas that only whitespace separates from a closing bracket.
/// Expects text without comments.
fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            let end = string_end(&chars, i);
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }
        if ch == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                out.push(' ');
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// The index just after the JSON string that starts at `start` (a `"`), or
/// the end of the text when the string is not closed.
fn string_end(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}
