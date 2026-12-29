//! Where commands start in a shell command line (T-054, DEC-009).
//!
//! The phase rules match test and build patterns only where a command starts,
//! so `cargo test` inside a quoted argument of another program (a commit
//! message, a `todo add --verify` value, a `grep` pattern) is not a test run.
//! [`command_starts`] splits a command line the way a POSIX shell, `cmd` or
//! PowerShell would and returns the text of every command start.
//!
//! The split is a guardrail, not a shell implementation. It errs towards more
//! command starts: an extra start can only make the guard stricter. When the
//! text cannot be split reliably (unbalanced quotes or parentheses, an
//! unterminated here-document, nesting deeper than [`MAX_DEPTH`]) it returns
//! `None` and the caller judges the whole command text instead.
//!
//! The text is read in one of two [`Dialect`]s (DEC-029): POSIX quoting, where
//! a backtick pair is a command substitution, or PowerShell quoting, where a
//! backtick escapes the next character. [`command_starts_in`] takes the
//! dialect; [`command_starts`] reads POSIX.

/// The quoting rules a command line is read with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// A POSIX shell (`bash`, `sh`, ...), also used for `cmd` scripts.
    Posix,
    /// PowerShell (`pwsh`, `powershell`).
    PowerShell,
}

/// How deep shell scripts and command substitutions may nest before the text
/// counts as one that cannot be split.
const MAX_DEPTH: usize = 8;

/// Words that come before a command without being one: shell keywords.
const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "do", "while", "until", "!"];

/// The text of every place where a command starts in `command`, from the
/// command word to the end of its segment, without duplicates.
///
/// Segments end at unquoted `;`, `&`, `|`, `&&`, `||`, line breaks, `(`, `)`,
/// `{` and `}`. Leading `NAME=value` assignments, redirections, shell keywords
/// and the wrappers `sudo`, `doas`, `time`, `env`, `nohup`, `command`,
/// `builtin`, `exec`, `nice`, `timeout`, `xargs`, `call`, `start`, `tkr` and
/// `rtk` are skipped. After the options of `tkr` its subcommand `audit` is
/// skipped too, and after the options of `rtk` one of `err`, `test`, `summary`
/// or `proxy`, when it comes next; the options behind it are skipped as well.
/// A quoted or path-qualified command word is given unquoted, and a
/// second time by its file name without `.exe`, `.cmd`, `.bat` or `.com` when
/// that differs (`C:\bin\cargo.exe test` also gives `cargo test`). Runner
/// prefixes give a start for the whole command and one for the program they
/// run: `npx`, `pnpx`, `bunx`, `uv run`, `poetry run`, `pdm run`,
/// `pipenv run`, `hatch run`, `rye run` and `python -m`.
///
/// The script argument of `bash`, `sh`, `zsh`, `dash`, `ksh` (`-c`), `cmd`
/// (`/c`, `/k`) and `pwsh` or `powershell` (`-Command` or a positional
/// command) is split as well. `$(...)` and backtick substitutions are split
/// when they are unquoted or inside double quotes, never inside single quotes.
/// The bodies of here-documents are skipped, except for the substitutions in
/// the body of one with an unquoted delimiter.
///
/// Returns `None` when quotes, parentheses, substitutions or here-documents are
/// unbalanced, when the nesting is too deep, or for `pwsh -EncodedCommand`,
/// whose script cannot be read: the caller then judges the whole text.
///
/// This is [`command_starts_in`] with [`Dialect::Posix`].
#[must_use]
pub fn command_starts(command: &str) -> Option<Vec<String>> {
    command_starts_in(command, Dialect::Posix)
}

