use reqwest::{Client, RequestBuilder, StatusCode, header};
use serde_json::{Value, json};
use ticket_application::Error;

use super::{DEDUPLICATION_PROMPT, read};

const CHAT: &str = "https://api.deepseek.com/chat/completions";

/// Trusted host credential for a single organization's DeepSeek requests.
pub struct DeepSeek {
    authorization: header::HeaderValue,
}

impl DeepSeek {
    /// Loads the organization's bearer credential without logging or sending it.
    ///
    /// # Errors
    /// Rejects empty values, whitespace and invalid HTTP header values.
    pub fn new(api_key: &str) -> Result<Self, Error> {
        if api_key.is_empty() || !api_key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(Error::Invalid);
        }
        let mut authorization = header::HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| Error::Invalid)?;
        authorization.set_sensitive(true);
        Ok(Self { authorization })
    }

    fn request(&self, client: &Client, model: &str, data: Value) -> RequestBuilder {
        client
            .post(CHAT)
            .header(header::AUTHORIZATION, self.authorization.clone())
            .json(&json!({
                "model": model,
                "stream": false,
                "thinking": {"type":"disabled"},
                "max_tokens": 256,
                "response_format": {"type":"json_object"},
                "messages": [
                    {"role":"system","content":DEDUPLICATION_PROMPT},
                    {"role":"user","content":data.to_string()}
                ]
            }))
    }

    pub(super) async fn infer(
        &self,
        client: &Client,
        model: &str,
        data: Value,
    ) -> Result<Value, Error> {
        parse_completion(read(self.request(client, model, data), StatusCode::OK).await?)
    }
}

fn parse_completion(response: Value) -> Result<Value, Error> {
    let choices = response["choices"].as_array().ok_or(Error::Unavailable)?;
    let [choice] = choices.as_slice() else {
        return Err(Error::Unavailable);
    };
    if choice["finish_reason"] != "stop" {
        return Err(Error::Unavailable);
    }
    let content = choice["message"]["content"]
        .as_str()
        .ok_or(Error::Unavailable)?;
    serde_json::from_str(content).map_err(|_| Error::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_uses_the_pinned_endpoint_and_a_sensitive_header()
    -> Result<(), Box<dyn std::error::Error>> {
        let deepseek = DeepSeek::new("synthetic-test-key")?;
        let data = json!({"ticket":"synthetic A", "candidates":[[1,"synthetic B"]]});
        let request = deepseek
            .request(&Client::new(), "deepseek-flash", data.clone())
            .build()?;
        assert_eq!(request.url().as_str(), CHAT);
        let authorization = &request.headers()[header::AUTHORIZATION];
        assert_eq!(authorization, "Bearer synthetic-test-key");
        assert!(authorization.is_sensitive());
        let body = request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .ok_or(Error::Invalid)?;
        let payload = serde_json::from_slice::<Value>(body)?;
        assert_eq!(payload["model"], "deepseek-flash");
        assert_eq!(payload["response_format"]["type"], "json_object");
        assert_eq!(payload["messages"][1]["content"], data.to_string());
        assert!(!payload.to_string().contains("synthetic-test-key"));
        Ok(())
    }

    #[test]
    fn incomplete_or_ambiguous_completions_fail_closed() -> Result<(), Error> {
        let content = r#"{"decision":"match","number":1}"#;
        let choice = json!({"finish_reason":"stop","message":{"content":content}});
        assert_eq!(
            parse_completion(json!({"choices":[choice.clone()]}))?,
            json!({"decision":"match","number":1})
        );
        for response in [
            json!({"choices":[{"finish_reason":"length","message":{"content":content}}]}),
            json!({"choices":[{"finish_reason":"stop","message":{"content":" "}}]}),
            json!({"choices":[choice.clone(),choice]}),
        ] {
            assert_eq!(parse_completion(response), Err(Error::Unavailable));
        }
        Ok(())
    }
}
