//! Syntax highlighting for the PowerShell command line in the input editor.
//!
//! A small single-pass lexer, not a parser: it only has to be right for the
//! text people type at a prompt, and it must never fail on half-typed input
//! (an unclosed string simply runs to the end). Colors follow PSReadLine's
//! defaults, taken from the terminal's own ANSI palette so they match the
//! chosen color scheme.

use terminal_core::Rgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    /// Arguments, punctuation and anything unrecognised.
    Default,
    Command,
    /// A command name the shell cannot resolve (likely a typo).
    UnknownCommand,
    Keyword,
    Parameter,
    Operator,
    Variable,
    String,
    Number,
    Comment,
    Type,
}

const KEYWORDS: &[&str] = &[
    "begin",
    "break",
    "catch",
    "class",
    "continue",
    "data",
    "do",
    "dynamicparam",
    "else",
    "elseif",
    "end",
    "enum",
    "exit",
    "filter",
    "finally",
    "for",
    "foreach",
    "function",
    "if",
    "in",
    "param",
    "process",
    "return",
    "switch",
    "throw",
    "trap",
    "try",
    "until",
    "using",
    "while",
];

/// `-name` operators; each also exists with an `i` or `c` prefix.
const OPERATORS: &[&str] = &[
    "eq",
    "ne",
    "gt",
    "ge",
    "lt",
    "le",
    "like",
    "notlike",
    "match",
    "notmatch",
    "contains",
    "notcontains",
    "in",
    "notin",
    "replace",
    "split",
    "join",
    "and",
    "or",
    "xor",
    "not",
    "is",
    "isnot",
    "as",
    "band",
    "bor",
    "bxor",
    "bnot",
    "shl",
    "shr",
    "f",
];

/// The token each byte of `text` belongs to.
pub fn highlight(text: &str) -> Vec<Token> {
    Lexer {
        b: text.as_bytes(),
        out: vec![Token::Default; text.len()],
        i: 0,
        command_pos: true,
        args: false,
        groups: Vec::new(),
        after_pipe: false,
    }
    .run()
}

/// Color for `token`, from the terminal's palette (PSReadLine's defaults:
/// commands bright yellow, keywords and variables bright green, strings
/// cyan, comments green, parameters and operators dark gray). On light
/// backgrounds the bright yellow and green are swapped for their darker
/// variants, which stay readable. Unknown commands keep the command color;
/// they are marked with an [`error_underline`] instead.
pub fn color(token: Token, fg: Rgb, bg: Rgb, ansi: &[Rgb; 16]) -> Rgb {
    let light = luminance(bg) > 0.5;
    let pick = |bright: usize, normal: usize| ansi[if light { normal } else { bright }];
    match token {
        Token::Default | Token::Number => fg,
        Token::Command | Token::UnknownCommand => pick(11, 3),
        Token::Keyword | Token::Variable => pick(10, 2),
        Token::String => ansi[6],
        Token::Comment => ansi[2],
        Token::Parameter | Token::Operator => ansi[8],
        Token::Type if light => fg,
        Token::Type => ansi[7],
    }
}

/// Color of the dashed underline under unknown commands: red, bright on
/// dark backgrounds.
pub fn error_underline(bg: Rgb, ansi: &[Rgb; 16]) -> Rgb {
    ansi[if luminance(bg) > 0.5 { 1 } else { 9 }]
}

fn luminance(c: Rgb) -> f32 {
    (0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b)) / 255.
}

struct Lexer<'a> {
    b: &'a [u8],
    out: Vec<Token>,
    i: usize,
    /// The next bare word names a command.
    command_pos: bool,
    /// Reading a command's arguments, where `*.txt` or `/c` are words,
    /// not operators.
    args: bool,
    /// `args` of the enclosing groups, restored at `)` and `}`.
    groups: Vec<bool>,
    /// The previous token was `|`.
    after_pipe: bool,
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// Bytes that end a bare word.
fn ends_word(c: u8) -> bool {
    c.is_ascii_whitespace() || b"|;&(){}\"',".contains(&c)
}

