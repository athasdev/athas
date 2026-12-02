//! A LiteLLM proxy: one OpenAI-compatible endpoint in front of the providers its operator
//! configured. Chat goes through the proxy's `/v1/chat/completions`; `/model/info` says what each
//! model alias is (chat or embedding, its context window, output budget and image support),
//! which a plain `/models` list cannot.

use std::time::Duration;

use serde_json::Value;

use crate::{
    catalog,
    connection::{ModelMeta, RemoteModel},
    http::{self, HttpRequest, ProviderError},
};

/// How long the model list and key checks wait.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// What the proxy reports about one model alias.
#[derive(Clone, Debug, PartialEq)]
pub struct LiteLlmModel {
    pub id: String,
    /// Tokens the model reads at once; 0 when the proxy does not know.
    pub context_window: u64,
    /// Tokens it writes at most; 0 when unknown.
    pub max_output_tokens: u64,
    pub supports_images: Option<bool>,
}

impl LiteLlmModel {
    pub fn meta(&self) -> ModelMeta {
        ModelMeta {
            context_window: self.context_window,
            max_output_tokens: self.max_output_tokens,
            supports_images: self.supports_images,
        }
    }
}

fn headers(api_key: Option<&str>) -> Vec<(String, String)> {
    api_key
        .filter(|key| !key.is_empty())
        .map(|key| vec![("authorization".to_string(), format!("Bearer {key}"))])
        .unwrap_or_default()
}

fn number(info: &Value, keys: &[&str]) -> u64 {
    keys.iter()
        .find_map(|key| info.get(*key).and_then(Value::as_u64))
        .unwrap_or_default()
}

