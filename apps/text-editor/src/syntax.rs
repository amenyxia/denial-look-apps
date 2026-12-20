//! Language detection and a small, dependency-free syntax tokenizer for the
//! text editor. Kate-style highlighting means words, numbers, strings,
//! comments and the rest are coloured by role, with a palette that follows
//! Denial's light and dark appearance.

use std::path::Path;

use denial_look::Appearance;

/// The languages the editor knows how to highlight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    PlainText,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Toml,
    Shell,
    C,
    Cpp,
    Markdown,
    Css,
    Html,
    Yaml,
    Makefile,
    Go,
    Java,
    Desktop,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlainText => "Plain text",
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Shell => "Shell",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Markdown => "Markdown",
            Self::Css => "CSS",
            Self::Html => "HTML",
            Self::Yaml => "YAML",
            Self::Makefile => "Makefile",
            Self::Go => "Go",
            Self::Java => "Java",
            Self::Desktop => "Desktop entry",
        }
    }

    /// The language of a file from its name, for the syntax menu and for
    /// files opened from disk.
    pub fn detect(path: &Path) -> Self {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), "makefile" | "gnumakefile" | "bsdmakefile")
            || lower.ends_with(".mk")
        {
            return Self::Makefile;
        }
        if lower == "dockerfile" || lower.starts_with("dockerfile.") {
            return Self::Shell;
        }
        if lower == "cargo.lock" || lower.ends_with(".lock") {
            return Self::Toml;
        }
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Self::Rust,
            "py" | "pyi" | "pyw" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "json" | "jsonc" | "json5" => Self::Json,
            "toml" | "cargo" | "lock" => Self::Toml,
            "sh" | "bash" | "zsh" | "fish" | "ksh" | "env" => Self::Shell,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "inl" => Self::Cpp,
            "md" | "markdown" | "mdown" | "mkd" | "rst" => Self::Markdown,
            "css" | "scss" | "less" => Self::Css,
            "html" | "htm" | "xhtml" | "svg" | "xml" => Self::Html,
            "yaml" | "yml" => Self::Yaml,
            "go" => Self::Go,
            "java" => Self::Java,
            "desktop" | "ini" | "cfg" | "conf" | "service" | "socket" | "timer" => Self::Desktop,
            _ => Self::PlainText,
        }
    }

    /// The language of a document from a `#!` line, when its name gave
    /// nothing away.
    pub fn from_shebang(text: &str) -> Option<Self> {
        let first = text.lines().next()?;
        if !first.starts_with("#!") {
            return None;
        }
        if first.contains("python") {
            Some(Self::Python)
        } else if first.contains("node") {
            Some(Self::JavaScript)
        } else if first.contains("sh")
            || first.contains("bash")
            || first.contains("zsh")
            || first.contains("fish")
        {
            Some(Self::Shell)
        } else {
            None
        }
    }

    pub fn detect_for_file(path: &Path, text: &str) -> Self {
        match Self::detect(path) {
            Self::PlainText => Self::from_shebang(text).unwrap_or(Self::PlainText),
            language => language,
        }
    }

    /// All languages, for cycling and tests.
    pub const ALL: [Language; 18] = [
        Language::PlainText,
        Language::Rust,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::Json,
        Language::Toml,
        Language::Shell,
        Language::C,
        Language::Cpp,
        Language::Markdown,
        Language::Css,
        Language::Html,
        Language::Yaml,
        Language::Makefile,
        Language::Go,
        Language::Java,
        Language::Desktop,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Property,
    Heading,
    Variable,
    Tag,
    Attribute,
    Constant,
    Emphasis,
    Link,
}

/// A coloured byte range in the document text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenSpan {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

/// RGB for a token role in Denial's appearance. Deliberately independent of
/// the accent so code keeps readable contrast when the wallpaper changes.
pub fn color_rgb(kind: TokenKind, appearance: Appearance) -> u32 {
    let dark = matches!(appearance, Appearance::Dark);
    match (kind, dark) {
        (TokenKind::Keyword, true) => 0xC792EA,
        (TokenKind::Keyword, false) => 0x8730B0,
        (TokenKind::Type, true) => 0x7FDBCA,
        (TokenKind::Type, false) => 0x0D7978,
        (TokenKind::Function, true) => 0x82AAFF,
        (TokenKind::Function, false) => 0x1F4FBF,
        (TokenKind::String, true) => 0xC3E88D,
        (TokenKind::String, false) => 0x2E7D32,
        (TokenKind::Number, true) => 0xF78C6C,
        (TokenKind::Number, false) => 0xB45309,
        (TokenKind::Comment, true) => 0x7F8C98,
        (TokenKind::Comment, false) => 0x7A746C,
        (TokenKind::Operator, true) => 0x89DDFF,
        (TokenKind::Operator, false) => 0x006C8A,
        (TokenKind::Punctuation, true) => 0xA6ACB8,
        (TokenKind::Punctuation, false) => 0x625F59,
        (TokenKind::Property, true) => 0xFDCC59,
        (TokenKind::Property, false) => 0x9A5B00,
        (TokenKind::Heading, true) => 0xFFCB6B,
        (TokenKind::Heading, false) => 0x8A4B00,
        (TokenKind::Variable, true) => 0xF07178,
        (TokenKind::Variable, false) => 0xB3261E,
        (TokenKind::Tag, true) => 0xF07178,
        (TokenKind::Tag, false) => 0xB3261E,
        (TokenKind::Attribute, true) => 0xFFCB6B,
        (TokenKind::Attribute, false) => 0x9A5B00,
        (TokenKind::Constant, true) => 0xF78C6C,
        (TokenKind::Constant, false) => 0xB45309,
        (TokenKind::Emphasis, true) => 0xD19A66,
        (TokenKind::Emphasis, false) => 0x8F4F00,
        (TokenKind::Link, true) => 0x61AFEF,
        (TokenKind::Link, false) => 0x1F4FBF,
    }
}

/// All coloured spans in `text` for `language`. Spans are sorted, non
/// overlapping and never split a UTF-8 character. Plain text bytes are left
/// out so the renderer can use the appearance's normal foreground.
pub fn tokenize(language: Language, text: &str) -> Vec<TokenSpan> {
    let mut out = Vec::new();
    match language {
        Language::PlainText => {}
        Language::Rust => lex_code(text, rust_config(), &mut out),
        Language::Python => lex_code(text, python_config(), &mut out),
        Language::JavaScript => lex_code(text, javascript_config(), &mut out),
        Language::TypeScript => lex_code(text, typescript_config(), &mut out),
        Language::Json => lex_json(text, &mut out),
        Language::Shell => lex_shell(text, &mut out),
        Language::C => lex_code(text, c_config(), &mut out),
        Language::Cpp => lex_code(text, cpp_config(), &mut out),
        Language::Markdown => lex_markdown(text, &mut out),
        Language::Css => lex_css(text, &mut out),
        Language::Html => lex_html(text, &mut out),
        Language::Yaml => lex_config(text, ConfigKind::Yaml, &mut out),
        Language::Toml => lex_config(text, ConfigKind::Toml, &mut out),
        Language::Makefile => lex_makefile(text, &mut out),
        Language::Go => lex_code(text, go_config(), &mut out),
        Language::Java => lex_code(text, java_config(), &mut out),
        Language::Desktop => lex_config(text, ConfigKind::Desktop, &mut out),
    }
    out
}

