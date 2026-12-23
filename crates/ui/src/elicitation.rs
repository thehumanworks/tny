//! Lossless projection of a simple review into the MCP form subset.
//! A capability declaration means the client can ask. It is never an answer.
use anyhow::{Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use tny_ui::{
    document::{Kind, MAX_ANSWER, Node},
    ui::Session,
};

pub fn negotiated(version: &str, capabilities: &Value) -> bool {
    matches!(version, "2025-06-18" | "2025-11-25")
        && capabilities["elicitation"]
            .as_object()
            .is_some_and(|opts| opts.is_empty() || opts.get("form").is_some_and(Value::is_object))
}

pub fn receipt(outcome: Value) -> Value {
    json!({"content":[{"type":"text","text":outcome.to_string()}],"structuredContent":outcome})
}

#[derive(Default)]
struct Schema {
    fields: Map<String, Value>,
    optional: BTreeMap<String, String>,
    context: Vec<String>,
    submits: usize,
}

impl Schema {
    fn visit(&mut self, nodes: &[Node]) -> Option<()> {
        for node in nodes {
            let title = node.attr("label").unwrap_or(&node.text);
            let field = match node.kind {
                Kind::Form | Kind::Stack | Kind::Box | Kind::Row => {
                    if let Some(title) = node.attr("title") {
                        self.context.push(title.into());
                    }
                    self.visit(&node.children)?;
                    continue;
                }
                Kind::Text | Kind::Markdown => {
                    self.context.push(node.text.trim().to_owned());
                    continue;
                }
                Kind::Divider => continue,
                Kind::Progress => {
                    self.context
                        .push(format!("{title} {}%", node.attr("value")?));
                    continue;
                }
                Kind::Button => {
                    match node.attr("action")? {
                        "submit" => {
                            self.submits += 1;
                            self.context.push(format!("Action · {}", node.text));
                        }
                        "cancel" => {}
                        _ => return None,
                    }
                    continue;
                }
                // Do not turn images, live mirrors or conditional information
                // into a static question that a user might misunderstand.
                Kind::Image | Kind::Output | Kind::When | Kind::Option => return None,
                Kind::Check => json!({
                    "title":title, "type":"boolean","default":node.attr("checked").is_some()
                }),
                Kind::Input => {
                    let mut spec = json!({
                        "type":"string","title":title,"maxLength":MAX_ANSWER,
                        "description":"One line, up to 1,024 UTF-8 bytes."
                    });
                    if node.attr("required").is_some() {
                        spec["minLength"] = 1.into();
                    }
                    if let Some(default) = node.attr("value") {
                        spec["default"] = default.into();
                    }
                    spec
                }
                Kind::Slider => {
                    let number = |key| node.attr(key)?.parse::<i32>().ok();
                    json!({"type":"integer","title":title,"minimum":number("min")?,
                        "maximum":number("max")?, "default":number("value")?})
                }
                Kind::Choice => {
                    let mut values = Vec::new();
                    let mut labels = Vec::new();
                    for option in &node.children {
                        values.push(option.attr("value")?);
                        labels.push(option.text.as_str());
                    }
                    // The native control can be cleared. MCP enums cannot be
                    // null, so reserve a distinct visible entry for that state.
                    let mut empty = "No selection".to_owned();
                    while values.contains(&empty.as_str()) || labels.contains(&empty.as_str()) {
                        empty.push('·');
                    }
                    self.optional
                        .insert(node.attr("id")?.to_owned(), empty.clone());
                    values.push(&empty);
                    labels.push(&empty);
                    json!({"type":"string","title":title,"enum":values,"enumNames":labels,
                           "default":node.attr("value").unwrap_or(&empty)})
                }
            };
            self.fields.insert(node.attr("id")?.into(), field);
        }
        Some(())
    }
}

pub struct Question {
    session: Session,
    text: String,
    schema: Schema,
}

impl Question {
    pub fn new(session: Session) -> Self {
        let text = session.transcript(72).join("\n");
        Self {
            session,
            text,
            schema: Schema::default(),
        }
    }

    pub fn preview(&self) -> Value {
        json!({"content":[{"type":"text","text":self.text}],
            "structuredContent":{"status":"preview","text":self.text}})
    }

    pub fn params(&mut self, modern: bool) -> Option<Value> {
        self.schema.visit(self.session.document().nodes())?;
        if self.schema.submits != 1 || self.schema.fields.is_empty() || self.text.len() > 4096 {
            return None;
        }
        let mut params = json!({
            "message":format!("{}\nOnly return data. Never enter secrets.",self.schema.context.join("\n")),
            "requestedSchema":{"type":"object", "properties":self.schema.fields,
                "required":self.schema.fields.keys().collect::<Vec<_>>()}
        });
        if modern {
            params["mode"] = "form".into();
        }
        Some(params)
    }

    /// Take by value so neither a rejected response nor a repeated response
    /// can be accepted under the identity of a completed request.
    pub fn finish(mut self, response: &Value) -> Result<Value> {
        if response.get("error").is_some() {
            return Ok(self.preview());
        }
        let result = &response["result"];
        match result["action"].as_str() {
            Some("accept") => {
                let mut values = result["content"].clone();
                // JSON Schema maxLength counts code points. The document
                // contract also limits encoded bytes regardless of language.
                for (id, spec) in &self.schema.fields {
                    if spec.get("maxLength").is_some()
                        && values[id]
                            .as_str()
                            .is_some_and(|text| text.len() > MAX_ANSWER)
                    {
                        bail!("Field {id} exceeds 1,024 UTF-8 bytes. Request a fresh review.");
                    }
                }
                for (id, empty) in self.schema.optional {
                    ensure!(values[&id].is_string(), "expected an explicit option");
                    if values[&id] == empty {
                        values[&id] = Value::Null;
                    }
                }
                let decision = self.session.answer(&values).map_err(anyhow::Error::msg)?;
                Ok(receipt(json!(decision)))
            }
            Some("decline") => Ok(receipt(json!({"status":"declined"}))),
            Some("cancel") => Ok(receipt(json!({"status":"cancelled"}))),
            _ => bail!("invalid elicitation response"),
        }
    }
}