/// The command starts of `command` read in `dialect` (DEC-029).
///
/// [`Dialect::Posix`] reads the text as [`command_starts`] describes. The
/// scripts of `bash -c`, `sh -c` and `cmd /c` are always read as POSIX, the
/// scripts of `pwsh -Command` and `powershell` always as PowerShell.
///
/// [`Dialect::PowerShell`] differs in its quoting:
///
/// * A backtick escapes the next character, outside quotes and inside double
///   quotes, and never starts a substitution; a backtick before a line break
///   continues the line. A backslash is an ordinary character.
/// * Single-quoted text is literal, and `''` inside it is one quote.
/// * In double-quoted text `""` and a backtick-quote are a quote, and `$(...)`
///   is split like a substitution. Unquoted `$(...)` is split too.
/// * The here-strings `@'` ... `'@` (literal, ending at a line that starts with
///   `'@`) and `@"` ... `"@` (only `$(...)` inside is split) are never command
///   starts.
/// * `#` at a word start begins a line comment and `<#` ... `#>` is a block
///   comment. There are no `<<` here-documents.
/// * `&` at a word start is the call operator: the next word is the program,
///   so `& "C:\tools\cargo.exe" test` gives `cargo test`.
///
/// The separators are the same in both dialects.
#[must_use]
pub fn command_starts_in(command: &str, dialect: Dialect) -> Option<Vec<String>> {
    let mut starts = Vec::new();
    collect(command, dialect, 0, &mut starts)?;
    Some(starts)
}

/// Adds the command starts of `text`, read in `dialect`, to `starts`.
fn collect(text: &str, dialect: Dialect, depth: usize, starts: &mut Vec<String>) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    Parser::new(text, dialect, depth, starts).parse_list(false)
}

/// Adds the command starts of the substitutions in `text`, read as the body of
/// a POSIX here-document with an unquoted delimiter or of a PowerShell `@"`
/// here-string.
fn collect_expansions(
    text: &str,
    dialect: Dialect,
    depth: usize,
    starts: &mut Vec<String>,
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut sink = String::new();
    Parser::new(text, dialect, depth, starts).lex_double(&mut sink, false)
}

/// One word of a segment: where it lies in the source and its unquoted value.
#[derive(Debug)]
struct Word {
    start: usize,
    end: usize,
    value: String,
    quoted: bool,
    /// A PowerShell here-string: a value, never a command.
    here_string: bool,
}

/// A here-document whose body starts after the next line break.
struct Heredoc {
    delimiter: String,
    expand: bool,
}

/// What a shell is asked to run.
enum Script {
    /// No script: an interactive shell or a script file.
    Absent,
    /// A script text that is split in turn, read in its dialect.
    Text(String, Dialect),
    /// A script that cannot be read, such as `pwsh -EncodedCommand`.
    Opaque,
}

struct Parser<'s, 'o> {
    src: &'s str,
    chars: Vec<(usize, char)>,
    pos: usize,
    dialect: Dialect,
    depth: usize,
    nesting: usize,
    heredocs: Vec<Heredoc>,
    starts: &'o mut Vec<String>,
}

impl<'s, 'o> Parser<'s, 'o> {
    fn new(src: &'s str, dialect: Dialect, depth: usize, starts: &'o mut Vec<String>) -> Self {
        Self {
            src,
            chars: src.char_indices().collect(),
            pos: 0,
            dialect,
            depth,
            nesting: 0,
            heredocs: Vec::new(),
            starts,
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).map(|&(_, c)| c)
    }

    /// The byte offset of the character at `index`, or the text length past the end.
    fn offset(&self, index: usize) -> usize {
        self.chars
            .get(index)
            .map_or(self.src.len(), |&(offset, _)| offset)
    }

