use crate::{
    acp::client::{ClientEvent, ElicitationRequest},
    session_connection::Events,
};
use futures::channel::oneshot;
use serde_json::{Map, Value, json};

pub(crate) async fn elicit(events: &Events, request: Value) -> Value {
    let (respond, answer) = oneshot::channel();
    let cancel = || json!({"action":"cancel","content":null});
    if events.unbounded_send(ClientEvent::Elicitation(ElicitationRequest { request, respond })).is_err() {
        return cancel();
    }
    let mut response = answer.await.unwrap_or_else(|_| cancel());
    if response["action"] != "accept" {
        response["content"] = Value::Null;
    }
    response
}

pub(crate) async fn ask(events: &Events, params: &Value, claude: bool) -> Option<Value> {
    let questions = params["questions"].as_array().filter(|q| !q.is_empty())?;
    let mut properties = Map::new();
    let mut required = Vec::new();
    let mut ids = Vec::new();
    for (i, q) in questions.iter().enumerate() {
        let prompt = q["question"].as_str()?;
        let id = if claude { prompt } else { q["id"].as_str()? };
        let key = format!("q{i:04}");
        let choices = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let label = o["label"].as_str()?;
                Some(json!({"const":label,"title":label,"description":o["description"],"_meta":{"_claude/askUserQuestionOption":{"preview":o["preview"]}}}))
            })
            .collect::<Vec<_>>();
        let mut field = json!({"type":"string","title":prompt,"description":q["header"],"_meta":{"codex":{"isSecret":q["isSecret"]==true}}});
        if !choices.is_empty() && q["isSecret"] != true {
            if q["multiSelect"] == true {
                field["type"] = json!("array");
                field["items"] = json!({"anyOf":choices});
            } else {
                field["oneOf"] = json!(choices);
            }
            if claude || q["isOther"] == true {
                properties.insert(
                    format!("{key}_custom"),
                    json!({"type":"string","_meta":{"_askUserQuestionCustomAnswer":{"questionId":key,"isCustomAnswer":true}}}),
                );
            }
        }
        properties.insert(key.clone(), field);
        required.push(key.clone());
        ids.push((key, id));
    }
    let response =
        elicit(events, json!({"mode":"form","message":"Input requested","requestedSchema":{"type":"object","properties":properties,"required":required}}))
            .await;
    if response["action"] != "accept" {
        return None;
    }
    let content = response["content"].as_object()?;
    let mut answers = Map::new();
    for (key, id) in ids {
        let mut values = match content.get(&key) {
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
            Some(Value::String(value)) => vec![value.as_str()],
            _ => vec![],
        };
        if let Some(other) = content.get(&format!("{key}_custom")).and_then(Value::as_str) {
            values.push(other);
        }
        if values.is_empty() {
            return None;
        }
        answers.insert(id.to_owned(), if claude { json!(values.join(", ")) } else { json!({"answers":values}) });
    }
    Some(Value::Object(answers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, channel::mpsc, executor::block_on};
    #[test]
    fn both_protocols_use_the_existing_form_and_preserve_custom_answers() {
        let params = json!({"questions":[{"id":"q","question":"Database?","multiSelect":true,"options":[{"label":"SQLite"}],"isOther":true}]});
        for claude in [true, false] {
            let (tx, mut rx) = mpsc::unbounded();
            let (reply, ()) = block_on(async {
                futures::join!(ask(&tx, &params, claude), async {
                    let ClientEvent::Elicitation(req) = rx.next().await.unwrap() else { panic!() };
                    let questions = crate::elicitation::questions(&req.request["requestedSchema"]);
                    assert_eq!(questions.len(), 1);
                    req.respond.send(json!({"action":"accept","content":{"q0000":["SQLite"],"q0000_custom":"Other"}})).unwrap();
                })
            });
            assert_eq!(reply.unwrap(), if claude { json!({"Database?":"SQLite, Other"}) } else { json!({"q":{"answers":["SQLite","Other"]}}) });
        }
    }
}
