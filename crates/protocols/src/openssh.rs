//! OpenSSH configuration shared by profile import and read-only UI suggestions.
use std::collections::{HashMap, HashSet};
/// One `Host` section (or the options before the first one, which apply to
/// every host) of an OpenSSH client config, in file order.
struct OpenSshConfigBlock {
    /// `None` for the leading global section.
    patterns: Option<Vec<String>>,
    options: Vec<(String, String)>,
}

impl OpenSshConfigBlock {
    fn applies_to(&self, alias: &str) -> bool {
        let Some(patterns) = &self.patterns else {
            return true;
        };
        let mut matched = false;
        for pattern in patterns {
            if let Some(negated) = pattern.strip_prefix('!') {
                if openssh_pattern_matches(negated, alias) {
                    return false;
                }
            } else if openssh_pattern_matches(pattern, alias) {
                matched = true;
            }
        }
        matched
    }
}

/// OpenSSH `Host` pattern: `*` and `?` wildcards, case-insensitive.
fn openssh_pattern_matches(pattern: &str, value: &str) -> bool {
    // Iterative wildcard matching avoids recursion on long Host patterns.
    let p: Vec<_> = pattern.to_lowercase().chars().collect();
    let v: Vec<_> = value.to_lowercase().chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < v.len() {
        if p.get(i) == Some(&'*') {
            i += 1;
            star = Some((i, j));
        } else if i < p.len() && (p[i] == '?' || p[i] == v[j]) {
            i += 1;
            j += 1;
        } else if let Some((pos, last)) = star {
            i = pos;
            j = last + 1;
            star = Some((i, j));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn is_openssh_pattern(alias: &str) -> bool {
    alias.contains('*') || alias.contains('?') || alias.starts_with('!')
}

#[derive(Default)]
pub struct OpenSshConfig {
    blocks: Vec<OpenSshConfigBlock>,
}

impl OpenSshConfig {
    pub fn parse(content: &str, warnings: &mut Vec<String>) -> Self {
        let mut blocks = vec![OpenSshConfigBlock {
            patterns: None,
            options: Vec::new(),
        }];
        // Options under `Match` cannot be evaluated here; drop them rather
        // than apply them to every host.
        let mut skipping_match = false;
        for raw_line in content.lines() {
            let fields = words(raw_line);
            let [key, values @ ..] = fields.as_slice() else {
                continue;
            };
            if values.is_empty() {
                continue;
            }
            let value = values.join(" ");
            let key = key.to_ascii_lowercase();
            match key.as_str() {
                "host" => {
                    skipping_match = false;
                    blocks.push(OpenSshConfigBlock {
                        patterns: Some(values.to_vec()),
                        options: Vec::new(),
                    });
                }
                "match" => {
                    skipping_match = true;
                    warnings.push(format!("Skipped Match block: Match {value}"));
                }
                "include" => warnings.push(format!("Include files were not imported: {value}")),
                _ if skipping_match => {}
                _ => blocks
                    .last_mut()
                    .expect("global block")
                    .options
                    .push((key, value.to_string())),
            }
        }
        Self { blocks }
    }

    /// Concrete aliases from `Host` lines, first appearance first.
    pub fn aliases(&self, warnings: &mut Vec<String>) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut aliases = Vec::new();
        for patterns in self
            .blocks
            .iter()
            .filter_map(|block| block.patterns.as_ref())
        {
            for alias in patterns {
                if is_openssh_pattern(alias) {
                    // `Host *` & co. still apply to the concrete hosts below.
                    if alias != "*" {
                        warnings.push(format!("Skipped wildcard Host entry: {alias}"));
                    }
                } else if seen.insert(alias.to_lowercase()) {
                    aliases.push(alias.clone());
                }
            }
        }
        aliases
    }

    /// The options in effect for `alias`, as ssh computes them: every
    /// matching section in file order, the first value of each key winning
    /// (so `Host *` at the end supplies defaults).
    pub fn options_for(&self, alias: &str) -> HashMap<String, String> {
        let mut options = HashMap::new();
        for block in self.blocks.iter().filter(|block| block.applies_to(alias)) {
            for (key, value) in &block.options {
                options.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        options
    }
}

/// Resolve `~` and `%d` (home) in an IdentityFile; other tokens are not
/// supported. Relative paths are taken from the home directory.
pub fn identity_path(value: &str, home: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let value = value.trim().trim_matches('"');
    let home = home?;
    let expanded = if value == "~" {
        home.to_path_buf()
    } else if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("%d/"))
    {
        home.join(rest)
    } else if value.contains('%') || value.starts_with('~') {
        return None;
    } else {
        home.join(value)
    };
    Some(expanded)
}

fn words(line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars
                .peek()
                .is_some_and(|c| matches!(c, ' ' | '#' | '"' | '\'' | '\\')) =>
            {
                if let Some(next) = chars.next() {
                    word.push(next)
                }
            }
            c if quote == Some(c) => quote = None,
            _ if quote.is_some() => word.push(c),
            '"' | '\'' => quote = Some(c),
            '#' if word.is_empty() => break,
            _ if c.is_whitespace()
                || (c == '=' && result.len() <= 1 && (result.is_empty() || word.is_empty())) =>
            {
                if !word.is_empty() {
                    result.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(c),
        }
    }
    if quote.is_some() {
        return vec![];
    }
    if !word.is_empty() {
        result.push(word);
    }
    result
}