    /// Splits a list of commands into segments and records their starts. With
    /// `in_subst` the list is the body of `$(...)` and ends at its unmatched
    /// `)`, which is consumed; otherwise it ends at the end of the text.
    ///
    /// In PowerShell the call operator `&` ends the segment like a separator,
    /// so the word after it starts a command.
    fn parse_list(&mut self, in_subst: bool) -> Option<()> {
        let mut words: Vec<Word> = Vec::new();
        let mut groups = 0_usize;
        loop {
            let Some(c) = self.peek(0) else {
                let end = self.src.len();
                self.finish(&words, end)?;
                let balanced = !in_subst && groups == 0 && self.heredocs.is_empty();
                return balanced.then_some(());
            };
            if self.dialect == Dialect::PowerShell {
                if let Some(skip) = self.continuation() {
                    self.pos += skip;
                    continue;
                }
                if c == '<' && self.peek(1) == Some('#') {
                    self.block_comment()?;
                    continue;
                }
            }
            match c {
                ' ' | '\t' => self.pos += 1,
                '\n' | '\r' | ';' | '|' | '{' | '}' | '(' | ')' | '&' => {
                    if c == '&' && self.peek(1) == Some('>') {
                        words.push(self.lex_word()?);
                        continue;
                    }
                    let end = self.offset(self.pos);
                    self.pos += 1;
                    self.finish(&words, end)?;
                    words.clear();
                    match c {
                        '\n' => self.read_heredocs()?,
                        '(' => groups += 1,
                        ')' if groups > 0 => groups -= 1,
                        ')' if in_subst => return Some(()),
                        ')' => return None,
                        _ => {}
                    }
                }
                '#' => {
                    let end = self.offset(self.pos);
                    self.finish(&words, end)?;
                    words.clear();
                    while self.peek(0).is_some_and(|c| c != '\n' && c != '\r') {
                        self.pos += 1;
                    }
                }
                _ => words.push(self.lex_word()?),
            }
        }
    }

    /// Reads one word in the unquoted state, with its quoted parts unquoted.
    fn lex_word(&mut self) -> Option<Word> {
        match self.dialect {
            Dialect::Posix => self.lex_posix_word(),
            Dialect::PowerShell => self.lex_powershell_word(),
        }
    }

