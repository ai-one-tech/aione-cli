//! Skills metadata + download endpoints.
//!
//! Skills are SKILL.md files under `skills/<id>/SKILL.md` in the repo. At
//! build time `build.rs` embeds every matching file into the binary (see
//! `OUT_DIR/embedded_skills.rs`). This module wraps that table and exposes a
//! small frontmatter parser so the web UI can show a human-friendly summary
//! and the raw markdown download.
//!
//! Conventions:
//! - The SKILL.md frontmatter uses standard YAML delimiters (`---`).
//! - Recognized fields: `name`, `description`.
//! - If frontmatter is missing or malformed, fall back to `id` for `name` and an
//!   empty string for `description`; never panic on bad input.

use serde::Serialize;

// `EmbeddedSkill` and `EMBEDDED_SKILLS` are generated at build time by
// `build.rs` and pulled in here via `include!`. We don't redeclare them so
// any change to the schema lives in a single place.
include!(concat!(env!("OUT_DIR"), "/embedded_skills.rs"));

/// Wire representation of a single skill returned by `GET /api/skills`.
#[derive(Debug, Serialize)]
pub struct SkillSummary {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub source_path: String,
}

/// Find a skill by id (case-sensitive, exact match against embedded ids).
pub fn find(id: &str) -> Option<&'static EmbeddedSkill> {
    EMBEDDED_SKILLS.iter().find(|skill| skill.id == id)
}

/// Build the JSON payload returned by `GET /api/skills`.
///
/// Always lists every embedded skill so the UI can render the full set without
/// needing to handle pagination. The list is currently small (one entry per
/// skill shipped with aione-cli).
pub fn list_summaries() -> Vec<SkillSummary> {
    EMBEDDED_SKILLS
        .iter()
        .map(|skill| SkillSummary {
            id: skill.id.to_string(),
            name: frontmatter_name(skill).unwrap_or_else(|| skill.id.to_string()),
            summary: frontmatter_description(skill).unwrap_or_default(),
            source_path: skill.source_path.to_string(),
        })
        .collect()
}

/// Parse the `name:` value from the YAML frontmatter, if present.
fn frontmatter_name(skill: &EmbeddedSkill) -> Option<String> {
    parse_frontmatter(skill.body).and_then(|fm| fm.get("name").cloned())
}

/// Parse the `description:` value from the YAML frontmatter, if present.
///
/// The value may be a YAML scalar (`description: foo`) or a folded block
/// scalar (`description: >` ...). This normalizer flattens both forms into a
/// single trimmed string suitable for UI display.
fn frontmatter_description(skill: &EmbeddedSkill) -> Option<String> {
    let fm = parse_frontmatter(skill.body)?;
    let raw = fm.get("description")?;
    Some(squash_whitespace(raw))
}

/// Extract the leading YAML frontmatter as a flat `key -> value` map.
///
/// We deliberately do **not** pull in a full YAML parser: frontmatter here is
/// always one `key: value` per line with optional folded block scalars
/// (introduced by `>`, `>`, `|+`, `|-`, etc.). Anything more complex falls
/// back to "no frontmatter" and we degrade gracefully.
fn parse_frontmatter(body: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let mut lines = body.lines();
    let first = lines.next()?.trim();
    if first != "---" {
        return None;
    }

    let mut map = std::collections::BTreeMap::new();
    let mut current_key: Option<String> = None;
    let mut current_value = String::new();

    for raw in lines {
        let line = raw;
        let trimmed = line.trim_end();
        if trimmed.trim() == "---" {
            if let Some(key) = current_key.take() {
                map.insert(key, current_value.trim().to_string());
            }
            return Some(map);
        }
        // A folded block scalar continuation line is indented; otherwise it's
        // a new `key: value` line.
        if let Some(stripped) = line.strip_prefix("  ") {
            if current_key.is_some() {
                if !current_value.is_empty() {
                    current_value.push(' ');
                }
                current_value.push_str(stripped.trim());
                continue;
            }
        }
        if let Some((key, value)) = split_kv(line) {
            if let Some(prev_key) = current_key.take() {
                map.insert(prev_key, current_value.trim().to_string());
            }
            let value = value.trim();
            if is_block_scalar_marker(value) {
                current_key = Some(key);
                current_value = String::new();
            } else {
                current_key = Some(key);
                current_value = value.to_string();
            }
        }
    }
    // Unterminated frontmatter — return whatever we collected so far.
    if let Some(key) = current_key.take() {
        map.insert(key, current_value.trim().to_string());
    }
    Some(map)
}

fn split_kv(line: &str) -> Option<(String, &str)> {
    let idx = line.find(':')?;
    let key = line[..idx].trim();
    if key.is_empty() {
        return None;
    }
    let value = &line[idx + 1..];
    Some((key.to_string(), value))
}

fn is_block_scalar_marker(value: &str) -> bool {
    // YAML block-scalar indicators we care about: `>`, `>-`, `>+`, `|`, `|-`, `|+`.
    // Any combination of a leading `>` or `|` followed by an optional `-`/`+` chomp
    // indicator starts a block scalar.
    matches!(value, ">" | ">-" | ">+" | "|" | "|-" | "|+")
}

fn squash_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(body: &'static str) -> EmbeddedSkill {
        EmbeddedSkill {
            id: "demo",
            source_path: "skills/demo/SKILL.md",
            body,
        }
    }

    #[test]
    fn parses_simple_frontmatter() {
        let s = skill("---\nname: hello\ndescription: hi\n---\nbody\n");
        assert_eq!(frontmatter_name(&s).as_deref(), Some("hello"));
        assert_eq!(frontmatter_description(&s).as_deref(), Some("hi"));
    }

    #[test]
    fn parses_folded_description() {
        let body = "---\nname: folded\ndescription: >\n  first line\n  second line\n---\n";
        let s = skill(body);
        assert_eq!(
            frontmatter_description(&s).as_deref(),
            Some("first line second line")
        );
    }

    #[test]
    fn falls_back_when_missing() {
        let s = skill("no frontmatter here\n");
        assert!(frontmatter_name(&s).is_none());
        assert!(frontmatter_description(&s).is_none());
    }
}