/// The chat models of a `/model/info` answer, one per alias, sorted by name. An alias the proxy
/// load-balances over several deployments is listed once.
pub fn parse_model_info(value: &Value) -> Vec<LiteLlmModel> {
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut models: Vec<LiteLlmModel> = entries
        .iter()
        .filter_map(|entry| {
            let id = entry
                .get("model_name")
                .and_then(Value::as_str)?
                .trim()
                .to_string();
            if id.is_empty() {
                return None;
            }
            let info = entry.get("model_info").cloned().unwrap_or(Value::Null);
            if info.get("mode").and_then(Value::as_str).unwrap_or("chat") != "chat" {
                return None;
            }
            Some(LiteLlmModel {
                id,
                context_window: number(&info, &["max_input_tokens", "max_tokens"]),
                max_output_tokens: number(&info, &["max_output_tokens", "max_tokens"]),
                supports_images: info.get("supports_vision").and_then(Value::as_bool),
            })
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    models
}

/// The models the proxy at `base_url` serves. `/model/info` first; a key that may only call
/// models gets a 401 or 403 there, and an old proxy a 404, so `/v1/models` lists the ids then.
pub async fn discover_models(
    base_url: &str,
    api_key: Option<&str>,
) -> Result<Vec<LiteLlmModel>, ProviderError> {
    let base = catalog::normalize_litellm_base_url(base_url);
    let info = HttpRequest {
        url: format!("{base}/model/info"),
        headers: headers(api_key),
        body: None,
    };
    match http::json_with_timeout(info, TIMEOUT).await {
        Ok((_, value)) => Ok(parse_model_info(&value)),
        Err(error) if matches!(error.status, Some(401 | 403 | 404)) => {
            let list = HttpRequest {
                url: format!("{base}/v1/models"),
                headers: headers(api_key),
                body: None,
            };
            let (_, value) = http::json_with_timeout(list, TIMEOUT).await?;
            let mut models: Vec<LiteLlmModel> = value
                .get("data")
                .and_then(Value::as_array)
                .map(|data| {
                    data.iter()
                        .filter_map(|model| model.get("id").and_then(Value::as_str))
                        .map(|id| LiteLlmModel {
                            id: id.to_string(),
                            context_window: 0,
                            max_output_tokens: 0,
                            supports_images: None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            models.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(models)
        }
        Err(error) => Err(error),
    }
}

/// What the proxy reports about `model`; `None` when it is unreachable or does not list it.
pub async fn model_info(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
) -> Option<LiteLlmModel> {
    discover_models(base_url, api_key)
        .await
        .ok()?
        .into_iter()
        .find(|candidate| candidate.id == model)
}

/// The models for the picker.
pub fn remote_models(models: &[LiteLlmModel]) -> Vec<RemoteModel> {
    models
        .iter()
        .map(|model| RemoteModel {
            id: model.id.clone(),
            name: model.id.clone(),
            context_window: model.context_window,
        })
        .collect()
}

/// Whether the proxy takes `key`: only a refusal (401 or 403) rejects it; `Err` when the proxy
/// could not be reached.
pub async fn validate_key(base_url: &str, key: &str) -> Result<bool, String> {
    let base = catalog::normalize_litellm_base_url(base_url);
    let request = HttpRequest {
        url: format!("{base}/v1/models"),
        headers: headers(Some(key)),
        body: None,
    };
    match http::json_with_timeout(request, TIMEOUT).await {
        Ok(_) => Ok(true),
        Err(error) => match error.status {
            Some(401 | 403) => Ok(false),
            Some(_) => Ok(true),
            None => Err(error.message),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MockResponse, MockServer};
    use futures::executor::block_on;
    use serde_json::json;

    fn model_info_answer() -> Value {
        json!({ "data": [
            { "model_name": "claude-sonnet", "litellm_params": { "model": "anthropic/claude-sonnet-5" }, "model_info": { "mode": "chat", "max_input_tokens": 1_000_000, "max_output_tokens": 128_000, "supports_vision": true, "supports_function_calling": true } },
            { "model_name": "gpt-4.1-mini", "model_info": { "mode": "chat", "max_input_tokens": 1_047_576, "max_output_tokens": 32_768, "supports_vision": true, "supports_function_calling": true } },
            { "model_name": "gpt-4.1-mini", "model_info": { "mode": "chat", "max_input_tokens": 1_047_576, "max_output_tokens": 32_768 } },
            { "model_name": "emb-small", "model_info": { "mode": "embedding", "max_input_tokens": 8191 } },
            { "model_name": "whisper", "model_info": { "mode": "audio_transcription" } },
            { "model_name": "instruct", "model_info": { "mode": "completion" } },
            { "model_name": "local-llama", "model_info": { "max_tokens": 8192, "supports_function_calling": false } },
            { "model_name": "  " }
        ] })
    }

    #[test]
    fn model_info_lists_chat_aliases_with_their_limits() {
        let models = parse_model_info(&model_info_answer());
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["claude-sonnet", "gpt-4.1-mini", "local-llama"]
        );
        assert_eq!(models[0].context_window, 1_000_000);
        assert_eq!(models[0].max_output_tokens, 128_000);
        assert_eq!(models[0].supports_images, Some(true));
        // `max_tokens` stands in for both limits when the proxy knows nothing else.
        assert_eq!(
            (models[2].context_window, models[2].max_output_tokens),
            (8192, 8192)
        );
        assert_eq!(models[2].supports_images, None);
        assert!(parse_model_info(&json!({})).is_empty());
    }

    #[test]
    fn discovers_models_from_the_proxy() {
        let server = MockServer::start();
        server.push(MockResponse::json(200, model_info_answer()));
        let models = block_on(discover_models(
            &format!("{}/v1/", server.url),
            Some("sk-proxy"),
        ))
        .unwrap();
        assert_eq!(models.len(), 3);
        let request = &server.requests()[0];
        assert_eq!(request.path, "/model/info");
        assert_eq!(request.header("authorization"), Some("Bearer sk-proxy"));
        assert_eq!(
            remote_models(&models)[0],
            RemoteModel {
                id: "claude-sonnet".into(),
                name: "claude-sonnet".into(),
                context_window: 1_000_000
            }
        );
    }

    #[test]
    fn a_key_that_cannot_read_model_info_still_lists_models() {
        let server = MockServer::start();
        server.push(MockResponse::json(
            403,
            json!({ "error": { "message": "not allowed" } }),
        ));
        server.push(MockResponse::json(
            200,
            json!({ "data": [{ "id": "gpt-4.1-mini" }, { "id": "claude-sonnet" }] }),
        ));
        let models = block_on(discover_models(&server.url, Some("sk-virtual"))).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["claude-sonnet", "gpt-4.1-mini"]
        );
        assert_eq!(models[0].context_window, 0);
        assert_eq!(server.requests()[1].path, "/v1/models");
    }

    #[test]
    fn an_unreachable_proxy_is_an_error_not_an_empty_list() {
        let server = MockServer::start();
        server.push(MockResponse::json(
            500,
            json!({ "error": { "message": "boom" } }),
        ));
        assert_eq!(
            block_on(discover_models(&server.url, None))
                .unwrap_err()
                .status,
            Some(500)
        );
        assert!(server.requests()[0].header("authorization").is_none());
    }

    #[test]
    fn finds_one_alias_and_checks_keys() {
        let server = MockServer::start();
        server.push(MockResponse::json(200, model_info_answer()));
        let info = block_on(model_info(&server.url, None, "local-llama")).unwrap();
        assert_eq!(
            info.meta(),
            ModelMeta {
                context_window: 8192,
                max_output_tokens: 8192,
                supports_images: None
            }
        );
        server.push(MockResponse::json(200, model_info_answer()));
        assert!(block_on(model_info(&server.url, None, "missing")).is_none());

        server.push(MockResponse::json(200, json!({ "data": [] })));
        assert_eq!(block_on(validate_key(&server.url, "sk-good")), Ok(true));
        server.push(MockResponse::json(
            401,
            json!({ "error": { "message": "Authentication Error" } }),
        ));
        assert_eq!(block_on(validate_key(&server.url, "sk-bad")), Ok(false));
    }
}