    /// Reads one POSIX word.
    fn lex_posix_word(&mut self) -> Option<Word> {
        let start = self.offset(self.pos);
        let mut value = String::new();
        let mut quoted = false;
        let mut braces = 0_usize;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | '\r' | ';' | '|' | '(' | ')' | '{' => break,
                '}' if braces == 0 => break,
                '}' => {
                    braces -= 1;
                    value.push(c);
                    self.pos += 1;
                }
                '&' => {
                    let redirect = value.ends_with(['>', '<'])
                        || (value.is_empty() && self.peek(1) == Some('>'));
                    if !redirect {
                        break;
                    }
                    value.push(c);
                    self.pos += 1;
                }
                '\\' => match self.peek(1) {
                    Some('\n') => self.pos += 2,
                    Some(next) if is_escapable(next) => {
                        value.push(next);
                        quoted = true;
                        self.pos += 2;
                    }
                    _ => {
                        value.push(c);
                        self.pos += 1;
                    }
                },
                '\'' => {
                    quoted = true;
                    self.pos += 1;
                    loop {
                        match self.peek(0)? {
                            '\'' => {
                                self.pos += 1;
                                break;
                            }
                            inner => {
                                value.push(inner);
                                self.pos += 1;
                            }
                        }
                    }
                }
                '"' => {
                    quoted = true;
                    self.pos += 1;
                    self.lex_double(&mut value, true)?;
                }
                '`' => self.backtick(&mut value)?,
                '$' if self.peek(1) == Some('(') => self.substitution(&mut value)?,
                '$' if self.peek(1) == Some('{') => {
                    braces += 1;
                    value.push_str("${");
                    self.pos += 2;
                }
                '<' if self.peek(1) == Some('<') && self.peek(2) == Some('<') => {
                    value.push_str("<<<");
                    self.pos += 3;
                }
                '<' if self.peek(1) == Some('<') => {
                    self.heredoc(&mut value)?;
                    break;
                }
                _ => {
                    value.push(c);
                    self.pos += 1;
                }
            }
        }
        Some(Word {
            start,
            end: self.offset(self.pos),
            value,
            quoted,
            here_string: false,
        })
    }

    /// Reads one PowerShell word: a backtick escapes, a backslash is ordinary,
    /// `''` in single quotes is a quote and a here-string is one word.
    fn lex_powershell_word(&mut self) -> Option<Word> {
        let start = self.offset(self.pos);
        let mut value = String::new();
        let mut quoted = false;
        let mut here_string = false;
        let mut braces = 0_usize;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | '\r' | ';' | '|' | '(' | ')' | '{' => break,
                '}' if braces == 0 => break,
                '}' => {
                    braces -= 1;
                    value.push(c);
                    self.pos += 1;
                }
                '&' => {
                    if !value.ends_with(['>', '<']) {
                        break;
                    }
                    value.push(c);
                    self.pos += 1;
                }
                '`' => {
                    if let Some(skip) = self.continuation() {
                        self.pos += skip;
                        continue;
                    }
                    match self.peek(1) {
                        Some(next) => {
                            value.push(next);
                            quoted = true;
                            self.pos += 2;
                        }
                        None => {
                            value.push(c);
                            self.pos += 1;
                        }
                    }
                }
                '\'' => {
                    quoted = true;
                    self.pos += 1;
                    self.lex_single_powershell(&mut value)?;
                }
                '"' => {
                    quoted = true;
                    self.pos += 1;
                    self.lex_double(&mut value, true)?;
                }
                '@' if self.offset(self.pos) == start => {
                    if let Some(body) = self.here_string_body() {
                        quoted = true;
                        here_string = true;
                        self.here_string(&mut value, body)?;
                    } else {
                        value.push(c);
                        self.pos += 1;
                    }
                }
                '$' if self.peek(1) == Some('(') => self.substitution(&mut value)?,
                '$' if self.peek(1) == Some('{') => {
                    braces += 1;
                    value.push_str("${");
                    self.pos += 2;
                }
                _ => {
                    value.push(c);
                    self.pos += 1;
                }
            }
        }
        Some(Word {
            start,
            end: self.offset(self.pos),
            value,
            quoted,
            here_string,
        })
    }

    /// Reads PowerShell single-quoted text after its opening quote: literal,
    /// with `''` for one quote.
    fn lex_single_powershell(&mut self, value: &mut String) -> Option<()> {
        loop {
            match self.peek(0)? {
                '\'' if self.peek(1) == Some('\'') => {
                    value.push('\'');
                    self.pos += 2;
                }
                '\'' => {
                    self.pos += 1;
                    return Some(());
                }
                inner => {
                    value.push(inner);
                    self.pos += 1;
                }
            }
        }
    }

    /// The number of characters of a PowerShell line continuation at the
    /// cursor: a backtick followed by a line break.
    fn continuation(&self) -> Option<usize> {
        if self.peek(0) != Some('`') {
            return None;
        }
        match (self.peek(1), self.peek(2)) {
            (Some('\n'), _) => Some(2),
            (Some('\r'), Some('\n')) => Some(3),
            _ => None,
        }
    }

    /// Skips the PowerShell block comment `<#` ... `#>` at the cursor.
    fn block_comment(&mut self) -> Option<()> {
        self.pos += 2;
        loop {
            if self.peek(0)? == '#' && self.peek(1) == Some('>') {
                self.pos += 2;
                return Some(());
            }
            self.pos += 1;
        }
    }

    /// The index of the first body character when the cursor is at a
    /// here-string opener: `@'` or `@"`, optional spaces and a line break.
    fn here_string_body(&self) -> Option<usize> {
        if !matches!(self.peek(1), Some('\'' | '"')) {
            return None;
        }
        let mut at = 2;
        while matches!(self.peek(at), Some(' ' | '\t')) {
            at += 1;
        }
        match (self.peek(at), self.peek(at + 1)) {
            (Some('\n'), _) => Some(self.pos + at + 1),
            (Some('\r'), Some('\n')) => Some(self.pos + at + 2),
            _ => None,
        }
    }

    /// Reads the here-string whose opener is at the cursor and whose body
    /// starts at character `body`, and appends its body to `value`. The body
    /// ends at a line that starts with the closing quote and `@`; only a `@"`
    /// here-string has its `$(...)` substitutions split.
    fn here_string(&mut self, value: &mut String, body: usize) -> Option<()> {
        let quote = self.peek(1)?;
        let src = self.src;
        self.pos = body;
        loop {
            if self.peek(0) == Some(quote) && self.peek(1) == Some('@') {
                let text = src.get(self.offset(body)..self.offset(self.pos))?;
                let text = text.strip_suffix('\n').unwrap_or(text);
                let text = text.strip_suffix('\r').unwrap_or(text);
                value.push_str(text);
                self.pos += 2;
                if quote == '"' {
                    collect_expansions(text, Dialect::PowerShell, self.depth + 1, self.starts)?;
                }
                return Some(());
            }
            while self.peek(0)? != '\n' {
                self.pos += 1;
            }
            self.pos += 1;
        }
    }

    /// Reads double-quoted text after its opening quote. With `closing` it ends
    /// at the closing quote, which must come; otherwise at the end of the text.
    /// In PowerShell a backtick escapes the next character and `""` is a quote.
    fn lex_double(&mut self, value: &mut String, closing: bool) -> Option<()> {
        let posix = self.dialect == Dialect::Posix;
        loop {
            let Some(c) = self.peek(0) else {
                return (!closing).then_some(());
            };
            match c {
                '"' if closing && !posix && self.peek(1) == Some('"') => {
                    value.push('"');
                    self.pos += 2;
                }
                '"' if closing => {
                    self.pos += 1;
                    return Some(());
                }
                '`' if !posix => match self.peek(1) {
                    Some(next) => {
                        value.push(next);
                        self.pos += 2;
                    }
                    None => {
                        value.push(c);
                        self.pos += 1;
                    }
                },
                '\\' if posix => match self.peek(1) {
                    Some('\n') => self.pos += 2,
                    Some(next @ ('"' | '\\' | '$' | '`')) => {
                        value.push(next);
                        self.pos += 2;
                    }
                    _ => {
                        value.push(c);
                        self.pos += 1;
                    }
                },
                '$' if self.peek(1) == Some('(') => self.substitution(value)?,
                '`' => self.backtick(value)?,
                _ => {
                    value.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    /// Splits the `$(...)` at the cursor and appends its text to `value`.
    fn substitution(&mut self, value: &mut String) -> Option<()> {
        if self.nesting >= MAX_DEPTH {
            return None;
        }
        let start = self.offset(self.pos);
        self.pos += 2;
        self.nesting += 1;
        let parsed = self.parse_list(true);
        self.nesting -= 1;
        parsed?;
        value.push_str(self.src.get(start..self.offset(self.pos))?);
        Some(())
    }

    /// Splits the backtick substitution at the cursor and appends its text to `value`.
    fn backtick(&mut self, value: &mut String) -> Option<()> {
        let start = self.offset(self.pos);
        self.pos += 1;
        let mut body = String::new();
        loop {
            match self.peek(0)? {
                '`' => {
                    self.pos += 1;
                    break;
                }
                '\\' if matches!(self.peek(1), Some('`' | '\\' | '$')) => {
                    body.push(self.peek(1)?);
                    self.pos += 2;
                }
                c => {
                    body.push(c);
                    self.pos += 1;
                }
            }
        }
        collect(&body, Dialect::Posix, self.depth + 1, self.starts)?;
        value.push_str(self.src.get(start..self.offset(self.pos))?);
        Some(())
    }

    /// Reads a `<<` or `<<-` operator and its delimiter word, and queues the
    /// here-document whose body starts after the next line break.
    fn heredoc(&mut self, value: &mut String) -> Option<()> {
        value.push_str("<<");
        self.pos += 2;
        if self.peek(0) == Some('-') {
            value.push('-');
            self.pos += 1;
        }
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        if self.peek(0) == Some('<') {
            return None;
        }
        let delimiter = self.lex_word()?;
        if delimiter.value.is_empty() {
            return None;
        }
        value.push_str(&delimiter.value);
        self.heredocs.push(Heredoc {
            delimiter: delimiter.value,
            expand: !delimiter.quoted,
        });
        Some(())
    }

    /// Skips the bodies of the queued here-documents, which start at the cursor.
    fn read_heredocs(&mut self) -> Option<()> {
        for heredoc in std::mem::take(&mut self.heredocs) {
            loop {
                if self.pos >= self.chars.len() {
                    return None;
                }
                let start = self.pos;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.pos += 1;
                }
                let line = self.src.get(self.offset(start)..self.offset(self.pos))?;
                if self.peek(0) == Some('\n') {
                    self.pos += 1;
                }
                if line.trim() == heredoc.delimiter {
                    break;
                }
                if heredoc.expand {
                    collect_expansions(line, Dialect::Posix, self.depth + 1, self.starts)?;
                }
            }
        }
        Some(())
    }

    /// Records the command starts of one segment, which ends at byte `end`.
    fn finish(&mut self, words: &[Word], end: usize) -> Option<()> {
        self.emit_from(words, 0, end)
    }

    /// Records the command start at or after `words[index]`, then the starts
    /// inside it: the program a runner prefix runs and the script of a shell.
    fn emit_from(&mut self, words: &[Word], index: usize, end: usize) -> Option<()> {
        let mut index = index;
        loop {
            let Some(word) = words.get(index) else {
                return Some(());
            };
            if word.here_string {
                return Some(());
            }
            let raw = self.src.get(word.start..word.end)?;
            if let Some(operator_only) = redirection(raw) {
                index += if operator_only { 2 } else { 1 };
                continue;
            }
            if is_assignment(raw) {
                index += 1;
                continue;
            }
            let name = program_name(&word.value).to_ascii_lowercase();
            if !word.quoted && KEYWORDS.contains(&name.as_str()) {
                index += 1;
                continue;
            }
            match skip_wrapper(&name, words, index) {
                Some(next) => index = next,
                None => break,
            }
        }
        let word = words.get(index)?;
        let rest = self.src.get(word.end..end)?.trim_end();
        self.push(format!("{}{rest}", word.value));
        let program = program_name(&word.value);
        if program != word.value {
            self.push(format!("{program}{rest}"));
        }
        let name = program.to_ascii_lowercase();
        if let Some(inner) = runner_inner(&name, words, index) {
            self.emit_from(words, inner, end)?;
        }
        match shell_script(&name, words, index) {
            Script::Absent => Some(()),
            Script::Text(script, dialect) => collect(&script, dialect, self.depth + 1, self.starts),
            Script::Opaque => None,
        }
    }

    fn push(&mut self, start: String) {
        let start = start.trim();
        if !start.is_empty() && !self.starts.iter().any(|known| known == start) {
            self.starts.push(start.to_string());
        }
    }
}

/// Characters that a backslash escapes outside quotes. Any other backslash
/// stays, so Windows paths such as `C:\tools\cargo.exe` keep their separators.
fn is_escapable(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\'' | '"'
                | '`'
                | '$'
                | ';'
                | '&'
                | '|'
                | '('
                | ')'
                | '<'
                | '>'
                | '\\'
                | '{'
                | '}'
                | '#'
                | '*'
                | '?'
                | '['
                | ']'
                | '~'
                | '!'
        )
}

/// `Some(operator_only)` when the raw word is a redirection such as `>out`,
/// `2>&1` or `<in`; `operator_only` is true when its target is the next word.
fn redirection(raw: &str) -> Option<bool> {
    let rest = raw.trim_start_matches(|c: char| c.is_ascii_digit());
    if !(rest.starts_with(['>', '<']) || rest.starts_with("&>")) {
        return None;
    }
    if raw.starts_with("<<") {
        return Some(false);
    }
    Some(matches!(rest, ">" | ">>" | "<" | "&>" | "&>>" | ">|"))
}

/// True when the raw word is an unquoted `NAME=value` or `NAME+=value`.
fn is_assignment(raw: &str) -> bool {
    let Some((name, _)) = raw.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The file name of a program word without its directory and without a
/// `.exe`, `.cmd`, `.bat` or `.com` suffix.
pub(crate) fn program_name(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        let Some(cut) = name.len().checked_sub(suffix.len()) else {
            continue;
        };
        let matches = name
            .get(cut..)
            .is_some_and(|end| end.eq_ignore_ascii_case(suffix));
        if cut > 0 && matches {
            return name.get(..cut).unwrap_or(name);
        }
    }
    name
}

/// The index after the options of the wrapper `name` at `words[index]`, or
/// `None` when `name` is not a wrapper.
fn skip_wrapper(name: &str, words: &[Word], index: usize) -> Option<usize> {
    let (with_value, positional): (&[&str], usize) = match name {
        "sudo" | "doas" => (
            &["-u", "-g", "-h", "-p", "-C", "-D", "-r", "-t", "-U", "-T"],
            0,
        ),
        "time" => (&["-f", "-o"], 0),
        "env" => (&["-u", "-C"], 0),
        "nohup" | "builtin" | "call" | "command" => (&[], 0),
        "exec" => (&["-a"], 0),
        "nice" => (&["-n"], 0),
        "timeout" => (&["-s", "-k"], 1),
        "xargs" => (&["-I", "-n", "-P", "-L", "-d", "-E", "-s", "-a"], 0),
        "start" => return Some(skip_start(words, index)),
        "tkr" => return Some(skip_subcommand(words, index, &["--session"], &["audit"])),
        "rtk" => {
            let subcommands = &["err", "test", "summary", "proxy"];
            return Some(skip_subcommand(words, index, &[], subcommands));
        }
        _ => return None,
    };
    let next = skip_options(words, index + 1, with_value);
    Some(next + positional)
}

/// The index after the options of the output shortener at `words[index]`, its
/// subcommand when that is one of `subcommands` and comes next, and the options
/// behind the subcommand. `--` ends either round of options.
fn skip_subcommand(
    words: &[Word],
    index: usize,
    with_value: &[&str],
    subcommands: &[&str],
) -> usize {
    let next = skip_options(words, index + 1, with_value);
    match words.get(next) {
        Some(word) if subcommands.contains(&word.value.as_str()) => {
            skip_options(words, next + 1, with_value)
        }
        _ => next,
    }
}

/// The index after the dash options at `words[index..]`. An option named in
/// `with_value` also skips the word after it; `--` ends the options.
fn skip_options(words: &[Word], index: usize, with_value: &[&str]) -> usize {
    let mut index = index;
    while let Some(word) = words.get(index) {
        let value = word.value.as_str();
        if value == "--" {
            return index + 1;
        }
        if !value.starts_with('-') {
            break;
        }
        index += if with_value.contains(&value) { 2 } else { 1 };
    }
    index
}

/// The index after `start`, its quoted window title and its `/b`, `/wait`
/// style options.
fn skip_start(words: &[Word], index: usize) -> usize {
    let mut index = index + 1;
    if words.get(index).is_some_and(|word| word.quoted) {
        index += 1;
    }
    while let Some(word) = words.get(index) {
        let option = word.value.to_ascii_lowercase();
        if !option.starts_with('/') {
            break;
        }
        index += if matches!(option.as_str(), "/d" | "/affinity" | "/node") {
            2
        } else {
            1
        };
    }
    index
}

/// The index of the program that the runner prefix at `words[index]` runs,
/// or `None` when it is not a runner prefix.
fn runner_inner(name: &str, words: &[Word], index: usize) -> Option<usize> {
    let inner = match name {
        "npx" | "pnpx" | "bunx" => skip_options(words, index + 1, &["-p", "--package"]),
        "uv" | "poetry" | "pdm" | "pipenv" | "hatch" | "rye" => {
            if words.get(index + 1)?.value != "run" {
                return None;
            }
            skip_options(
                words,
                index + 2,
                &["--with", "--python", "-p", "--package", "--env-file", "-e"],
            )
        }
        _ if name == "py" || name.starts_with("python") => {
            let mut at = index + 1;
            loop {
                let value = words.get(at)?.value.as_str();
                match value {
                    "-m" => break at + 1,
                    "-X" | "-W" => at += 2,
                    _ if value.starts_with('-') => at += 1,
                    _ => return None,
                }
            }
        }
        _ => return None,
    };
    (inner < words.len()).then_some(inner)
}

/// The script that the shell at `words[index]` runs.
fn shell_script(name: &str, words: &[Word], index: usize) -> Script {
    match name {
        "bash" | "sh" | "zsh" | "dash" | "ksh" => posix_script(words, index),
        "cmd" => cmd_script(words, index),
        "pwsh" | "powershell" | "pwsh-preview" => powershell_script(words, index),
        _ => Script::Absent,
    }
}

/// `bash -c 'script'`: the first operand after options that include `c`.
fn posix_script(words: &[Word], index: usize) -> Script {
    let mut has_c = false;
    let mut at = index + 1;
    while let Some(word) = words.get(at) {
        let value = word.value.as_str();
        if value == "--" || value == "-" {
            at += 1;
            break;
        }
        if value.starts_with("--") {
            at += if matches!(value, "--rcfile" | "--init-file") {
                2
            } else {
                1
            };
            continue;
        }
        let Some(flags) = value.strip_prefix(['-', '+']) else {
            break;
        };
        has_c |= flags.contains('c');
        at += if flags.ends_with(['o', 'O']) { 2 } else { 1 };
    }
    match words.get(at) {
        Some(word) if has_c => Script::Text(word.value.clone(), Dialect::Posix),
        _ => Script::Absent,
    }
}

/// `cmd /c script` or `cmd /k script`: every word after the switch.
fn cmd_script(words: &[Word], index: usize) -> Script {
    let mut at = index + 1;
    while let Some(word) = words.get(at) {
        let switch = word.value.to_ascii_lowercase();
        if switch == "/c" || switch == "/k" {
            return Script::Text(
                joined(words.get(at + 1..).unwrap_or_default()),
                Dialect::Posix,
            );
        }
        if !switch.starts_with('/') {
            break;
        }
        at += 1;
    }
    Script::Absent
}

/// `pwsh -Command script` or `powershell script`: every word after the
/// options. `-EncodedCommand` cannot be read and `-File` runs no script text.
fn powershell_script(words: &[Word], index: usize) -> Script {
    const WITH_VALUE: &[&str] = &[
        "executionpolicy",
        "workingdirectory",
        "configurationname",
        "outputformat",
        "inputformat",
        "windowstyle",
        "settingsfile",
        "custompipename",
        "psconsolefile",
    ];
    const SHORT_WITH_VALUE: &[&str] = &["ep", "ex", "wd", "of", "if", "w", "config"];
    let mut at = index + 1;
    while let Some(word) = words.get(at) {
        let Some(option) = word.value.strip_prefix('-') else {
            return Script::Text(
                joined(words.get(at..).unwrap_or_default()),
                Dialect::PowerShell,
            );
        };
        let option = option.trim_start_matches('-').to_ascii_lowercase();
        if option.is_empty() {
            return Script::Absent;
        }
        if "command".starts_with(&option) {
            return Script::Text(
                joined(words.get(at + 1..).unwrap_or_default()),
                Dialect::PowerShell,
            );
        }
        if option == "ec" || "encodedcommand".starts_with(&option) {
            return Script::Opaque;
        }
        if option == "f" || "file".starts_with(&option) {
            return Script::Absent;
        }
        let takes_value = SHORT_WITH_VALUE.contains(&option.as_str())
            || (option.len() >= 3 && WITH_VALUE.iter().any(|full| full.starts_with(&option)));
        at += if takes_value { 2 } else { 1 };
    }
    Script::Absent
}

/// The unquoted values of `words`, joined with single spaces.
fn joined(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.value.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names_lose_directories_and_windows_suffixes() {
        assert_eq!(program_name("cargo"), "cargo");
        assert_eq!(program_name("/usr/bin/cargo"), "cargo");
        assert_eq!(program_name(r"C:\tools\Cargo.EXE"), "Cargo");
        assert_eq!(program_name(".exe"), ".exe");
    }

    #[test]
    fn redirections_and_assignments_are_recognised() {
        assert_eq!(redirection(">"), Some(true));
        assert_eq!(redirection("2>&1"), Some(false));
        assert_eq!(redirection(">out.txt"), Some(false));
        assert_eq!(redirection("cargo"), None);
        assert!(is_assignment("FOO=1"));
        assert!(is_assignment("PATH+=x"));
        assert!(!is_assignment("--flag=1"));
        assert!(!is_assignment("cargo"));
    }
}