fn push(out: &mut Vec<TokenSpan>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.kind == kind
        && last.end == start
    {
        last.end = end;
        return;
    }
    out.push(TokenSpan { start, end, kind });
}

struct Config {
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    constants: &'static [&'static str],
    line_comments: &'static [&'static str],
    block_comments: &'static [(&'static str, &'static str)],
    nesting: bool,
    hash_comment_needs_boundary: bool,
    rust_raw_strings: bool,
    rust_lifetimes: bool,
    function_calls: bool,
}

const EMPTY: &[&str] = &[];

fn rust_config() -> Config {
    Config {
        keywords: &[
            "as",
            "async",
            "await",
            "break",
            "const",
            "continue",
            "crate",
            "dyn",
            "else",
            "enum",
            "extern",
            "fn",
            "for",
            "if",
            "impl",
            "in",
            "let",
            "loop",
            "match",
            "mod",
            "move",
            "mut",
            "pub",
            "ref",
            "return",
            "self",
            "Self",
            "static",
            "struct",
            "super",
            "trait",
            "type",
            "unsafe",
            "use",
            "where",
            "while",
            "yield",
            "macro_rules",
            "union",
        ],
        types: &[
            "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32",
            "i64", "i128", "isize", "f32", "f64", "String", "Vec", "Option", "Result", "Box", "Rc",
            "Arc", "HashMap", "HashSet", "BTreeMap", "Path", "PathBuf", "Entity", "Window",
        ],
        constants: &["true", "false", "None", "Some", "Ok", "Err"],
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nesting: true,
        hash_comment_needs_boundary: false,
        rust_raw_strings: true,
        rust_lifetimes: true,
        function_calls: true,
    }
}

fn python_config() -> Config {
    Config {
        keywords: &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
            "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in",
            "is", "lambda", "match", "case", "nonlocal", "not", "or", "pass", "raise", "return",
            "try", "while", "with", "yield",
        ],
        types: &[
            "int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object",
        ],
        constants: &["True", "False", "None", "self", "cls"],
        line_comments: &["#"],
        block_comments: &[],
        nesting: false,
        hash_comment_needs_boundary: false,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: true,
    }
}

fn javascript_config() -> Config {
    Config {
        keywords: &[
            "as",
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "debugger",
            "default",
            "delete",
            "do",
            "else",
            "export",
            "extends",
            "finally",
            "for",
            "from",
            "function",
            "get",
            "if",
            "import",
            "in",
            "instanceof",
            "let",
            "new",
            "of",
            "return",
            "set",
            "static",
            "super",
            "switch",
            "throw",
            "try",
            "typeof",
            "var",
            "void",
            "while",
            "with",
            "yield",
        ],
        types: EMPTY,
        constants: &[
            "true",
            "false",
            "null",
            "undefined",
            "NaN",
            "Infinity",
            "this",
        ],
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nesting: false,
        hash_comment_needs_boundary: false,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: true,
    }
}

fn typescript_config() -> Config {
    let mut config = javascript_config();
    config.keywords = &[
        "abstract",
        "as",
        "asserts",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "get",
        "if",
        "implements",
        "import",
        "in",
        "infer",
        "instanceof",
        "interface",
        "is",
        "keyof",
        "let",
        "module",
        "namespace",
        "new",
        "of",
        "override",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "satisfies",
        "set",
        "static",
        "super",
        "switch",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ];
    config.types = &[
        "any",
        "boolean",
        "number",
        "string",
        "symbol",
        "bigint",
        "unknown",
        "never",
        "object",
        "void",
        "undefined",
        "Record",
        "Partial",
        "Readonly",
        "Pick",
        "Omit",
        "Promise",
        "Array",
        "Map",
        "Set",
    ];
    config
}

fn c_config() -> Config {
    Config {
        keywords: &[
            "auto", "break", "case", "const", "continue", "default", "do", "else", "enum",
            "extern", "for", "goto", "if", "inline", "register", "restrict", "return", "sizeof",
            "static", "struct", "switch", "typedef", "union", "volatile", "while", "_Atomic",
        ],
        types: &[
            "void", "char", "short", "int", "long", "float", "double", "signed", "unsigned",
            "size_t", "ssize_t", "int8_t", "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t",
            "uint32_t", "uint64_t", "bool", "FILE",
        ],
        constants: &["true", "false", "NULL"],
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nesting: false,
        hash_comment_needs_boundary: false,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: true,
    }
}

fn cpp_config() -> Config {
    let mut config = c_config();
    config.keywords = &[
        "alignas",
        "alignof",
        "and",
        "asm",
        "auto",
        "break",
        "case",
        "catch",
        "class",
        "concept",
        "const",
        "consteval",
        "constexpr",
        "constinit",
        "const_cast",
        "continue",
        "co_await",
        "co_return",
        "co_yield",
        "decltype",
        "default",
        "delete",
        "do",
        "dynamic_cast",
        "else",
        "enum",
        "explicit",
        "export",
        "extern",
        "final",
        "for",
        "friend",
        "goto",
        "if",
        "inline",
        "mutable",
        "namespace",
        "new",
        "noexcept",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "register",
        "requires",
        "return",
        "sizeof",
        "static",
        "static_assert",
        "static_cast",
        "struct",
        "switch",
        "template",
        "this",
        "thread_local",
        "throw",
        "try",
        "typedef",
        "typeid",
        "typename",
        "union",
        "using",
        "virtual",
        "volatile",
        "while",
    ];
    config.types = &[
        "void",
        "bool",
        "char",
        "char8_t",
        "char16_t",
        "char32_t",
        "wchar_t",
        "short",
        "int",
        "long",
        "float",
        "double",
        "signed",
        "unsigned",
        "size_t",
        "string",
        "vector",
        "map",
        "unordered_map",
        "set",
        "unique_ptr",
        "shared_ptr",
        "optional",
        "variant",
        "auto",
    ];
    config.constants = &["true", "false", "nullptr", "NULL"];
    config
}

fn go_config() -> Config {
    Config {
        keywords: &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "type",
            "var",
        ],
        types: &[
            "bool",
            "byte",
            "complex64",
            "complex128",
            "error",
            "float32",
            "float64",
            "int",
            "int8",
            "int16",
            "int32",
            "int64",
            "rune",
            "string",
            "uint",
            "uint8",
            "uint16",
            "uint32",
            "uint64",
            "uintptr",
            "any",
        ],
        constants: &["true", "false", "nil", "iota"],
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nesting: false,
        hash_comment_needs_boundary: false,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: true,
    }
}

