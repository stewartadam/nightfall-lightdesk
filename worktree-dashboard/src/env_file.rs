// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Reads a worktree's `.env`, the contract between the `wt` hooks that write it
//! and the dashboard that reads ports and settings from it.

use std::collections::{HashMap, HashSet};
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

/// Parses dotenv text and expands references (see [`read`]). A reference to
/// another key in the file expands that key's value first, wherever it is in
/// the file, so `A=${B}/x` followed by `B=${HOME}/y` gives `A` the expanded
/// path. In a reference loop, the name that closes the loop expands to its
/// inherited value, starting from the key set first in the file.
pub fn parse(text: &str, inherited: &HashMap<String, String>) -> HashMap<String, String> {
    let entries = parse_raw(text);
    let keys: Vec<String> = entries.iter().map(|(key, _)| key.clone()).collect();
    let raw: HashMap<String, RawValue> = entries.into_iter().collect();
    let mut resolver = Resolver {
        raw: &raw,
        inherited,
        resolved: HashMap::with_capacity(raw.len()),
        visiting: HashSet::new(),
    };
    // File order keeps the result of a reference loop the same on every run.
    for key in &keys {
        resolver.resolve(key);
    }
    resolver.resolved
}

/// Expands file values on demand, remembering each result.
struct Resolver<'a> {
    raw: &'a HashMap<String, RawValue>,
    inherited: &'a HashMap<String, String>,
    resolved: HashMap<String, String>,
    /// Keys being expanded, to stop reference loops.
    visiting: HashSet<String>,
}

impl Resolver<'_> {
    /// Returns the expanded value of a file key, or `None` when the file
    /// doesn't set it or it is already being expanded higher up.
    fn resolve(&mut self, key: &str) -> Option<String> {
        if let Some(value) = self.resolved.get(key) {
            return Some(value.clone());
        }
        let raw = self.raw.get(key)?;
        if !self.visiting.insert(key.to_owned()) {
            return None;
        }
        let expanded = if raw.expand {
            let mut lookup = |name: &str| self.lookup(key, name);
            expand(&raw.value, &mut lookup)
        } else {
            raw.value.clone()
        };
        self.visiting.remove(key);
        self.resolved.insert(key.to_owned(), expanded.clone());
        Some(expanded)
    }

    /// Looks up `name` while expanding `key`: a key naming itself (such as
    /// `PATH="/extra:${PATH}"`) or a loop sees the inherited value, other file
    /// keys their expanded value, and anything else the inherited environment.
    fn lookup(&mut self, key: &str, name: &str) -> Option<String> {
        if name != key
            && let Some(value) = self.resolve(name)
        {
            return Some(value);
        }
        self.inherited.get(name).cloned()
    }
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
fn expand(value: &str, lookup: &mut dyn FnMut(&str) -> Option<String>) -> String {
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

    /// Checks a worktree `.env` as the setup hook writes it: trailing comments,
    /// a quoted `#`, a reference to a key set later in the file, and `PATH`
    /// extending the inherited value.
    #[test]
    fn expands_references_to_later_keys() {
        let inherited = HashMap::from([
            ("HOME".to_owned(), "/home/dev".to_owned()),
            ("PATH".to_owned(), "/usr/bin".to_owned()),
        ]);
        let text = "NIGHTFALL_PORT=3079 # local backend\nNIGHTFALL_DATA_DIR=\"${WORKTREE_DATA_ROOT}/data #1\"\nWORKTREE_DATA_ROOT=\"${HOME}/worktree\"\nPATH=\"/extra:${PATH}\"\nNIGHTFALL_STARTUP_CMDS=\"fps 10\" # startup\nNIGHTFALL_SAMPLE_DATA=0\n";
        let values = parse(text, &inherited);
        assert_eq!(
            values,
            HashMap::from(
                [
                    ("NIGHTFALL_PORT", "3079"),
                    ("NIGHTFALL_DATA_DIR", "/home/dev/worktree/data #1"),
                    ("WORKTREE_DATA_ROOT", "/home/dev/worktree"),
                    ("PATH", "/extra:/usr/bin"),
                    ("NIGHTFALL_STARTUP_CMDS", "fps 10"),
                    ("NIGHTFALL_SAMPLE_DATA", "0"),
                ]
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
            )
        );
    }

    /// Checks that keys referencing each other in a loop fall back to the
    /// inherited value instead of recursing forever.
    #[test]
    fn stops_reference_loops() {
        let inherited = HashMap::from([("A".to_owned(), "outer".to_owned())]);
        let values = parse("A=${B}\nB=${A}\n", &inherited);
        assert_eq!(values["A"], "outer");
        assert_eq!(values["B"], "outer");
    }
}
