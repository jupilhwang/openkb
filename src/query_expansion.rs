//! Query expansion via an OpenAI-compatible chat model (qmd-style lex/vec/hyde).

use std::time::Duration;

const FALLBACK_MODELS: &[&str] = &[
    "qmd-query-expansion-1.7B-mlx-mixed-4-6",
    "qmd-query-expansion-1.7B-mlx-4-6",
    "qmd-query-expansion-qwen3.5-2B-mlx-4bit",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryExpansion {
    pub lex: Vec<String>,
    pub vec: Vec<String>,
    pub hyde: Vec<String>,
}

impl QueryExpansion {
    pub fn is_empty(&self) -> bool {
        self.lex.is_empty() && self.vec.is_empty() && self.hyde.is_empty()
    }
}

/// Parse model output lines prefixed with `lex:`, `vec:`, `hyde:`.
pub fn parse_expansion(content: &str) -> QueryExpansion {
    let mut out = QueryExpansion::default();
    let mut prefixed = false;
    for raw in content.lines() {
        let line = raw
            .trim()
            .trim_start_matches(['-', '*', '•'])
            .trim();
        if let Some(rest) = line.strip_prefix("lex:") {
            prefixed = true;
            let v = rest.trim();
            if !v.is_empty() && out.lex.len() < 2 {
                out.lex.push(v.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("vec:") {
            prefixed = true;
            let v = rest.trim();
            if !v.is_empty() && out.vec.len() < 2 {
                out.vec.push(v.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("hyde:") {
            prefixed = true;
            let v = rest.trim();
            if !v.is_empty() && out.hyde.is_empty() {
                out.hyde.push(v.to_string());
            }
        }
    }
    if !prefixed {
        let lines: Vec<&str> = content
            .lines()
            .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
            .filter(|l| !l.is_empty())
            .take(2)
            .collect();
        for line in lines {
            out.lex.push(line.to_string());
            out.vec.push(line.to_string());
        }
    }
    out
}

pub struct QueryExpander {
    base_url: String,
    model: String,
    api_key: Option<String>,
    client: reqwest::Client,
    resolved: std::sync::Mutex<Option<String>>,
}

impl QueryExpander {
    pub fn new(base_url: &str, model: &str, api_key: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("reqwest client must build");
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            api_key,
            client,
            resolved: std::sync::Mutex::new(None),
        }
    }

    fn auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) => req.bearer_auth(key),
            None => req,
        }
    }

    async fn resolve_model(&self) -> String {
        if let Ok(guard) = self.resolved.lock() {
            if let Some(m) = guard.as_ref() {
                return m.clone();
            }
        }
        let chosen = match self.fetch_models().await {
            Some(models) => {
                if models.iter().any(|m| m == &self.model) {
                    Some(self.model.clone())
                } else {
                    FALLBACK_MODELS
                        .iter()
                        .find(|m| models.iter().any(|x| x == **m))
                        .map(|m| m.to_string())
                }
            }
            None => Some(self.model.clone()),
        };
        let model = chosen.unwrap_or_else(|| self.model.clone());
        if let Ok(mut guard) = self.resolved.lock() {
            *guard = Some(model.clone());
        }
        model
    }

    async fn fetch_models(&self) -> Option<Vec<String>> {
        let url = format!("{}/models", self.base_url);
        let resp = self.auth(self.client.get(&url)).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let data: serde_json::Value = resp.json().await.ok()?;
        let models = data
            .get("data")?
            .as_array()?
            .iter()
            .filter_map(|m| m.get("id")?.as_str().map(String::from))
            .collect();
        Some(models)
    }

    /// Call the expansion model; returns None when unavailable or unparseable.
    pub async fn expand(&self, query: &str) -> Option<QueryExpansion> {
        let model = self.resolve_model().await;
        let url = format!("{}/chat/completions", self.base_url);
        let body = serde_json::json!({
            "model": model,
            "messages": [{"role": "user", "content": format!("query: {query}")}],
            "temperature": 0.7,
            "max_tokens": 512,
        });
        let resp = self.auth(self.client.post(&url).json(&body)).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let data: serde_json::Value = resp.json().await.ok()?;
        let content = data
            .get("choices")?
            .as_array()?
            .first()?
            .get("message")?
            .get("content")?
            .as_str()?;
        let parsed = parse_expansion(content);
        (!parsed.is_empty()).then_some(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lex_vec_hyde_prefixed_lines() {
        let out = parse_expansion(
            "lex: how to handle\nlex: deployment workflow steps\nvec: how to handle deployment in software development\nvec: deployment workflow steps for developers\nhyde: The process of deployment process involves several steps.",
        );
        assert_eq!(out.lex.len(), 2);
        assert_eq!(out.vec.len(), 2);
        assert_eq!(out.hyde.len(), 1);
        assert_eq!(out.lex[1], "deployment workflow steps");
        assert!(out.vec[0].contains("software development"));
        assert!(out.hyde[0].starts_with("The process"));
    }

    #[test]
    fn parses_unprefixed_lines_as_variants() {
        let out = parse_expansion("- first variant\n- second variant\n- third");
        assert_eq!(out.lex, vec!["first variant", "second variant"]);
        assert_eq!(out.vec, vec!["first variant", "second variant"]);
        assert!(out.hyde.is_empty());
    }

    #[test]
    fn empty_content_is_empty_expansion() {
        assert!(parse_expansion("   \n").is_empty());
    }

    #[tokio::test]
    async fn expander_resolves_model_and_parses_chat() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut seen = Vec::new();
            for i in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                seen.push(req.clone());
                let body = if i == 0 {
                    r#"{"data":[{"id":"qmd-query-expansion-qwen3.5-2B-mlx-4bit"}]}"#.to_string()
                } else {
                    serde_json::json!({"choices":[{"message":{"content":"lex: deployment steps\nlex: deploy workflow\nvec: deploying software\nvec: release pipeline\nhyde: Deployment is a process with several steps."}}]}).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                sock.flush().await.unwrap();
            }
            seen
        });
        let expander = QueryExpander::new(
            &format!("http://{addr}/v1"),
            "qmd-query-expansion-1.7B-mlx-mixed-4-6",
            Some("sk-test".into()),
        );
        let exp = expander.expand("how to deploy").await.unwrap();
        assert_eq!(exp.lex.len(), 2);
        assert_eq!(exp.vec.len(), 2);
        assert_eq!(exp.hyde.len(), 1);
        let seen = handle.await.unwrap();
        assert!(seen[0].starts_with("GET /v1/models"), "req: {}", seen[0]);
        assert!(seen[1].starts_with("POST /v1/chat/completions"));
        assert!(seen[1].contains("qmd-query-expansion-qwen3.5-2B-mlx-4bit"));
        assert!(seen[1].contains("query: how to deploy"));
        assert!(seen[1].to_lowercase().contains("bearer sk-test"));
    }

    #[tokio::test]
    async fn expander_returns_none_when_unreachable() {
        let expander = QueryExpander::new("http://127.0.0.1:1/v1", "m", None);
        assert!(expander.expand("q").await.is_none());
    }
}