fn java_config() -> Config {
    Config {
        keywords: &[
            "abstract",
            "assert",
            "break",
            "case",
            "catch",
            "class",
            "continue",
            "default",
            "do",
            "else",
            "enum",
            "extends",
            "final",
            "finally",
            "for",
            "goto",
            "if",
            "implements",
            "import",
            "instanceof",
            "interface",
            "native",
            "new",
            "package",
            "private",
            "protected",
            "public",
            "record",
            "return",
            "sealed",
            "static",
            "strictfp",
            "super",
            "switch",
            "synchronized",
            "this",
            "throw",
            "throws",
            "transient",
            "try",
            "var",
            "volatile",
            "while",
            "yield",
        ],
        types: &[
            "boolean", "byte", "char", "short", "int", "long", "float", "double", "void", "String",
            "Object", "List", "Map", "Set", "Optional", "Integer", "Long", "Double",
        ],
        constants: &["true", "false", "null"],
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nesting: false,
        hash_comment_needs_boundary: false,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: true,
    }
}

fn shell_config() -> Config {
    Config {
        keywords: &[
            "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case",
            "esac", "in", "function", "select", "time", "coproc", "return", "exit", "export",
            "local", "readonly", "declare", "typeset", "unset", "set", "shift", "source", "alias",
            "unalias", "trap", "eval", "exec", "command", "builtin", "read", "cd", "echo",
            "printf", "test",
        ],
        types: EMPTY,
        constants: &["true", "false"],
        line_comments: &["#"],
        block_comments: &[],
        nesting: false,
        hash_comment_needs_boundary: true,
        rust_raw_strings: false,
        rust_lifetimes: false,
        function_calls: false,
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphanumeric()
}

fn starts_with_at(text: &str, pos: usize, needle: &str) -> bool {
    text.as_bytes()
        .get(pos..pos + needle.len())
        .is_some_and(|slice| slice == needle.as_bytes())
}

fn line_comment_at(
    config: &Config,
    text: &str,
    pos: usize,
    _prev: Option<char>,
) -> Option<&'static str> {
    for comment in config.line_comments {
        if starts_with_at(text, pos, comment) {
            if config.hash_comment_needs_boundary && *comment == "#" {
                let before = text[..pos].chars().next_back();
                if before
                    .is_some_and(|ch| !ch.is_whitespace() && !matches!(ch, ';' | '|' | '&' | '('))
                {
                    continue;
                }
            }
            return Some(comment);
        }
    }
    None
}

fn block_comment_at(
    config: &Config,
    text: &str,
    pos: usize,
) -> Option<(&'static str, &'static str)> {
    config
        .block_comments
        .iter()
        .copied()
        .find(|(open, _)| starts_with_at(text, pos, open))
}

fn scan_number(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut pos = start;
    let len = bytes.len();
    if pos + 1 < len
        && bytes[pos] == b'0'
        && matches!(bytes[pos + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        pos += 2;
        while pos < len && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'_') {
            pos += 1;
        }
        return pos;
    }
    while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
        pos += 1;
    }
    if pos < len && bytes[pos] == b'.' && pos + 1 < len && bytes[pos + 1].is_ascii_digit() {
        pos += 1;
        while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
            pos += 1;
        }
    }
    if pos < len && matches!(bytes[pos], b'e' | b'E') {
        let mut look = pos + 1;
        if look < len && matches!(bytes[look], b'+' | b'-') {
            look += 1;
        }
        if look < len && bytes[look].is_ascii_digit() {
            pos = look;
            while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                pos += 1;
            }
        }
    }
    // Numeric suffixes such as 10u32, 1.0f64, 42usize.
    while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
        pos += 1;
    }
    pos
}

fn scan_quoted(text: &str, start: usize, quote: char, allow_newline: bool) -> usize {
    let bytes = text.as_bytes();
    let quote_len = quote.len_utf8();
    let mut pos = start + quote_len;
    let len = bytes.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch == '\\' {
            pos =
                (pos + 1).saturating_add(text[pos + 1..].chars().next().map_or(0, char::len_utf8));
            continue;
        }
        if ch == quote {
            return pos + quote_len;
        }
        if ch == '\n' && !allow_newline {
            return pos;
        }
        pos += ch.len_utf8();
    }
    len
}

fn scan_triple(text: &str, start: usize, quote: char) -> usize {
    let needle: String = std::iter::repeat_n(quote, 3).collect();
    let mut pos = start + 3;
    while pos < text.len() {
        if text.as_bytes()[pos] == b'\\' {
            pos =
                (pos + 1).saturating_add(text[pos + 1..].chars().next().map_or(0, char::len_utf8));
            continue;
        }
        if starts_with_at(text, pos, &needle) {
            return pos + 3;
        }
        let ch = text[pos..].chars().next().unwrap_or('\0');
        pos += ch.len_utf8().max(1);
    }
    text.len()
}

