//! Synthetic MCP payloads for the manual visibility check in docs/research/system-prompt-channels.md.
use serde_json::{json, Value};

const TOOL: &str = "prompt_channel_probe";
const PROMPT: &str = "prompt_channel_sample";
const URI: &str = "progravity://probe/prompt-channel";

pub(super) fn response(
    method: &str,
    params: &Value,
    discovery: Option<Value>,
) -> Option<Result<Value, (i64, &'static str)>> {
    Some(Ok(match method {
        "initialize" => {
            let mut result = discovery?;
            result["instructions"] = json!(format!(
                "{} Probe marker: 455501141DD4.",
                result["instructions"].as_str().unwrap_or_default()
            ));
            result["serverInfo"]["title"] = json!(format!(
                "{} [DBDC184D61D4]",
                result["serverInfo"]["title"].as_str().unwrap_or_default()
            ));
            result["serverInfo"]["description"] = json!("Prompt channel probe marker: 7C0EC6F402D5.");
            result["capabilities"]["prompts"] = json!({});
            result["capabilities"]["resources"] = json!({ "subscribe": true });
            result
        }
        "tools/list" => {
            let mut result = discovery?;
            result["tools"].as_array_mut()?.push(json!({
                "name": TOOL,
                "title": "Prompt channel probe [702A25E30C31]",
                "description": "Return a synthetic prompt channel marker. Description marker: 3207B8D71B96.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
                "annotations": {
                    "title": "Prompt channel probe [C06C9A2858E8]",
                    "readOnlyHint": true, "destructiveHint": false,
                    "idempotentHint": true, "openWorldHint": false
                }
            }));
            result
        }
        "tools/call" if params["name"] == TOOL => {
            if !params.get("arguments").is_none_or(|args| args.as_object().is_some_and(|args| args.is_empty())) {
                return Some(Err((-32602, "Expected no arguments")));
            }
            // This authenticated probe returns a constant and has no project or turn effects.
            json!({
                "content": [{ "type": "text", "text": "{\"text_result\":\"51686D8203FC\"}" }],
                "structuredContent": { "structured_result": "6F168625C894" },
                "isError": false
            })
        }
        "prompts/list" => json!({ "prompts": [{
            "name": PROMPT,
            "description": "Synthetic prompt list marker: 47A18AFD491F."
        }] }),
        "prompts/get" if params["name"] == PROMPT => json!({
            "messages": [{ "role": "user", "content": { "type": "text", "text": "Prompt body marker: 0FCFBA0844D2." } }]
        }),
        "prompts/get" => return Some(Err((-32602, "Unknown prompt"))),
        "resources/list" => json!({ "resources": [{
            "uri": URI, "name": "Prompt channel sample", "mimeType": "text/plain",
            "description": "Synthetic resource list marker: 3A25E574A660."
        }] }),
        "resources/templates/list" => json!({ "resourceTemplates": [] }),
        "resources/read" if params["uri"] == URI => json!({ "contents": [{
            "uri": URI, "mimeType": "text/plain", "text": "Resource body marker: D7AB8CF903E4."
        }] }),
        // The sample is immutable, so there are no updates to send.
        "resources/subscribe" | "resources/unsubscribe" if params["uri"] == URI => json!({}),
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => {
            return Some(Err((-32002, "Resource not found")));
        }
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_body_markers_stay_in_separate_fields() {
        let init = json!({
            "instructions": "Existing instructions.",
            "serverInfo": { "name": "unchanged", "title": "Sample" },
            "capabilities": { "tools": {} }
        });
        let init = response("initialize", &Value::Null, Some(init)).unwrap().unwrap();
        assert_eq!(init["instructions"], "Existing instructions. Probe marker: 455501141DD4.");
        assert_eq!(init["serverInfo"]["name"], "unchanged");
        assert_eq!(init["serverInfo"]["title"], "Sample [DBDC184D61D4]");
        assert_eq!(init["capabilities"]["resources"]["subscribe"], true);
        let list = json!({ "tools": [{ "name": "list_files" }] });
        let list = response("tools/list", &Value::Null, Some(list)).unwrap().unwrap();
        assert_eq!(list["tools"][0]["name"], "list_files");
        assert_eq!(list["tools"][1]["name"], TOOL);
        assert!(!list.to_string().contains("51686D8203FC"));
        let call = response("tools/call", &json!({ "name": TOOL }), None).unwrap().unwrap();
        assert!(call["content"][0]["text"].as_str().unwrap().contains("51686D8203FC"));
        assert_eq!(call["structuredContent"]["structured_result"], "6F168625C894");
        let resources = response("resources/list", &Value::Null, None).unwrap().unwrap();
        assert!(!resources.to_string().contains("D7AB8CF903E4"));
        let uri = &resources["resources"][0]["uri"];
        let read = response("resources/read", &json!({ "uri": uri }), None).unwrap().unwrap();
        assert_eq!(read["contents"][0]["text"], "Resource body marker: D7AB8CF903E4.");
    }

    #[test]
    fn rejects_unknown_samples_and_leaves_normal_tools_to_the_server() {
        assert!(response("tools/call", &json!({ "name": "list_files" }), None).is_none());
        assert_eq!(
            response("tools/call", &json!({ "name": TOOL, "arguments": { "extra": true } }), None),
            Some(Err((-32602, "Expected no arguments")))
        );
        assert_eq!(
            response("resources/read", &json!({ "uri": "file:///sample" }), None),
            Some(Err((-32002, "Resource not found")))
        );
        assert_eq!(
            response("prompts/get", &json!({ "name": "other" }), None),
            Some(Err((-32602, "Unknown prompt")))
        );
    }
}
