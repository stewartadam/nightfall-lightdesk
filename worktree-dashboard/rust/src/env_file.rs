// SPDX-License-Identifier: MPL-2.0

//! Reads a worktree's `.env`, the contract between the `wt` hooks that write it
//! and the dashboard that reads ports and settings from it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A worktree's parsed `.env`.
#[derive(Debug, Clone, Default)]
pub struct EnvFile {
    pub path: PathBuf,
    pub exists: bool,
    pub values: HashMap<String, String>,
}

/// Reads `<worktree>/.env`, returning empty values when the file is missing.
/// `${VAR}` references expand against the file's other values and the
/// dashboard's environment; a value naming its own key (such as
/// `PATH="/extra:${PATH}"`) sees the inherited value instead of itself.
pub async fn read(worktree: &Path) -> EnvFile {
    let path = worktree.join(".env");
    let Ok(text) = tokio::fs::read_to_string(&path).await else {
        return EnvFile {
            path,
            exists: false,
            values: HashMap::new(),
        };
    };
    let inherited: HashMap<String, String> = std::env::vars().collect();
    EnvFile {
        path,
        exists: true,
        values: parse(&text, &inherited),
    }
}

/// Parses dotenv text and expands references (see [`read`]). Keys expand in
/// file order, so a value can build on an earlier key's expanded value.
pub fn parse(text: &str, inherited: &HashMap<String, String>) -> HashMap<String, String> {
    let raw = parse_raw(text);
    let mut scope = inherited.clone();
    for (key, value) in &raw {
        scope.insert(key.clone(), value.value.clone());
    }
    let mut values = HashMap::with_capacity(raw.len());
    for (key, value) in raw {
        let expanded = if value.expand {
            let lookup = |name: &str| {
                if name == key {
                    inherited.get(name).cloned()
                } else {
                    scope.get(name).cloned()
                }
            };
            expand(&value.value, &lookup)
        } else {
            value.value
        };
        scope.insert(key.clone(), expanded.clone());
        values.insert(key, expanded);
    }
    values
}

/// A value as written, before expansion.
struct RawValue {
    value: String,
    /// Single-quoted values are literal.
    expand: bool,
}

/// Splits dotenv text into keys and unexpanded values, accepting `export`
/// prefixes, quotes, escapes in double quotes, and trailing comments.
fn parse_raw(text: &str) -> Vec<(String, RawValue)> {
    let mut entries: Vec<(String, RawValue)> = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_owned();
        if key.is_empty() {
            continue;
        }
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'' | '`')) => {
                let mut body = rest[1..].to_owned();
                // Quoted values may span lines until the closing quote.
                while !has_closing_quote(&body, quote) {
                    match lines.next() {
                        Some(next) => {
                            body.push('\n');
                            body.push_str(next);
                        }
                        None => break,
                    }
                }
                let end = closing_quote_index(&body, quote).unwrap_or(body.len());
                let inner = &body[..end];
                RawValue {
                    value: if quote == '"' {
                        unescape(inner)
                    } else {
                        inner.to_owned()
                    },
                    expand: quote != '\'',
                }
            }
            _ => {
                let unquoted = rest.split(" #").next().unwrap_or("").trim_end();
                RawValue {
                    value: unquoted.to_owned(),
                    expand: true,
                }
            }
        };
        entries.retain(|(existing, _)| *existing != key);
        entries.push((key, value));
    }
    entries
}

/// Whether `body` contains its closing quote.
fn has_closing_quote(body: &str, quote: char) -> bool {
    closing_quote_index(body, quote).is_some()
}

/// Finds the closing quote, skipping backslash-escaped quotes in double-quoted values.
fn closing_quote_index(body: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (index, ch) in body.char_indices() {
        if quote == '"' && ch == '\\' && !escaped {
            escaped = true;
            continue;
        }
        if ch == quote && !escaped {
            return Some(index);
        }
        escaped = false;
    }
    None
}

/// Resolves `\n`, `\r`, `\t`, `\"` and `\\` in a double-quoted value, keeping `\$`.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            // Left for `expand`, which turns `\$` into a literal dollar sign.
            Some('$') => out.push_str("\\$"),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Expands `$VAR`, `${VAR}` and `${VAR:-default}` in `value`; `\$` stays a
/// literal dollar sign and unknown names expand to nothing.
fn expand(value: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find(['$', '\\']) {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        if let Some(after) = tail.strip_prefix("\\$") {
            out.push('$');
            rest = after;
            continue;
        }
        if let Some(after) = tail.strip_prefix('\\') {
            out.push('\\');
            rest = after;
            continue;
        }
        let after_dollar = &tail[1..];
        if let Some(braced) = after_dollar.strip_prefix('{')
            && let Some(close) = braced.find('}')
        {
            let inner = &braced[..close];
            let (name, default) = match inner.split_once(":-") {
                Some((name, default)) => (name, Some(default)),
                None => (inner, None),
            };
            let found = lookup(name).filter(|value| !value.is_empty() || default.is_none());
            match (found, default) {
                (Some(value), _) => out.push_str(&value),
                (None, Some(default)) => out.push_str(&expand(default, lookup)),
                (None, None) => {}
            }
            rest = &braced[close + 1..];
            continue;
        }
        let name_len = after_dollar
            .char_indices()
            .find(|(_, ch)| !(ch.is_ascii_alphanumeric() || *ch == '_'))
            .map_or(after_dollar.len(), |(index, _)| index);
        if name_len == 0 {
            out.push('$');
        } else if let Some(value) = lookup(&after_dollar[..name_len]) {
            out.push_str(&value);
        }
        rest = &after_dollar[name_len..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks quoting, comments, and that a self-reference reads the inherited value.
    #[test]
    fn parses_and_expands() {
        let inherited = HashMap::from([("PATH".to_owned(), "/usr/bin".to_owned())]);
        let text = "# comment\nexport NIGHTFALL_PORT=3040 # trailing\nPATH=\"/extra:${PATH}\"\nLITERAL='${PATH}'\nURL=http://localhost:${NIGHTFALL_PORT}\nESCAPED=\"a\\nb\"\nFALLBACK=${MISSING:-x}\n";
        let values = parse(text, &inherited);
        assert_eq!(values["NIGHTFALL_PORT"], "3040");
        assert_eq!(values["PATH"], "/extra:/usr/bin");
        assert_eq!(values["LITERAL"], "${PATH}");
        assert_eq!(values["URL"], "http://localhost:3040");
        assert_eq!(values["ESCAPED"], "a\nb");
        assert_eq!(values["FALLBACK"], "x");
    }

    /// Checks that a value builds on an earlier key's expanded value and that
    /// an escaped dollar sign in double quotes stays literal.
    #[test]
    fn chains_references_and_keeps_escaped_dollars() {
        let text = "A=/data\nB=${A}/x\nC=${B}/y\nSECRET=\"pa\\$word\"\n";
        let values = parse(text, &HashMap::new());
        assert_eq!(values["C"], "/data/x/y");
        assert_eq!(values["SECRET"], "pa$word");
    }
}