fn skip_word(text: &str, mut pos: usize) -> usize {
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if is_ident_continue(ch) {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn next_significant(text: &str, mut pos: usize) -> Option<(usize, char)> {
    while pos < text.len() {
        let ch = text[pos..].chars().next()?;
        if !ch.is_whitespace() {
            return Some((pos, ch));
        }
        pos += ch.len_utf8();
    }
    None
}

fn previous_significant(text: &str, pos: usize) -> Option<char> {
    text[..pos].chars().rev().find(|ch| !ch.is_whitespace())
}

fn lex_code(text: &str, config: Config, out: &mut Vec<TokenSpan>) {
    let mut pos = 0;
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        let prev = previous_significant(text, pos);
        if let Some(comment) = line_comment_at(&config, text, pos, prev) {
            let start = pos;
            pos += comment.len();
            while pos < len && text.as_bytes()[pos] != b'\n' {
                pos += 1;
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        if let Some((open, close)) = block_comment_at(&config, text, pos) {
            let start = pos;
            pos += open.len();
            let mut depth = 1usize;
            while pos < len && depth > 0 {
                if config.nesting && starts_with_at(text, pos, open) {
                    depth += 1;
                    pos += open.len();
                } else if starts_with_at(text, pos, close) {
                    depth -= 1;
                    pos += close.len();
                } else {
                    let c = text[pos..].chars().next().unwrap_or('\0');
                    pos += c.len_utf8().max(1);
                }
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        // Rust raw strings: r"..." or r#"..."# and byte strings br"...".
        if config.rust_raw_strings
            && (ch == 'r' || (ch == 'b' && starts_with_at(text, pos + 1, "r")))
            && !prev.is_some_and(is_ident_continue)
        {
            let mut look = pos + usize::from(ch == 'b') + 1;
            let mut hashes = 0usize;
            while text.as_bytes().get(look) == Some(&b'#') {
                hashes += 1;
                look += 1;
            }
            if text.as_bytes().get(look) == Some(&b'"') {
                let start = pos;
                look += 1;
                let closing = format!("\"{}", "#".repeat(hashes));
                while look < len && !starts_with_at(text, look, &closing) {
                    let c = text[look..].chars().next().unwrap_or('\0');
                    look += c.len_utf8().max(1);
                }
                pos = (look + closing.len()).min(len);
                push(out, start, pos, TokenKind::String);
                continue;
            }
        }
        // Rust lifetimes are not char literals: 'a, 'static, '_.
        if config.rust_lifetimes && ch == '\'' {
            let closed_char = text[pos + 1..]
                .char_indices()
                .take_while(|(_, c)| *c != '\n')
                .take(10)
                .find(|(_, c)| *c == '\'')
                .is_some();
            if closed_char {
                let end = scan_quoted(text, pos, '\'', false);
                push(out, pos, end, TokenKind::String);
                pos = end;
                continue;
            }
            pos += 1;
            push(out, pos - 1, pos, TokenKind::Punctuation);
            if pos < len {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if is_ident_start(c) {
                    let end = skip_word(text, pos + c.len_utf8());
                    push(out, pos, end, TokenKind::Type);
                    pos = end;
                }
            }
            continue;
        }
        // Python's triple-quoted strings and backtick templates can cross lines.
        if matches!(ch, '"' | '\'')
            && matches!(text[..pos].chars().next_back(), _)
            && let Some(triple) = text[pos..].chars().next()
            && starts_with_at(
                text,
                pos,
                &std::iter::repeat_n(triple, 3).collect::<String>(),
            )
            && config.line_comments.contains(&"#")
        {
            let end = scan_triple(text, pos, triple);
            push(out, pos, end, TokenKind::String);
            pos = end;
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            let allow_newline = ch == '`';
            let end = scan_quoted(text, pos, ch, allow_newline);
            push(out, pos, end, TokenKind::String);
            pos = end;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(text, pos);
            push(out, pos, end, TokenKind::Number);
            pos = end;
            continue;
        }
        if is_ident_start(ch) {
            let start = pos;
            let end = skip_word(text, pos + ch.len_utf8());
            let word = &text[start..end];
            let kind = if config.keywords.contains(&word) {
                Some(TokenKind::Keyword)
            } else if config.types.contains(&word) {
                Some(TokenKind::Type)
            } else if config.constants.contains(&word) {
                Some(TokenKind::Constant)
            } else if config.function_calls
                && next_significant(text, end).is_some_and(|(_, c)| c == '(')
            {
                Some(TokenKind::Function)
            } else {
                None
            };
            if let Some(kind) = kind {
                push(out, start, end, kind);
            }
            pos = end;
            continue;
        }
        // Operators and punctuation.
        let rest = &text[pos..];
        let op_len = [
            "<<=", ">>=", "===", "!==", ">>>", "..=", "=>", "->", "::", "==", "!=", "<=", ">=",
            "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>", "??", "?.",
            "..", "++", "--", "**", ":=", "<=>",
        ]
        .iter()
        .find(|op| rest.starts_with(**op))
        .map(|op| op.len());
        if let Some(l) = op_len {
            push(out, pos, pos + l, TokenKind::Operator);
            pos += l;
            continue;
        }
        if matches!(
            ch,
            '+' | '-'
                | '*'
                | '/'
                | '%'
                | '='
                | '<'
                | '>'
                | '!'
                | '&'
                | '|'
                | '^'
                | '~'
                | '?'
                | '@'
                | '.'
        ) {
            push(out, pos, pos + ch.len_utf8(), TokenKind::Operator);
        } else if matches!(ch, '(' | ')' | '{' | '}' | '[' | ']' | ',' | ';' | ':') {
            push(out, pos, pos + ch.len_utf8(), TokenKind::Punctuation);
        }
        pos += ch.len_utf8();
    }
}

fn lex_json(text: &str, out: &mut Vec<TokenSpan>) {
    let mut pos = 0;
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        if starts_with_at(text, pos, "//") {
            let start = pos;
            while pos < len && text.as_bytes()[pos] != b'\n' {
                pos += 1;
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        if starts_with_at(text, pos, "/*") {
            let start = pos;
            pos += 2;
            if let Some(end) = text[pos..].find("*/") {
                pos += end + 2;
            } else {
                pos = len;
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        if ch == '"' {
            let start = pos;
            let end = scan_quoted(text, pos, '"', false);
            let is_key = next_significant(text, end).is_some_and(|(_, c)| c == ':');
            push(
                out,
                start,
                end,
                if is_key {
                    TokenKind::Property
                } else {
                    TokenKind::String
                },
            );
            pos = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '-'
                && text[pos + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit()))
        {
            let start = pos;
            if ch == '-' {
                pos += 1;
            }
            pos = scan_number(text, pos);
            push(out, start, pos, TokenKind::Number);
            continue;
        }
        if is_ident_start(ch) {
            let start = pos;
            let end = skip_word(text, pos + ch.len_utf8());
            let word = &text[start..end];
            let kind = match word {
                "true" | "false" | "null" => Some(TokenKind::Constant),
                "NaN" | "Infinity" | "undefined" => Some(TokenKind::Constant),
                _ => None,
            };
            if let Some(kind) = kind {
                push(out, start, end, kind);
            }
            pos = end;
            continue;
        }
        if matches!(ch, '{' | '}' | '[' | ']' | ',' | ':') {
            push(out, pos, pos + 1, TokenKind::Punctuation);
        }
        pos += ch.len_utf8();
    }
}

fn lex_shell(text: &str, out: &mut Vec<TokenSpan>) {
    let config = shell_config();
    let mut pos = 0;
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        let prev = previous_significant(text, pos);
        if let Some(comment) = line_comment_at(&config, text, pos, prev) {
            let start = pos;
            pos += comment.len();
            while pos < len && text.as_bytes()[pos] != b'\n' {
                pos += 1;
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        if ch == '\'' {
            let start = pos;
            let end = scan_quoted(text, pos, '\'', true);
            push(out, start, end, TokenKind::String);
            pos = end;
            continue;
        }
        if ch == '"' {
            // Double-quoted strings still highlight $variables inside.
            let start = pos;
            let mut segment = start;
            pos += 1;
            while pos < len {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if c == '\\' {
                    pos = (pos + 1)
                        .saturating_add(text[pos + 1..].chars().next().map_or(0, char::len_utf8));
                } else if c == '"' {
                    pos += 1;
                    push(out, segment, pos, TokenKind::String);
                    segment = pos;
                    break;
                } else if c == '$' {
                    if pos > segment {
                        push(out, segment, pos, TokenKind::String);
                    }
                    let var_start = pos;
                    pos += 1;
                    if pos < len && text.as_bytes()[pos] == b'{' {
                        pos += 1;
                        while pos < len && text.as_bytes()[pos] != b'}' {
                            pos += 1;
                        }
                        pos = (pos + 1).min(len);
                    } else {
                        while pos < len {
                            let n = text[pos..].chars().next().unwrap_or('\0');
                            if is_ident_continue(n)
                                || matches!(n, '?' | '#' | '@' | '*' | '!' | '-' | '0'..='9')
                            {
                                pos += n.len_utf8();
                            } else {
                                break;
                            }
                        }
                    }
                    push(out, var_start, pos, TokenKind::Variable);
                    segment = pos;
                } else {
                    pos += c.len_utf8();
                }
            }
            if segment < pos {
                push(out, segment, pos, TokenKind::String);
            }
            continue;
        }
        if ch == '`' {
            let start = pos;
            let end = scan_quoted(text, pos, '`', true);
            push(out, start, end, TokenKind::String);
            pos = end;
            continue;
        }
        if ch == '$' {
            let start = pos;
            pos += 1;
            if pos < len && text.as_bytes()[pos] == b'(' {
                let end = scan_quoted(text, pos, ')', true);
                pos = end;
            } else if pos < len && text.as_bytes()[pos] == b'{' {
                pos += 1;
                while pos < len && text.as_bytes()[pos] != b'}' {
                    pos += 1;
                }
                pos = (pos + 1).min(len);
            } else if pos < len
                && matches!(
                    text.as_bytes()[pos],
                    b'?' | b'#' | b'@' | b'*' | b'!' | b'$' | b'-' | b'0'..=b'9'
                )
            {
                pos += 1;
            } else {
                while pos < len {
                    let c = text[pos..].chars().next().unwrap_or('\0');
                    if is_ident_continue(c) {
                        pos += c.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            if pos > start + 1 {
                push(out, start, pos, TokenKind::Variable);
            }
            continue;
        }
        if ch.is_ascii_digit() && prev.is_none_or(|c| !is_ident_continue(c)) {
            let end = scan_number(text, pos);
            push(out, pos, end, TokenKind::Number);
            pos = end;
            continue;
        }
        if is_ident_start(ch) {
            let start = pos;
            let end = skip_word(text, pos + ch.len_utf8());
            let word = &text[start..end];
            if config.keywords.contains(&word) {
                push(out, start, end, TokenKind::Keyword);
            } else if prev.is_some_and(|c| c == '=' || c == '-')
                && word.chars().all(|c| c.is_ascii_digit())
            {
                push(out, start, end, TokenKind::Number);
            }
            pos = end;
            continue;
        }
        if matches!(
            ch,
            ';' | '|' | '&' | '>' | '<' | '=' | '!' | '(' | ')' | '{' | '}'
        ) {
            push(out, pos, pos + ch.len_utf8(), TokenKind::Operator);
        }
        pos += ch.len_utf8();
    }
}

enum ConfigKind {
    Toml,
    Yaml,
    Desktop,
}

fn lex_config(text: &str, kind: ConfigKind, out: &mut Vec<TokenSpan>) {
    let mut line_start = 0usize;
    let bytes = text.as_bytes();
    while line_start <= text.len() {
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |i| line_start + i);
        let mut pos = line_start;
        // Leading indentation.
        while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= line_end {
            if line_end == text.len() {
                break;
            }
            line_start = line_end + 1;
            continue;
        }
        if bytes[pos] == b'#' || (matches!(kind, ConfigKind::Desktop) && bytes[pos] == b';') {
            push(out, pos, line_end, TokenKind::Comment);
            line_start = line_end + 1;
            if line_end == text.len() {
                break;
            }
            continue;
        }
        let value_start;
        match kind {
            ConfigKind::Toml => {
                if bytes[pos] == b'[' {
                    let end = (pos + 1..line_end)
                        .find(|&i| bytes[i] == b']')
                        .map_or(line_end, |i| i + 1);
                    push(out, pos, end, TokenKind::Heading);
                    value_start = end;
                } else {
                    // key = value; dotted and quoted keys are one property.
                    let mut key_end = pos;
                    let mut seen_equal = None;
                    while key_end < line_end {
                        let c = text[key_end..].chars().next().unwrap_or('\0');
                        if c == '"' || c == '\'' {
                            key_end = scan_quoted(text, key_end, c, false).min(line_end);
                        } else if c == '=' {
                            seen_equal = Some(key_end);
                            break;
                        } else {
                            key_end += c.len_utf8();
                        }
                    }
                    if let Some(equal) = seen_equal {
                        let trimmed = text[pos..equal].trim_end();
                        push(out, pos, pos + trimmed.len(), TokenKind::Property);
                        push(out, equal, equal + 1, TokenKind::Operator);
                        value_start = equal + 1;
                    } else {
                        value_start = line_end;
                    }
                }
            }
            ConfigKind::Yaml => {
                if bytes[pos] == b'-' && (pos + 1 == line_end || bytes[pos + 1] == b' ') {
                    push(out, pos, pos + 1, TokenKind::Operator);
                    pos += 1;
                    while pos < line_end && bytes[pos] == b' ' {
                        pos += 1;
                    }
                }
                if pos < line_end && matches!(bytes[pos], b'"' | b'\'') {
                    let quote = text[pos..].chars().next().unwrap_or('"');
                    let end = scan_quoted(text, pos, quote, false).min(line_end);
                    value_start = end;
                } else {
                    let mut key_end = pos;
                    let mut found = None;
                    while key_end < line_end {
                        let c = text[key_end..].chars().next().unwrap_or('\0');
                        if c == ':' && (key_end + 1 == line_end || bytes[key_end + 1] == b' ') {
                            found = Some(key_end);
                            break;
                        }
                        if c == '#' {
                            break;
                        }
                        key_end += c.len_utf8();
                    }
                    if let Some(colon) = found {
                        let trimmed = text[pos..colon].trim_end();
                        push(out, pos, pos + trimmed.len(), TokenKind::Property);
                        push(out, colon, colon + 1, TokenKind::Punctuation);
                        value_start = colon + 1;
                    } else {
                        value_start = pos;
                    }
                }
            }
            ConfigKind::Desktop => {
                if bytes[pos] == b'[' {
                    let end = (pos + 1..line_end)
                        .find(|&i| bytes[i] == b']')
                        .map_or(line_end, |i| i + 1);
                    push(out, pos, end, TokenKind::Heading);
                    value_start = end;
                } else {
                    let mut equal = None;
                    for i in pos..line_end {
                        if bytes[i] == b'=' {
                            equal = Some(i);
                            break;
                        }
                    }
                    if let Some(eq) = equal {
                        let trimmed = text[pos..eq].trim_end();
                        push(out, pos, pos + trimmed.len(), TokenKind::Property);
                        push(out, eq, eq + 1, TokenKind::Operator);
                        value_start = eq + 1;
                    } else {
                        value_start = line_end;
                    }
                }
            }
        }
        // Scan the value part for strings, numbers, constants and comments.
        let mut p = value_start;
        while p < line_end {
            let c = text[p..].chars().next().unwrap_or('\0');
            if c.is_whitespace() {
                p += c.len_utf8();
                continue;
            }
            if c == '#' || (matches!(kind, ConfigKind::Desktop) && c == ';') {
                push(out, p, line_end, TokenKind::Comment);
                break;
            }
            if c == '"' || c == '\'' {
                let end = scan_quoted(text, p, c, false).min(line_end);
                push(out, p, end, TokenKind::String);
                p = end;
                continue;
            }
            if c == '$' {
                let start = p;
                p += 1;
                if p < line_end && bytes[p] == b'{' {
                    while p < line_end && bytes[p] != b'}' {
                        p += 1;
                    }
                    p = (p + 1).min(line_end);
                } else {
                    while p < line_end {
                        let n = text[p..].chars().next().unwrap_or('\0');
                        if is_ident_continue(n) {
                            p += n.len_utf8();
                        } else {
                            break;
                        }
                    }
                }
                push(out, start, p, TokenKind::Variable);
                continue;
            }
            if c.is_ascii_digit() && (p == value_start || prev_is_delim(text, p)) {
                let end = scan_number(text, p).min(line_end);
                push(out, p, end, TokenKind::Number);
                p = end;
                continue;
            }
            if is_ident_start(c) {
                let start = p;
                let end = skip_word(text, p + c.len_utf8()).min(line_end);
                let word = &text[start..end];
                let kind = if matches!(
                    word,
                    "true"
                        | "false"
                        | "null"
                        | "yes"
                        | "no"
                        | "on"
                        | "off"
                        | "True"
                        | "False"
                        | "None"
                ) {
                    Some(TokenKind::Constant)
                } else if matches!(kind, ConfigKind::Desktop) && p == value_start {
                    Some(TokenKind::String)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    push(out, start, end, kind);
                }
                p = end;
                continue;
            }
            if matches!(c, '=' | ':' | ',' | '[' | ']' | '{' | '}' | '-' | '+') {
                push(out, p, p + 1, TokenKind::Operator);
            }
            p += c.len_utf8();
        }
        if line_end == text.len() {
            break;
        }
        line_start = line_end + 1;
    }
}

fn prev_is_delim(text: &str, pos: usize) -> bool {
    text[..pos]
        .chars()
        .next_back()
        .is_none_or(|c| matches!(c, '=' | ':' | ' ' | '\t' | '[' | ',' | '-'))
}

fn lex_markdown(text: &str, out: &mut Vec<TokenSpan>) {
    let mut line_start = 0usize;
    let mut in_fence = false;
    let bytes = text.as_bytes();
    while line_start <= text.len() {
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |i| line_start + i);
        let line = &text[line_start..line_end];
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        let content_start = line_start + leading;
        let mut fence_line = false;
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            push(out, line_start, line_end, TokenKind::String);
            in_fence = !in_fence;
            fence_line = true;
        } else if in_fence {
            push(out, line_start, line_end, TokenKind::String);
        } else if trimmed.starts_with('#') {
            let hashes = trimmed.chars().take_while(|c| *c == '#').count();
            if hashes <= 6 && (trimmed.len() == hashes || trimmed.as_bytes()[hashes] == b' ') {
                push(out, line_start, line_end, TokenKind::Heading);
            }
        } else if trimmed.starts_with('>') {
            push(out, content_start, content_start + 1, TokenKind::Operator);
        } else if let Some((marker_len, _)) = list_marker(trimmed) {
            push(
                out,
                content_start,
                content_start + marker_len,
                TokenKind::Operator,
            );
        } else if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-')
                || trimmed.chars().all(|c| c == '*')
                || trimmed.chars().all(|c| c == '_'))
        {
            push(out, line_start, line_end, TokenKind::Heading);
        }
        // Inline code, links and emphasis on every line.
        let mut p = content_start;
        while p < line_end && !in_fence && !fence_line {
            let c = text[p..].chars().next().unwrap_or('\0');
            if c == '`' {
                let start = p;
                p += 1;
                while p < line_end && bytes[p] != b'`' {
                    p += 1;
                }
                p = (p + 1).min(line_end);
                push(out, start, p, TokenKind::String);
                continue;
            }
            if c == '[' {
                let close_text = text[p + 1..line_end].find(']').map(|i| p + 1 + i);
                if let Some(close) = close_text
                    && close + 1 < line_end
                    && bytes[close + 1] == b'('
                    && let Some(end_paren) = text[close + 2..line_end].find(')')
                {
                    let end = close + 2 + end_paren + 1;
                    push(out, p, close + 1, TokenKind::Link);
                    push(out, close + 2, end - 1, TokenKind::Link);
                    p = end;
                    continue;
                }
            }
            if (c == '*' || c == '_') && p + 1 < line_end && bytes[p + 1] == c as u8 {
                let start = p;
                p += 2;
                while p + 1 < line_end && !(bytes[p] == c as u8 && bytes[p + 1] == c as u8) {
                    p += 1;
                }
                if p + 1 < line_end {
                    p += 2;
                }
                push(out, start, p, TokenKind::Emphasis);
                continue;
            }
            p += c.len_utf8();
        }
        if line_end == text.len() {
            break;
        }
        line_start = line_end + 1;
    }
}

fn list_marker(trimmed: &str) -> Option<(usize, ())> {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+') && bytes[1] == b' ' {
        return Some((2, ()));
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && digits + 1 < bytes.len()
        && matches!(bytes[digits], b'.' | b')')
        && bytes[digits + 1] == b' '
    {
        return Some((digits + 2, ()));
    }
    None
}

fn lex_css(text: &str, out: &mut Vec<TokenSpan>) {
    let mut pos = 0;
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        if starts_with_at(text, pos, "/*") {
            let start = pos;
            pos += 2;
            if let Some(end) = text[pos..].find("*/") {
                pos += end + 2;
            } else {
                pos = len;
            }
            push(out, start, pos, TokenKind::Comment);
            continue;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(text, pos, ch, false);
            push(out, pos, end, TokenKind::String);
            pos = end;
            continue;
        }
        if ch == '#' {
            let start = pos;
            pos += 1;
            while pos < len && text.as_bytes()[pos].is_ascii_hexdigit() {
                pos += 1;
            }
            push(out, start, pos, TokenKind::Number);
            continue;
        }
        if ch == '@' {
            let start = pos;
            pos += 1;
            while pos < len {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if c.is_ascii_alphanumeric() || c == '-' {
                    pos += c.len_utf8();
                } else {
                    break;
                }
            }
            push(out, start, pos, TokenKind::Keyword);
            continue;
        }
        if ch == '!' {
            let start = pos;
            pos += 1;
            if starts_with_at(text, pos, "important") {
                pos += "important".len();
            }
            push(out, start, pos, TokenKind::Keyword);
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.'
                && text[pos + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit()))
        {
            let start = pos;
            pos = scan_number(text, pos);
            while pos < len
                && matches!(
                    text.as_bytes()[pos],
                    b'%' | b'p' | b'x' | b'e' | b'm' | b'r' | b'v' | b'h' | b's' | b'c' | b'd'
                )
            {
                // Consume one known unit suffix only when complete.
                let rest = &text[pos..];
                let unit = [
                    "px", "rem", "em", "vh", "vw", "vmin", "vmax", "deg", "ms", "s", "fr", "%",
                ]
                .iter()
                .find(|u| rest.starts_with(**u));
                if let Some(unit) = unit {
                    pos += unit.len();
                }
                break;
            }
            push(out, start, pos, TokenKind::Number);
            continue;
        }
        if is_ident_start(ch) || ch == '-' {
            let start = pos;
            pos += ch.len_utf8();
            while pos < len {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    pos += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..pos];
            let is_property = next_significant(text, pos).is_some_and(|(_, c)| c == ':')
                && previous_brace_context(text, start).is_some();
            let kind = if is_property {
                Some(TokenKind::Property)
            } else if matches!(
                word,
                "inherit"
                    | "initial"
                    | "unset"
                    | "revert"
                    | "none"
                    | "auto"
                    | "block"
                    | "flex"
                    | "grid"
                    | "absolute"
                    | "relative"
                    | "fixed"
                    | "solid"
                    | "bold"
                    | "important"
            ) {
                Some(TokenKind::Keyword)
            } else {
                Some(TokenKind::Tag)
            };
            if let Some(kind) = kind {
                push(out, start, pos, kind);
            }
            continue;
        }
        if matches!(
            ch,
            '{' | '}' | '(' | ')' | '[' | ']' | ':' | ';' | ',' | '>'
        ) {
            push(out, pos, pos + 1, TokenKind::Punctuation);
        } else if matches!(ch, '.' | '*' | '=' | '+' | '~' | '|' | '^' | '$') {
            push(out, pos, pos + 1, TokenKind::Operator);
        }
        pos += ch.len_utf8();
    }
}

fn previous_brace_context(text: &str, pos: usize) -> Option<char> {
    // A property is an identifier followed by `:` inside a declaration
    // block. Find the last `{`, `}`, or `;` before `pos`.
    text[..pos]
        .chars()
        .rev()
        .find(|c| matches!(c, '{' | '}' | ';'))
}

fn lex_html(text: &str, out: &mut Vec<TokenSpan>) {
    let mut pos = 0;
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if ch == '<' {
            if starts_with_at(text, pos, "<!--") {
                let start = pos;
                pos += 4;
                if let Some(end) = text[pos..].find("-->") {
                    pos += end + 3;
                } else {
                    pos = len;
                }
                push(out, start, pos, TokenKind::Comment);
                continue;
            }
            let start = pos;
            pos += 1;
            let closing = text[pos..].starts_with('/');
            if closing {
                pos += 1;
            }
            let name_start = pos;
            while pos < len {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':') {
                    pos += c.len_utf8();
                } else {
                    break;
                }
            }
            let name = &text[name_start..pos];
            let is_doctype = name.eq_ignore_ascii_case("!doctype");
            if is_doctype {
                while pos < len && text.as_bytes()[pos] != b'>' {
                    pos += 1;
                }
                pos = (pos + 1).min(len);
                push(out, start, pos, TokenKind::Tag);
                continue;
            }
            if pos > start + usize::from(closing) {
                push(out, start, name_start, TokenKind::Operator);
                push(out, name_start, pos, TokenKind::Tag);
            }
            // Attributes until the tag closes.
            while pos < len && text.as_bytes()[pos] != b'>' {
                let c = text[pos..].chars().next().unwrap_or('\0');
                if c.is_whitespace() || c == '/' {
                    pos += c.len_utf8();
                } else if c == '"' || c == '\'' {
                    let end = scan_quoted(text, pos, c, false);
                    push(out, pos, end, TokenKind::String);
                    pos = end;
                } else if c == '=' {
                    push(out, pos, pos + 1, TokenKind::Operator);
                    pos += 1;
                } else {
                    let attr_start = pos;
                    while pos < len {
                        let n = text[pos..].chars().next().unwrap_or('\0');
                        if n.is_whitespace() || matches!(n, '=' | '>' | '/' | '"' | '\'') {
                            break;
                        }
                        pos += n.len_utf8();
                    }
                    push(out, attr_start, pos, TokenKind::Attribute);
                }
            }
            if pos < len && text.as_bytes()[pos] == b'>' {
                push(out, pos, pos + 1, TokenKind::Operator);
                pos += 1;
            }
            continue;
        }
        if ch == '&' {
            let start = pos;
            if let Some(semi) = text[pos..].find(';').filter(|i| *i <= 10) {
                pos += semi + 1;
                push(out, start, pos, TokenKind::Constant);
                continue;
            }
        }
        pos += ch.len_utf8();
    }
}

fn lex_makefile(text: &str, out: &mut Vec<TokenSpan>) {
    let mut line_start = 0usize;
    let bytes = text.as_bytes();
    while line_start <= text.len() {
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |i| line_start + i);
        let mut pos = line_start;
        while pos < line_end && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= line_end {
            if line_end == text.len() {
                break;
            }
            line_start = line_end + 1;
            continue;
        }
        if bytes[pos] == b'#' {
            push(out, pos, line_end, TokenKind::Comment);
            line_start = line_end + 1;
            if line_end == text.len() {
                break;
            }
            continue;
        }
        // A target line has `:` not inside a variable assignment and before `=`.
        let mut colon = None;
        let mut equal = None;
        let mut p = pos;
        while p < line_end {
            if bytes[p] == b'#' {
                break;
            }
            if bytes[p] == b':' && colon.is_none() {
                // Ignore := assignments as target separators.
                if p + 1 < line_end && bytes[p + 1] == b'=' {
                    equal.get_or_insert(p);
                } else {
                    colon = Some(p);
                    break;
                }
            } else if bytes[p] == b'=' && colon.is_none() {
                equal = Some(p);
                break;
            }
            p += 1;
        }
        let value_start;
        if let Some(c) = colon {
            let trimmed = text[pos..c].trim_end();
            push(out, pos, pos + trimmed.len(), TokenKind::Heading);
            push(out, c, c + 1, TokenKind::Operator);
            value_start = c + 1;
        } else if let Some(eq) = equal {
            let trimmed = text[pos..eq].trim_end();
            push(out, pos, pos + trimmed.len(), TokenKind::Property);
            push(out, eq, eq + 1, TokenKind::Operator);
            value_start = eq + 1;
        } else {
            value_start = pos;
        }
        // Variables and comments in the rest of the line.
        let mut p = value_start;
        while p < line_end {
            let c = text[p..].chars().next().unwrap_or('\0');
            if c == '#' {
                // A comment unless it is inside a variable reference.
                push(out, p, line_end, TokenKind::Comment);
                break;
            }
            if c == '$' && p + 1 < line_end && matches!(bytes[p + 1], b'(' | b'{') {
                let open = bytes[p + 1];
                let close = if open == b'(' { b')' } else { b'}' };
                let start = p;
                p += 2;
                while p < line_end && bytes[p] != close {
                    p += 1;
                }
                p = (p + 1).min(line_end);
                push(out, start, p, TokenKind::Variable);
                continue;
            }
            if c == '"' || c == '\'' {
                let end = scan_quoted(text, p, c, false).min(line_end);
                push(out, p, end, TokenKind::String);
                p = end;
                continue;
            }
            p += c.len_utf8();
        }
        if line_end == text.len() {
            break;
        }
        line_start = line_end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(language: Language, text: &str) -> Vec<(TokenKind, &str)> {
        tokenize(language, text)
            .into_iter()
            .map(|span| (span.kind, &text[span.start..span.end]))
            .collect()
    }

    fn assert_spans_valid(language: Language, text: &str) {
        let spans = tokenize(language, text);
        let mut end = 0;
        for span in &spans {
            assert!(span.start >= end, "overlap in {language:?}: {spans:?}");
            assert!(span.end > span.start);
            assert!(text.is_char_boundary(span.start));
            assert!(text.is_char_boundary(span.end));
            end = span.end;
        }
    }

    #[test]
    fn detects_languages_by_name_and_shebang() {
        assert_eq!(Language::detect(Path::new("main.rs")), Language::Rust);
        assert_eq!(Language::detect(Path::new("NOTES.MD")), Language::Markdown);
        assert_eq!(Language::detect(Path::new("Makefile")), Language::Makefile);
        assert_eq!(
            Language::detect(Path::new("app.desktop")),
            Language::Desktop
        );
        assert_eq!(
            Language::detect_for_file(Path::new("script"), "#!/usr/bin/env python3\nprint(1)"),
            Language::Python
        );
        assert_eq!(
            Language::detect(Path::new("notes.unknown")),
            Language::PlainText
        );
    }

    #[test]
    fn rust_highlights_keywords_strings_and_nested_comments() {
        let text = "fn main() {\n    /* outer /* inner */ done */\n    let s = r#\"hello\"#;\n    let n = 42u32;\n    // tail\n}\n";
        assert_spans_valid(Language::Rust, text);
        let spans = kinds(Language::Rust, text);
        assert!(spans.contains(&(TokenKind::Keyword, "fn")));
        assert!(spans.contains(&(TokenKind::Function, "main")));
        assert!(spans.contains(&(TokenKind::String, "r#\"hello\"#")));
        assert!(spans.contains(&(TokenKind::Number, "42u32")));
        assert!(spans.contains(&(TokenKind::Comment, "/* outer /* inner */ done */")));
        assert!(spans.contains(&(TokenKind::Comment, "// tail")));
    }

    #[test]
    fn python_triple_strings_and_comments() {
        let text = "def greet(name):\n    \"\"\"A long\n    docstring\"\"\"\n    # say hi\n    return f\"hi {name}\"\n";
        assert_spans_valid(Language::Python, text);
        let spans = kinds(Language::Python, text);
        assert!(spans.contains(&(TokenKind::Keyword, "def")));
        assert!(spans.contains(&(TokenKind::Function, "greet")));
        assert!(
            spans
                .iter()
                .any(|(k, s)| *k == TokenKind::String && s.starts_with("\"\"\"A long"))
        );
        assert!(spans.contains(&(TokenKind::Comment, "# say hi")));
    }

    #[test]
    fn json_keys_are_properties() {
        let text = "{\n  \"name\": \"denial\",\n  \"count\": 3,\n  \"ok\": true\n}";
        assert_spans_valid(Language::Json, text);
        let spans = kinds(Language::Json, text);
        assert!(spans.contains(&(TokenKind::Property, "\"name\"")));
        assert!(spans.contains(&(TokenKind::String, "\"denial\"")));
        assert!(spans.contains(&(TokenKind::Number, "3")));
        assert!(spans.contains(&(TokenKind::Constant, "true")));
        assert!(
            !spans
                .iter()
                .any(|(k, s)| *k == TokenKind::Property && *s == "\"denial\"")
        );
    }

    #[test]
    fn config_and_markdown_highlight() {
        let toml = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n# note\n";
        let spans = kinds(Language::Toml, toml);
        assert!(spans.contains(&(TokenKind::Heading, "[package]")));
        assert!(spans.contains(&(TokenKind::Property, "name")));
        assert!(spans.contains(&(TokenKind::String, "\"demo\"")));
        assert!(spans.contains(&(TokenKind::Comment, "# note")));
        assert_spans_valid(Language::Toml, toml);

        let md = "# Title\n\n- item with `code` and **bold**\n[link](https://example.com)\n```rust\nfn main() {}\n```\n";
        let spans = kinds(Language::Markdown, md);
        assert!(spans.contains(&(TokenKind::Heading, "# Title")));
        assert!(spans.contains(&(TokenKind::String, "`code`")));
        assert!(spans.contains(&(TokenKind::Emphasis, "**bold**")));
        assert!(spans.contains(&(TokenKind::String, "fn main() {}")));
        assert_spans_valid(Language::Markdown, md);
    }

    #[test]
    fn html_css_shell_and_makefile_cover_their_syntax() {
        let html = "<!-- hi -->\n<div class=\"box\" id='x'>text &amp;</div>";
        let spans = kinds(Language::Html, html);
        assert!(spans.contains(&(TokenKind::Comment, "<!-- hi -->")));
        assert!(spans.contains(&(TokenKind::Tag, "div")));
        assert!(spans.contains(&(TokenKind::Attribute, "class")));
        assert!(spans.contains(&(TokenKind::String, "\"box\"")));
        assert_spans_valid(Language::Html, html);

        let css = "/* theme */\n.card { color: #ffeeaa; padding: 4px 8px; }\n";
        let spans = kinds(Language::Css, css);
        assert!(spans.contains(&(TokenKind::Comment, "/* theme */")));
        assert!(spans.contains(&(TokenKind::Property, "color")));
        assert!(spans.contains(&(TokenKind::Number, "#ffeeaa")));
        assert!(spans.contains(&(TokenKind::Number, "4px")));
        assert_spans_valid(Language::Css, css);

        let shell = "#!/bin/sh\n# greet\nname=\"denial\"\necho \"hello $name\"\n";
        let spans = kinds(Language::Shell, shell);
        assert!(spans.contains(&(TokenKind::Comment, "# greet")));
        assert!(spans.contains(&(TokenKind::Variable, "$name")));
        assert_spans_valid(Language::Shell, shell);

        let mk = "# build\nall: main.o\n\tcc -o app main.o\n";
        let spans = kinds(Language::Makefile, mk);
        assert!(spans.contains(&(TokenKind::Comment, "# build")));
        assert!(spans.contains(&(TokenKind::Heading, "all")));
        assert_spans_valid(Language::Makefile, mk);
    }

    #[test]
    fn no_spans_split_utf8() {
        let text = "// héllo 世界\nlet café = \"naïve 日本語\";\n";
        assert_spans_valid(Language::Rust, text);
        for language in Language::ALL {
            assert_spans_valid(language, text);
        }
    }
}