impl Lexer<'_> {
    fn peek(&self, ahead: usize) -> Option<u8> {
        self.b.get(self.i + ahead).copied()
    }

    fn mark(&mut self, start: usize, end: usize, token: Token) {
        let end = end.min(self.b.len());
        self.out[start..end].fill(token);
        self.i = end;
    }

    fn run(mut self) -> Vec<Token> {
        while let Some(c) = self.peek(0) {
            let start = self.i;
            if c.is_ascii_whitespace() && c != b'\n' {
                self.i += 1;
                continue;
            }
            let after_pipe = std::mem::take(&mut self.after_pipe);
            match c {
                b'\n' => {
                    self.i += 1;
                    self.new_statement();
                }
                b'#' => self.line_comment(),
                b'<' if self.peek(1) == Some(b'#') => self.block_comment(),
                b'\'' => {
                    self.single_quoted(1);
                    self.command_pos = false;
                }
                b'"' => {
                    self.double_quoted(1);
                    self.command_pos = false;
                }
                b'@' if matches!(self.peek(1), Some(b'\'' | b'"')) => {
                    self.here_string();
                    self.command_pos = false;
                }
                // Array subexpression and hashtable literal.
                b'@' if matches!(self.peek(1), Some(b'(' | b'{')) => {
                    let hashtable = self.peek(1) == Some(b'{');
                    self.i += 2;
                    self.open_group();
                    self.command_pos = !hashtable;
                }
                b'@' if self.peek(1).is_some_and(is_name_byte) => {
                    // Splatting: @params
                    let end = self.scan(start + 1, is_name_byte);
                    self.mark(start, end, Token::Variable);
                    self.command_pos = false;
                }
                b'$' => {
                    self.variable();
                    self.command_pos = false;
                }
                b';' => {
                    self.mark(start, start + 1, Token::Operator);
                    self.new_statement();
                }
                b'|' | b'&' => {
                    let len = if self.peek(1) == Some(c) { 2 } else { 1 };
                    self.mark(start, start + len, Token::Operator);
                    self.new_statement();
                    self.after_pipe = c == b'|' && len == 1;
                }
                b'(' | b'{' => {
                    self.i += 1;
                    self.open_group();
                }
                b')' | b'}' => {
                    self.i += 1;
                    self.args = self.groups.pop().unwrap_or(false);
                    self.command_pos = false;
                }
                b']' | b',' => {
                    self.i += 1;
                    self.command_pos = false;
                }
                b'[' => self.type_literal(),
                b'=' => {
                    let len = if self.peek(1) == Some(b'=') { 2 } else { 1 };
                    self.mark(start, start + len, Token::Operator);
                    // The right side of an assignment is a pipeline.
                    self.new_statement();
                }
                // ForEach-Object and Where-Object aliases.
                b'%' | b'?' if self.command_pos => self.word(after_pipe),
                // In arguments these start a bare word: `*.txt`, `/c`.
                b'+' | b'*' | b'/' | b'%' | b'!' if self.args => self.word(after_pipe),
                b'+' | b'*' | b'/' | b'%' | b'!' | b'>' | b'<' => {
                    let end = self.scan(start, |c| b"+*/%!><=".contains(&c));
                    self.mark(start, end, Token::Operator);
                    self.command_pos = false;
                }
                b'.' if self.command_pos
                    && self.peek(1).is_none_or(|c| c.is_ascii_whitespace()) =>
                {
                    // Dot-sourcing: `. ./script.ps1`
                    self.mark(start, start + 1, Token::Operator);
                }
                b'-' if self
                    .peek(1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == b'-') =>
                {
                    self.dash_word()
                }
                _ => self.word(after_pipe),
            }
            debug_assert!(self.i > start, "lexer must advance");
        }
        self.out
    }

    /// Index of the first byte from `from` that does not satisfy `keep`.
    fn scan(&self, from: usize, keep: impl Fn(u8) -> bool) -> usize {
        let mut j = from;
        while j < self.b.len() && keep(self.b[j]) {
            j += 1;
        }
        j
    }

    fn line_comment(&mut self) {
        let end = self.scan(self.i, |c| c != b'\n');
        self.mark(self.i, end, Token::Comment);
    }

    fn block_comment(&mut self) {
        let start = self.i;
        let end = find(self.b, start + 2, b"#>").map_or(self.b.len(), |e| e + 2);
        self.mark(start, end, Token::Comment);
    }

    /// `'...'` with `''` as an escaped quote, starting `open` bytes in.
    fn single_quoted(&mut self, open: usize) {
        let start = self.i;
        let mut j = start + open;
        while j < self.b.len() {
            if self.b[j] == b'\'' {
                if self.b.get(j + 1) == Some(&b'\'') {
                    j += 2;
                    continue;
                }
                j += 1;
                break;
            }
            j += 1;
        }
        self.mark(start, j, Token::String);
    }

    /// `"..."` with backtick escapes; variables inside keep their color.
    fn double_quoted(&mut self, open: usize) {
        let start = self.i;
        let mut j = start + open;
        let mut vars = Vec::new();
        while j < self.b.len() {
            match self.b[j] {
                b'`' => j += 2,
                b'"' if self.b.get(j + 1) == Some(&b'"') => j += 2,
                b'"' => {
                    j += 1;
                    break;
                }
                b'$' => {
                    let end = variable_end(self.b, j);
                    if end > j + 1 {
                        vars.push((j, end));
                    }
                    j = end.max(j + 1);
                }
                _ => j += 1,
            }
        }
        self.mark(start, j, Token::String);
        for (s, e) in vars {
            self.out[s..e.min(self.b.len())].fill(Token::Variable);
        }
    }

    /// `@'...'@` or `@"..."@`: the closing quote starts a line.
    fn here_string(&mut self) {
        let start = self.i;
        let quote = self.b[start + 1];
        let close = [b'\n', quote, b'@'];
        let end = find(self.b, start + 2, &close).map_or(self.b.len(), |e| e + 3);
        self.mark(start, end, Token::String);
    }

    fn variable(&mut self) {
        let start = self.i;
        let end = variable_end(self.b, start);
        if end > start + 1 {
            self.mark(start, end, Token::Variable);
        } else {
            self.i += 1;
        }
    }

    /// `[Type.Name]`, `[string[]]`, `[Dictionary[string,int]]`.
    fn type_literal(&mut self) {
        let start = self.i;
        let mut depth = 0;
        let mut j = start;
        while j < self.b.len() {
            match self.b[j] {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                c if is_name_byte(c) || b"., `".contains(&c) => {}
                _ => break,
            }
            j += 1;
        }
        let closed = j < self.b.len() && self.b[j] == b']' && depth == 0;
        if closed && j > start + 1 && is_name_byte(self.b[start + 1]) {
            self.mark(start, j + 1, Token::Type);
        } else {
            self.i += 1;
        }
        self.command_pos = false;
    }

    /// `-Parameter`, `-eq`, `--long-option`, `-5`.
    fn dash_word(&mut self) {
        let start = self.i;
        let end = self.scan(start + 1, |c| !ends_word(c) && c != b':' && c != b'=');
        let name = std::str::from_utf8(&self.b[start + 1..end])
            .unwrap_or("")
            .to_ascii_lowercase();
        let token = if is_operator(&name) {
            Token::Operator
        } else {
            Token::Parameter
        };
        // `-Name:value`: the colon belongs to the parameter; the value is
        // lexed on its own (`$true`, `'text'`).
        let end = if token == Token::Parameter && self.b.get(end) == Some(&b':') {
            end + 1
        } else {
            end
        };
        self.mark(start, end, token);
        if token == Token::Operator {
            self.command_pos = false;
        }
    }

    /// A bare word: command name, keyword, number or argument.
    fn word(&mut self, after_pipe: bool) {
        let start = self.i;
        let end = self.scan(start, |c| !ends_word(c)).max(start + 1);
        let word = std::str::from_utf8(&self.b[start..end]).unwrap_or("");
        let lower = word.to_ascii_lowercase();
        let token = if is_number(word) {
            Token::Number
        } else if after_pipe && lower == "foreach" {
            // ForEach-Object's alias, not the loop keyword.
            Token::Command
        } else if KEYWORDS.contains(&lower.as_str()) && (self.command_pos || lower == "in") {
            Token::Keyword
        } else if self.command_pos && !word.starts_with(|c: char| c.is_ascii_digit()) {
            // `1..10` starts an expression, not a command.
            Token::Command
        } else {
            Token::Default
        };
        self.mark(start, end, token);
        if token == Token::Command {
            self.args = true;
        } else if token == Token::Keyword {
            self.args = false;
        }
        self.command_pos = token == Token::Keyword
            && !matches!(lower.as_str(), "function" | "filter" | "class" | "enum");
    }

    /// After `;`, `|`, `&&`, a newline or `=`: a command may follow.
    fn new_statement(&mut self) {
        self.command_pos = true;
        self.args = false;
    }

    /// `(`, `{`, `@(`: a statement starts inside; the outer state returns
    /// at the closing bracket.
    fn open_group(&mut self) {
        self.groups.push(self.args);
        self.new_statement();
    }
}

