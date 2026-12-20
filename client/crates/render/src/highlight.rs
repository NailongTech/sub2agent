//! Syntax highlighting, line by line.

use std::str::FromStr;
use std::sync::OnceLock;

use ratatui::style::Style;
use syntect::highlighting::{
    Color, HighlightIterator, HighlightState, Highlighter as Scopes, ScopeSelectors, StyleModifier,
    Theme as ScopeTheme, ThemeItem,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::Theme;
use crate::text::Text;

/// Beyond these sizes code stays plain: the grammars get too slow.
const MAX_LINE: usize = 4 * 1024;
const MAX_BYTES: usize = 256 * 1024;
const MAX_LINES: usize = 5_000;

/// What each scope is. The number travels through syntect as a colour, so
/// that one scope table serves every theme.
const TOKENS: [(&str, u8); 8] = [
    ("comment, punctuation.definition.comment", 1),
    ("string, punctuation.definition.string, markup.inserted", 2),
    ("constant, constant.character.escape", 3),
    (
        "keyword - keyword.operator, storage, keyword.operator.word",
        4,
    ),
    (
        "entity.name.function, support.function, variable.function, markup.heading",
        5,
    ),
    (
        "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, support.type, support.class, storage.type.primitive, storage.type.numeric",
        6,
    ),
    (
        "entity.name.tag, entity.other.attribute-name, support.type.property-name, meta.mapping.key string, variable.annotation, meta.annotation",
        7,
    ),
    ("markup.deleted", 8),
];

fn token_style(token: u8, theme: &Theme) -> Style {
    match token {
        1 => theme.syntax_comment,
        2 => theme.syntax_string,
        3 => theme.syntax_constant,
        4 => theme.syntax_keyword,
        5 => theme.syntax_function,
        6 => theme.syntax_type,
        7 => theme.syntax_attribute,
        8 => theme.removed_sign,
        _ => Style::new(),
    }
}

/// The grammars load on first use; a session without code never pays.
fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn scopes() -> &'static Scopes<'static> {
    static THEME: OnceLock<ScopeTheme> = OnceLock::new();
    static SCOPES: OnceLock<Scopes<'static>> = OnceLock::new();
    SCOPES.get_or_init(|| {
        Scopes::new(THEME.get_or_init(|| {
            let mut theme = ScopeTheme::default();
            theme.settings.foreground = Some(token_color(0));
            for (selectors, token) in TOKENS {
                // A test checks that every selector parses.
                if let Ok(scope) = ScopeSelectors::from_str(selectors) {
                    let style = StyleModifier {
                        foreground: Some(token_color(token)),
                        ..Default::default()
                    };
                    theme.scopes.push(ThemeItem { scope, style });
                }
            }
            theme
        }))
    })
}

fn token_color(token: u8) -> Color {
    Color {
        r: token,
        g: 0,
        b: 0,
        a: 0,
    }
}

/// Loads the grammars now. Call it from a background thread so that the
/// first code block does not wait for them.
pub fn preload() {
    syntaxes();
    scopes();
}

/// Names that the grammars do not know themselves.
fn alias(language: &str) -> &str {
    match language {
        "shell" | "console" | "shellsession" => "bash",
        "jsonc" | "json5" | "jsonl" => "json",
        "jsx" | "mjs" | "cjs" => "js",
        "golang" => "go",
        other => other,
    }
}

/// Highlights the lines of one piece of code, in order.
#[derive(Debug, Clone)]
pub(crate) struct Highlighter {
    /// `None` for plain text.
    state: Option<(ParseState, HighlightState)>,
    bytes: usize,
    lines: usize,
}

impl Highlighter {
    /// For the language of a Markdown fence, such as `rust` or `sh`.
    pub fn for_language(language: &str, theme: &Theme) -> Self {
        let language = alias(language);
        Self::new(
            theme,
            || syntaxes().find_syntax_by_token(language),
            language,
        )
    }

    /// For the file at `path`, judged by its name.
    pub fn for_path(path: &str, theme: &Theme) -> Self {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let extension = name.rsplit('.').next().unwrap_or(name);
        let extension = alias(extension);
        let find = || {
            syntaxes()
                .find_syntax_by_extension(name)
                .or_else(|| syntaxes().find_syntax_by_extension(extension))
        };
        Self::new(theme, find, name)
    }

    fn new(
        theme: &Theme,
        find: impl FnOnce() -> Option<&'static SyntaxReference>,
        name: &str,
    ) -> Self {
        let plain = !theme.color || matches!(name, "" | "text" | "txt" | "plain" | "plaintext");
        let syntax = if plain { None } else { find() };
        Self {
            state: syntax.map(|syntax| {
                (
                    ParseState::new(syntax),
                    HighlightState::new(scopes(), ScopeStack::new()),
                )
            }),
            bytes: 0,
            lines: 0,
        }
    }

    /// Appends the next line, given without its line end, to `out`.
    pub fn line(&mut self, line: &str, theme: &Theme, out: &mut Text) {
        self.bytes += line.len() + 1;
        self.lines += 1;
        if self.bytes > MAX_BYTES || self.lines > MAX_LINES {
            self.state = None;
        }
        let Some((parser, state)) = &mut self.state else {
            out.push(line, Style::new());
            return;
        };
        if line.len() > MAX_LINE {
            out.push(line, Style::new());
            return;
        }
        let with_end = format!("{line}\n");
        let Ok(ops) = parser.parse_line(&with_end, syntaxes()) else {
            self.state = None;
            out.push(line, Style::new());
            return;
        };
        for (style, text) in HighlightIterator::new(state, &ops, &with_end, scopes()) {
            let text = text.trim_end_matches('\n');
            if !text.is_empty() {
                out.push(text, token_style(style.foreground.r, theme));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_selector_parses() {
        for (selectors, _) in TOKENS {
            assert!(ScopeSelectors::from_str(selectors).is_ok(), "{selectors}");
        }
    }

    #[test]
    fn knows_the_usual_languages() {
        let theme = Theme::dark();
        for language in [
            "rust",
            "rs",
            "go",
            "golang",
            "python",
            "py",
            "js",
            "javascript",
            "ts",
            "typescript",
            "tsx",
            "jsx",
            "json",
            "jsonc",
            "toml",
            "yaml",
            "yml",
            "bash",
            "sh",
            "shell",
            "zsh",
            "console",
            "html",
            "css",
            "sql",
            "c",
            "cpp",
            "java",
            "kotlin",
            "swift",
            "dockerfile",
            "makefile",
            "diff",
            "markdown",
            "md",
            "lua",
            "ruby",
        ] {
            let found = Highlighter::for_language(language, &theme).state.is_some();
            assert!(found, "{language}");
        }
        for path in [
            "src/a.rs",
            "Makefile",
            "C:\\x\\Dockerfile",
            "a.b.ts",
            "Cargo.toml",
            "go.mod",
            ".bashrc",
        ] {
            let found = Highlighter::for_path(path, &theme).state.is_some();
            assert!(found, "{path}");
        }
        assert!(Highlighter::for_path("LICENSE", &theme).state.is_none());
        assert!(
            Highlighter::for_language("nonsense", &theme)
                .state
                .is_none()
        );
    }
}
