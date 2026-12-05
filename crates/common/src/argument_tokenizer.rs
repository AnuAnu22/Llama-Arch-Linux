//! Splits a raw, command-line-style string into argv tokens.
//!
//! Whitespace (spaces, tabs, newlines) separates tokens; double and single
//! quotes group a value that contains whitespace, and a backslash inside double
//! quotes escapes a quote or another backslash. This is the parser behind the
//! user-editable "custom serve arguments" setting, so the text a user types (or
//! pastes from the llama.cpp docs) becomes the exact tokens the server receives
//! — no shell, no re-quoting, no surprises.

use std::fmt;

/// An unterminated quote was found while tokenizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenizeError {
    /// The quote character that was left open.
    pub quote: char,
}

impl fmt::Display for TokenizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unterminated {} quote in the argument list", self.quote)
    }
}

impl std::error::Error for TokenizeError {}

/// Tokenizes `text`. Blank input yields an empty list. Returns
/// [`TokenizeError`] when a quote is left open — callers surface that as a
/// validation error instead of launching.
pub fn tokenize(text: &str) -> Result<Vec<String>, TokenizeError> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_current = false;
    let mut index = 0;

    while index < chars.len() {
        let c = chars[index];
        if c.is_whitespace() {
            if has_current {
                tokens.push(std::mem::take(&mut current));
                has_current = false;
            }
            index += 1;
            continue;
        }

        has_current = true;
        if c == '"' || c == '\'' {
            index = read_quoted(&chars, index, c, &mut current)? + 1;
            continue;
        }

        current.push(c);
        index += 1;
    }

    if has_current {
        tokens.push(current);
    }
    Ok(tokens)
}

/// Reads a quoted segment starting at `start` (the opening quote) and appends
/// its contents to `into`. Double quotes honor backslash escapes for `"` and
/// `\`; single quotes are literal. Returns the index of the closing quote.
fn read_quoted(
    chars: &[char],
    start: usize,
    quote: char,
    into: &mut String,
) -> Result<usize, TokenizeError> {
    let mut index = start + 1;
    while index < chars.len() {
        let c = chars[index];
        if quote == '"' && c == '\\' && index + 1 < chars.len() {
            let next = chars[index + 1];
            if next == '"' || next == '\\' {
                into.push(next);
                index += 2;
                continue;
            }
            // A backslash before anything else is literal (Windows paths).
            into.push(c);
            index += 1;
            continue;
        }

        if c == quote {
            return Ok(index);
        }
        into.push(c);
        index += 1;
    }

    Err(TokenizeError { quote })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str) -> Vec<String> {
        tokenize(text).expect("tokenize should succeed")
    }

    #[test]
    fn blank_input_yields_no_tokens() {
        assert!(t("").is_empty());
        assert!(t("   ").is_empty());
        assert!(t("\r\n\t ").is_empty());
    }

    #[test]
    fn splits_on_whitespace() {
        assert_eq!(
            t("--threads 4 --flash-attn"),
            ["--threads", "4", "--flash-attn"]
        );
    }

    #[test]
    fn newlines_are_just_whitespace() {
        assert_eq!(
            t("--threads 4\r\n--flash-attn\n"),
            ["--threads", "4", "--flash-attn"]
        );
    }

    #[test]
    fn keeps_quoted_value_as_one_token() {
        assert_eq!(t("--alias \"My Fine Model\""), ["--alias", "My Fine Model"]);
    }

    #[test]
    fn single_quotes_are_literal() {
        assert_eq!(
            t("--alias 'C:\\path with spaces'"),
            ["--alias", "C:\\path with spaces"]
        );
    }

    #[test]
    fn escaped_quote_inside_double_quotes() {
        assert_eq!(t("--alias \"say \\\"hi\\\"\""), ["--alias", "say \"hi\""]);
    }

    #[test]
    fn backslash_before_other_chars_is_literal() {
        assert_eq!(
            t("--model \"C:\\models\\file.gguf\""),
            ["--model", "C:\\models\\file.gguf"]
        );
    }

    #[test]
    fn escaped_backslash_inside_double_quotes() {
        assert_eq!(t("\"a\\\\b\""), ["a\\b"]);
    }

    #[test]
    fn equals_form_stays_one_token() {
        assert_eq!(t("--foo=bar"), ["--foo=bar"]);
    }

    #[test]
    fn adjacent_quoted_and_unquoted_text_join() {
        assert_eq!(t("foo\"bar baz\"qux"), ["foobar bazqux"]);
    }

    #[test]
    fn open_double_quote_is_an_error() {
        assert_eq!(
            tokenize("--alias \"My Model"),
            Err(TokenizeError { quote: '"' })
        );
    }

    #[test]
    fn open_single_quote_is_an_error() {
        assert_eq!(
            tokenize("--alias 'My Model"),
            Err(TokenizeError { quote: '\'' })
        );
    }

    #[test]
    fn unicode_is_preserved() {
        assert_eq!(t("--alias \"模型 一\""), ["--alias", "模型 一"]);
    }
}
