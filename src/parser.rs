use serde_json::{json, Value};

use crate::config::ParserDefinition;

pub fn parse_output(parser: &ParserDefinition, stdout: &str) -> anyhow::Result<Value> {
    match parser {
        ParserDefinition::Raw => Ok(json!({ "type": "raw", "text": stdout })),
        ParserDefinition::Json => Ok(serde_json::from_str(stdout)?),
        ParserDefinition::Lines => Ok(json!({
            "type": "lines",
            "items": stdout.lines().map(str::to_string).collect::<Vec<_>>()
        })),
        ParserDefinition::Regex { pattern } => {
            let re = regex::Regex::new(pattern)?;
            let mut rows = Vec::new();
            for caps in re.captures_iter(stdout) {
                let mut row = serde_json::Map::new();
                for name in re.capture_names().flatten() {
                    if let Some(value) = caps.name(name) {
                        row.insert(name.to_string(), json!(value.as_str()));
                    }
                }
                rows.push(Value::Object(row));
            }
            Ok(json!({ "type": "regex", "items": rows }))
        }
        ParserDefinition::Table => Ok(parse_table(stdout)),
    }
}

fn parse_table(stdout: &str) -> Value {
    let lines = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            !line
                .chars()
                .all(|c| c == '-' || c == '+' || c == '|' || c.is_whitespace())
        })
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return json!({ "type": "table", "columns": [], "rows": [] });
    }

    let split = |line: &str| -> Vec<String> {
        if line.contains('|') {
            line.split('|')
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .map(str::to_string)
                .collect()
        } else {
            line.split_whitespace().map(str::to_string).collect()
        }
    };

    let columns = split(lines[0]);
    let mut rows = Vec::new();
    for line in lines.iter().skip(1) {
        let cells = split(line);
        let mut row = serde_json::Map::new();
        for (idx, column) in columns.iter().enumerate() {
            row.insert(
                column.clone(),
                json!(cells.get(idx).cloned().unwrap_or_default()),
            );
        }
        rows.push(Value::Object(row));
    }
    json!({ "type": "table", "columns": columns, "rows": rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines() {
        let parsed = parse_output(&ParserDefinition::Lines, "a\nb\n").unwrap();
        assert_eq!(parsed["items"][0], "a");
    }

    #[test]
    fn parses_named_regex() {
        let parsed = parse_output(
            &ParserDefinition::Regex {
                pattern: r"name=(?<name>\w+)".into(),
            },
            "name=api",
        )
        .unwrap();
        assert_eq!(parsed["items"][0]["name"], "api");
    }
}