fn is_operator(name: &str) -> bool {
    let bare = name
        .strip_prefix(['i', 'c'])
        .filter(|rest| OPERATORS.contains(rest));
    OPERATORS.contains(&name) || bare.is_some()
}

/// End of the variable starting with `$` at `start` (`start + 1` when
/// there is none): `$name`, `$env:PATH`, `${any name}`, `$_`, `$?`, `$$`.
fn variable_end(b: &[u8], start: usize) -> usize {
    let j = start + 1;
    match b.get(j) {
        Some(b'{') => find(b, j, b"}").map_or(b.len(), |e| e + 1),
        Some(b'?' | b'$' | b'^') => j + 1,
        Some(&c) if is_name_byte(c) => {
            let mut k = j;
            while k < b.len() && (is_name_byte(b[k]) || b[k] == b':') {
                // `$a::b` is a static member, not a scope.
                if b[k] == b':' && !b.get(k + 1).copied().is_some_and(is_name_byte) {
                    break;
                }
                k += 1;
            }
            k
        }
        _ => j,
    }
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// `42`, `-1.5e3`, `0xFF`, `10mb`, `5L`.
fn is_number(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    let w = w.strip_prefix('-').unwrap_or(&w);
    if let Some(hex) = w.strip_prefix("0x") {
        return !hex.is_empty() && hex.bytes().all(|c| c.is_ascii_hexdigit());
    }
    let w = ["kb", "mb", "gb", "tb", "pb"]
        .iter()
        .find_map(|s| w.strip_suffix(s))
        .or_else(|| w.strip_suffix(['l', 'd', 'u']))
        .unwrap_or(w);
    let (mantissa, exponent) = match w.split_once('e') {
        Some((m, e)) => (m, Some(e.strip_prefix(['+', '-']).unwrap_or(e))),
        None => (w, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((a, b)) => {
            (digits(a) || a.is_empty())
                && (digits(b) || b.is_empty())
                && !(a.is_empty() && b.is_empty())
        }
        None => digits(mantissa),
    };
    mantissa_ok && exponent.is_none_or(digits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Token::*;

    /// `(text, token)` runs, whitespace-only runs dropped.
    fn runs(text: &str) -> Vec<(&str, Token)> {
        let tokens = highlight(text);
        let mut out: Vec<(usize, usize, Token)> = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            match out.last_mut() {
                Some((_, end, last)) if last == t && *end == i => *end = i + 1,
                _ => out.push((i, i + 1, *t)),
            }
        }
        out.into_iter()
            .map(|(s, e, t)| (&text[s..e], t))
            .flat_map(|(s, t)| {
                // Split runs at whitespace for readable expectations.
                s.split(' ')
                    .filter(|p| !p.is_empty())
                    .map(move |p| (p, t))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn command_parameters_and_arguments() {
        assert_eq!(
            runs("Get-ChildItem -Path C:\\ -Recurse"),
            [
                ("Get-ChildItem", Command),
                ("-Path", Parameter),
                ("C:\\", Default),
                ("-Recurse", Parameter),
            ]
        );
        assert_eq!(
            runs("git status -sb"),
            [("git", Command), ("status", Default), ("-sb", Parameter)]
        );
    }

    #[test]
    fn pipelines_start_new_commands() {
        assert_eq!(
            runs("ls | where Length -gt 1kb; echo done"),
            [
                ("ls", Command),
                ("|", Operator),
                ("where", Command),
                ("Length", Default),
                ("-gt", Operator),
                ("1kb", Number),
                (";", Operator),
                ("echo", Command),
                ("done", Default),
            ]
        );
    }

    #[test]
    fn strings_and_variables() {
        assert_eq!(
            runs(r#"$name = "hi $env:USER!""#),
            [
                ("$name", Variable),
                ("=", Operator),
                ("\"hi", String),
                ("$env:USER", Variable),
                ("!\"", String),
            ]
        );
        assert_eq!(
            runs("echo 'it''s' \"a`\"b\""),
            [
                ("echo", Command),
                ("'it''s'", String),
                ("\"a`\"b\"", String)
            ]
        );
        assert_eq!(
            runs("$x = Get-Date"),
            [("$x", Variable), ("=", Operator), ("Get-Date", Command)]
        );
    }

    #[test]
    fn keywords_types_and_comments() {
        assert_eq!(
            runs("foreach ($f in [IO.File]::Exists) { #why"),
            [
                ("foreach", Keyword),
                ("(", Default),
                ("$f", Variable),
                ("in", Keyword),
                ("[IO.File]", Type),
                ("::Exists)", Default),
                ("{", Default),
                ("#why", Comment),
            ]
        );
        assert_eq!(
            runs("function Get-Thing { <# doc #> }"),
            [
                ("function", Keyword),
                ("Get-Thing", Default),
                ("{", Default),
                ("<#", Comment),
                ("doc", Comment),
                ("#>", Comment),
                ("}", Default),
            ]
        );
    }

    /// Arguments are bare words even when they start with operator
    /// characters; aliases like `%` and `?` are commands.
    #[test]
    fn everyday_commands() {
        assert_eq!(runs("ls *.txt"), [("ls", Command), ("*.txt", Default)]);
        assert_eq!(
            runs("cmd /c dir"),
            [("cmd", Command), ("/c", Default), ("dir", Default)]
        );
        assert_eq!(
            runs("ls | % { $_.Name }"),
            [
                ("ls", Command),
                ("|", Operator),
                ("%", Command),
                ("{", Default),
                ("$_", Variable),
                (".Name", Default),
                ("}", Default),
            ]
        );
        assert_eq!(
            runs("1..10 | foreach { $_ * 2 }"),
            [
                ("1..10", Default),
                ("|", Operator),
                ("foreach", Command),
                ("{", Default),
                ("$_", Variable),
                ("*", Operator),
                ("2", Number),
                ("}", Default),
            ]
        );
        assert_eq!(
            runs("$a = @(1, 2)"),
            [
                ("$a", Variable),
                ("=", Operator),
                ("@(", Default),
                ("1", Number),
                (",", Default),
                ("2", Number),
                (")", Default),
            ]
        );
        assert_eq!(
            runs("$h = @{ Name = 'x' }"),
            [
                ("$h", Variable),
                ("=", Operator),
                ("@{", Default),
                ("Name", Default),
                ("=", Operator),
                ("'x'", String),
                ("}", Default),
            ]
        );
        assert_eq!(
            runs("New-Item -Force:$true"),
            [
                ("New-Item", Command),
                ("-Force:", Parameter),
                ("$true", Variable)
            ]
        );
        // After a parenthesized command, the outer command's arguments go on.
        assert_eq!(
            runs("ls (Get-Location) *.md"),
            [
                ("ls", Command),
                ("(", Default),
                ("Get-Location", Command),
                (")", Default),
                ("*.md", Default),
            ]
        );
        assert_eq!(
            runs("$n = 3 * 4"),
            [
                ("$n", Variable),
                ("=", Operator),
                ("3", Number),
                ("*", Operator),
                ("4", Number),
            ]
        );
        assert_eq!(
            runs("ls > out.txt"),
            [("ls", Command), (">", Operator), ("out.txt", Default)]
        );
        assert_eq!(
            runs("cd .. ; code ."),
            [
                ("cd", Command),
                ("..", Default),
                (";", Operator),
                ("code", Command),
                (".", Default),
            ]
        );
    }

    #[test]
    fn unfinished_input_never_panics() {
        for text in [
            "\"open", "'open", "@\"\nx", "<# x", "${", "[", "[a", "-", "$", "@", "&&", "a=", "é$ü",
            "[int[", "$a::", "0x", ".",
        ] {
            assert_eq!(highlight(text).len(), text.len(), "{text:?}");
        }
        assert_eq!(runs("\"open $x"), [("\"open", String), ("$x", Variable)]);
    }

    #[test]
    fn numbers() {
        for n in ["42", "-1.5e3", "0xFF", "10MB", "5l", ".5", "1."] {
            assert!(is_number(n), "{n}");
        }
        for n in ["1.2.3", "abc", "0x", "e5", "-", "."] {
            assert!(!is_number(n), "{n}");
        }
    }

    #[test]
    fn colors_follow_the_palette() {
        let ansi: [Rgb; 16] = std::array::from_fn(|i| Rgb::new(i as u8, 0, 0));
        let fg = Rgb::new(200, 200, 200);
        let dark = Rgb::new(0, 0, 0);
        let light = Rgb::new(250, 250, 250);
        assert_eq!(color(Token::Command, fg, dark, &ansi), ansi[11]);
        assert_eq!(color(Token::Command, fg, light, &ansi), ansi[3]);
        assert_eq!(color(Token::String, fg, dark, &ansi), ansi[6]);
        assert_eq!(color(Token::Default, fg, dark, &ansi), fg);
    }
}
