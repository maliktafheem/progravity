//! What Gemini may leave to the app in a tool call's arguments, and what it hears about the rest:
//! which argument is wrong and what the tool takes. A wrong argument is never ignored without a word.
use serde_json::{json, Value};

/// None for an unknown tool, and for the ones the user answers: their cards show the arguments as sent.
fn schema(tool: &str) -> Option<Value> {
    if crate::chat::interaction::TOOLS.contains(&tool) {
        return None;
    }
    let mut list = if crate::agents::TOOLS.contains(&tool) { crate::agents::definitions() } else { super::list() };
    list.as_array_mut()?.iter_mut().find(|t| t["name"] == tool).map(|t| t["inputSchema"].take())
}

/// The same call with whole numbers as numbers (Gemini sends `"200"` and `200.0` too) and without
/// optional arguments that are null. Applied before anything reads, shows or approves the call.
pub(crate) fn tidy(tool: &str, mut args: Value) -> Value {
    if let Some(schema) = schema(tool) {
        tidy_value(&schema, &mut args);
    }
    args
}

fn tidy_value(schema: &Value, value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let required = |name: &str| schema["required"].as_array().is_some_and(|list| list.iter().any(|r| r == name));
            fields.retain(|name, value| !value.is_null() || schema["properties"].get(name).is_none() || required(name));
            for (name, value) in fields {
                if let Some(schema) = schema["properties"].get(name) { tidy_value(schema, value); }
            }
        }
        Value::Array(items) => for item in items { tidy_value(&schema["items"], item); },
        Value::String(text) if schema["type"] == "integer" => {
            if let Ok(number) = text.trim().parse::<u64>() { *value = json!(number); }
        }
        Value::Number(number) if schema["type"] == "integer" => {
            // Every whole number up to 2^53 has its own exact f64.
            if let Some(whole) = number.as_f64().filter(|n| number.is_f64() && n.fract() == 0.0 && (0.0..=9_007_199_254_740_992.0).contains(n)) {
                *value = json!(whole as u64);
            }
        }
        _ => {}
    }
}

/// Refuses a call with an argument its tool does not have, or of another type. Questions and plans
/// check their own.
pub(crate) fn check(tool: &str, args: &Value) -> Result<(), String> {
    if tool == "edit_file" {
        return super::changes::asked(args).map(drop);
    }
    if tool == "write_file" {
        match (args.get("content"), args.get("write_id")) {
            (None, None) => return Err("content is missing.".into()),
            (Some(_), Some(_)) => return Err("Send either content or write_id.".into()),
            _ => {}
        }
    }
    let Some(schema) = schema(tool) else { return Ok(()) };
    let args = args.as_object().ok_or("The arguments must be an object.")?;
    let none = serde_json::Map::new();
    let fields = schema["properties"].as_object().unwrap_or(&none);
    for (name, value) in args {
        let Some(field) = fields.get(name) else {
            if fields.is_empty() { return Err(format!("{tool} takes no arguments.")); }
            let names: Vec<_> = fields.keys().map(String::as_str).collect();
            return Err(format!("Unknown argument {}. {tool} takes {}.", short(name), names.join(", ")));
        };
        let (fits, wanted) = match field["type"].as_str() {
            Some("integer") => (value.is_u64(), "a whole number"),
            Some("number") => (value.is_number(), "a number"),
            Some("boolean") => (value.is_boolean(), "true or false"),
            Some("array") => (value.is_array(), "a list"),
            Some("object") => (value.is_object(), "an object"),
            _ => (value.is_string(), "text"),
        };
        if !fits { return Err(format!("{name} must be {wanted}.")); }
    }
    for name in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !args.contains_key(name) { return Err(format!("{name} is missing.")); }
    }
    Ok(())
}

fn short(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_argument_is_named_with_what_the_tool_takes() {
        let error = |tool: &str, args: Value| check(tool, &args).unwrap_err();
        let unknown = error("grep_search", json!({ "pattern": "x", "path": "src" }));
        assert!(unknown.starts_with("Unknown argument path. grep_search takes ") && unknown.contains("dir_path"), "{unknown}");
        assert_eq!(error("list_actions", json!({ "all": true })), "list_actions takes no arguments.");
        assert_eq!(error("read_file", json!({ "path": "a", "start_line": "ten" })), "start_line must be a whole number.");
        assert_eq!(error("read_file", json!({ "path": "a", "end_line": -1 })), "end_line must be a whole number.");
        assert_eq!(error("exec_command", json!({ "cmd": "x", "keep_running": "yes" })), "keep_running must be true or false.");
        assert_eq!(error("read_many_files", json!({ "include": "a.txt" })), "include must be a list.");
        assert_eq!(error("write_file", json!({ "path": "a" })), "content is missing.");
        assert_eq!(error("edit_file", json!({ "path": "a", "new_string": "b" })), "old_string must be a nonempty string.");
        assert!(check("read_file", &json!({ "path": "a", "context_folder": "docs" })).is_ok());
        assert!(check("ask_user", &json!({ "questions": 1 })).is_ok(), "a question explains its own errors");
    }

    #[test]
    fn whole_numbers_arrive_as_text_and_empty_options_as_null() {
        let tidied = tidy("read_file", json!({ "path": "200", "start_line": " 200", "end_line": 210.0 }));
        assert_eq!(tidied, json!({ "path": "200", "start_line": 200, "end_line": 210 }));
        let nested = tidy("read_many_files", json!({ "files": [{ "path": "7", "start_line": "3", "end_line": null }], "include": null }));
        assert_eq!(nested, json!({ "files": [{ "path": "7", "start_line": 3 }] }));
        assert_eq!(tidy("wait_agent", json!({ "timeout_ms": "5000" })), json!({ "timeout_ms": 5000 }));
        // Nothing is guessed, and another server's arguments are its own.
        for (tool, args) in [
            ("read_file", json!({ "path": null, "start_line": "2.5", "line": null })),
            ("mcp_call", json!({ "server": "s", "tool": "t", "arguments": { "n": "1", "x": null } })),
            ("ask_user", json!({ "key": null, "questions": "1" })),
            ("unknown", json!({ "n": "1" })),
        ] {
            assert_eq!(tidy(tool, args.clone()), args, "{tool}");
        }
    }

    #[test]
    fn every_schema_uses_types_the_check_knows() {
        let (project, agents) = (super::super::list(), crate::agents::definitions());
        for tool in project.as_array().unwrap().iter().chain(agents.as_array().unwrap()) {
            for (name, field) in tool["inputSchema"]["properties"].as_object().unwrap() {
                assert!(["string", "integer", "number", "boolean", "array", "object"].iter().any(|t| field["type"] == *t), "{}: {name}", tool["name"]);
            }
        }
    }
}
