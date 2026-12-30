//! Doctor subcommand — LLM service reachability, index, cache, and memory counts.

use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;

use crate::cli::formatter;
use crate::config::{resolve_api_key, Config};
use crate::memory_blocks::MemoryBlockStore;

#[derive(Debug, Serialize)]
pub struct ServiceProbe {
    pub name: String,
    pub url: String,
    pub model: String,
    pub reachable: bool,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Serialize)]
pub struct DueVerification {
    pub label: String,
    pub prediction: Option<String>,
    pub verify_by: Option<String>,
    pub outcome: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub cache_dir: String,
    pub db_path: String,
    pub vfs_root: String,
    pub embedding: ServiceProbe,
    pub rerank: ServiceProbe,
    pub query_expansion: ServiceProbe,
    pub documents_indexed: u64,
    pub embeddings_cached: u64,
    pub memory_active: u64,
    pub memory_total: u64,
    pub verifications_due: Vec<DueVerification>,
}

fn probe_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("probe client must build")
}

fn auth(req: reqwest::RequestBuilder, key: Option<String>) -> reqwest::RequestBuilder {
    match key {
        Some(k) => req.bearer_auth(k),
        None => req,
    }
}

async fn probe_embedding(config: &Config, client: &reqwest::Client) -> ServiceProbe {
    let url = format!(
        "{}/embeddings",
        config.embedding_base_url.trim_end_matches('/')
    );
    let start = Instant::now();
    let body = json!({"model": config.embedding_model, "input": ["ping"]});
    let key = resolve_api_key(&config.embedding_base_url);
    let resp = auth(client.post(&url).json(&body), key).send().await;
    let latency_ms = start.elapsed().as_millis() as u64;
    match resp {
        Ok(r) if r.status().is_success() => match r.json::<serde_json::Value>().await {
            Ok(v) => {
                let dim = v
                    .pointer("/data/0/embedding")
                    .and_then(|e| e.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                ServiceProbe {
                    name: "embedding".to_string(),
                    url,
                    model: config.embedding_model.clone(),
                    reachable: dim > 0,
                    latency_ms,
                    detail: format!("dim={dim}"),
                }
            }
            Err(e) => ServiceProbe {
                name: "embedding".to_string(),
                url,
                model: config.embedding_model.clone(),
                reachable: false,
                latency_ms,
                detail: format!("invalid response: {e}"),
            },
        },
        Ok(r) => ServiceProbe {
            name: "embedding".to_string(),
            url,
            model: config.embedding_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("HTTP {}", r.status()),
        },
        Err(e) => ServiceProbe {
            name: "embedding".to_string(),
            url,
            model: config.embedding_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("unreachable: {e}"),
        },
    }
}

async fn probe_rerank(config: &Config, client: &reqwest::Client) -> ServiceProbe {
    let url = format!("{}/rerank", config.rerank_base_url.trim_end_matches('/'));
    let start = Instant::now();
    let body = json!({
        "model": config.rerank_model,
        "query": "ping",
        "documents": ["ping"],
        "top_n": 1,
        "return_documents": false
    });
    let key = resolve_api_key(&config.rerank_base_url);
    let resp = auth(client.post(&url).json(&body), key).send().await;
    let latency_ms = start.elapsed().as_millis() as u64;
    match resp {
        Ok(r) if r.status().is_success() => match r.json::<serde_json::Value>().await {
            Ok(v) => {
                let count = v
                    .get("results")
                    .and_then(|x| x.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                ServiceProbe {
                    name: "rerank".to_string(),
                    url,
                    model: config.rerank_model.clone(),
                    reachable: count > 0,
                    latency_ms,
                    detail: format!("results={count}"),
                }
            }
            Err(e) => ServiceProbe {
                name: "rerank".to_string(),
                url,
                model: config.rerank_model.clone(),
                reachable: false,
                latency_ms,
                detail: format!("invalid response: {e}"),
            },
        },
        Ok(r) => ServiceProbe {
            name: "rerank".to_string(),
            url,
            model: config.rerank_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("HTTP {}", r.status()),
        },
        Err(e) => ServiceProbe {
            name: "rerank".to_string(),
            url,
            model: config.rerank_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("unreachable: {e}"),
        },
    }
}

async fn probe_query_expansion(config: &Config, client: &reqwest::Client) -> ServiceProbe {
    let url = format!(
        "{}/models",
        config.query_expansion_base_url.trim_end_matches('/')
    );
    let start = Instant::now();
    let key = resolve_api_key(&config.query_expansion_base_url);
    let resp = auth(client.get(&url), key).send().await;
    let latency_ms = start.elapsed().as_millis() as u64;
    match resp {
        Ok(r) if r.status().is_success() => match r.json::<serde_json::Value>().await {
            Ok(v) => {
                let models: Vec<String> = v
                    .get("data")
                    .and_then(|d| d.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| m.get("id")?.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let loaded = models.iter().any(|m| m == &config.query_expansion_model);
                let detail = if loaded {
                    format!("model loaded ({} models available)", models.len())
                } else {
                    format!(
                        "configured model not loaded ({} models available)",
                        models.len()
                    )
                };
                ServiceProbe {
                    name: "query_expansion".to_string(),
                    url,
                    model: config.query_expansion_model.clone(),
                    reachable: loaded,
                    latency_ms,
                    detail,
                }
            }
            Err(e) => ServiceProbe {
                name: "query_expansion".to_string(),
                url,
                model: config.query_expansion_model.clone(),
                reachable: false,
                latency_ms,
                detail: format!("invalid response: {e}"),
            },
        },
        Ok(r) => ServiceProbe {
            name: "query_expansion".to_string(),
            url,
            model: config.query_expansion_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("HTTP {}", r.status()),
        },
        Err(e) => ServiceProbe {
            name: "query_expansion".to_string(),
            url,
            model: config.query_expansion_model.clone(),
            reachable: false,
            latency_ms,
            detail: format!("unreachable: {e}"),
        },
    }
}

fn count_doc_db(config: &Config) -> (u64, u64) {
    if !config.db_path.exists() {
        return (0, 0);
    }
    let Ok(conn) = rusqlite::Connection::open(&config.db_path) else {
        return (0, 0);
    };
    let docs: i64 = conn
        .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
        .unwrap_or(0);
    let embeddings: i64 = conn
        .query_row(
            "SELECT count(*) FROM vec_embeddings WHERE model = ?1",
            rusqlite::params![config.embedding_model],
            |r| r.get(0),
        )
        .unwrap_or(0);
    (docs.max(0) as u64, embeddings.max(0) as u64)
}

fn inspect_memory(config: &Config) -> (u64, u64, Vec<DueVerification>) {
    let path = config.cache_dir.join("memory.sqlite");
    if !path.exists() {
        return (0, 0, Vec::new());
    }
    let Ok(store) = MemoryBlockStore::new(&path) else {
        return (0, 0, Vec::new());
    };
    let (active, total) = match store.get_stats() {
        Ok(stats) => (stats.active as u64, stats.total as u64),
        Err(_) => (0, 0),
    };
    let due = store
        .list_due_verifications(chrono::Utc::now())
        .unwrap_or_default()
        .into_iter()
        .map(|b| DueVerification {
            label: b.label,
            prediction: b.prediction,
            verify_by: b.verify_by,
            outcome: b.outcome,
        })
        .collect();
    (active, total, due)
}

pub async fn build_report(config: &Config) -> DoctorReport {
    let client = probe_client();
    let (embedding, rerank, query_expansion) = tokio::join!(
        probe_embedding(config, &client),
        probe_rerank(config, &client),
        probe_query_expansion(config, &client)
    );
    let (documents_indexed, embeddings_cached) = count_doc_db(config);
    let (memory_active, memory_total, verifications_due) = inspect_memory(config);
    DoctorReport {
        cache_dir: config.cache_dir.to_string_lossy().into_owned(),
        db_path: config.db_path.to_string_lossy().into_owned(),
        vfs_root: config.vfs_root.to_string_lossy().into_owned(),
        embedding,
        rerank,
        query_expansion,
        documents_indexed,
        embeddings_cached,
        memory_active,
        memory_total,
        verifications_due,
    }
}

fn format_probe(p: &ServiceProbe) -> String {
    let state = if p.reachable { "OK" } else { "DOWN" };
    format!(
        "{}: {state} model={} latency={}ms {} ({})",
        p.name, p.model, p.latency_ms, p.detail, p.url
    )
}

pub async fn execute(json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    let report = build_report(&config).await;
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": report}));
    } else {
        let mut lines = vec![
            format!("Cache dir: {}", report.cache_dir),
            format!(
                "Index DB: {} (documents={}, embeddings={})",
                report.db_path, report.documents_indexed, report.embeddings_cached
            ),
            format!("VFS root: {}", report.vfs_root),
            format!(
                "Memory blocks: active={}, total={}",
                report.memory_active, report.memory_total
            ),
            format!("Verifications due: {}", report.verifications_due.len()),
        ];
        for v in &report.verifications_due {
            let prediction = v.prediction.as_deref().unwrap_or("(no prediction)");
            lines.push(format!(
                "  - {}: verify_by={}, prediction={}",
                v.label,
                v.verify_by.as_deref().unwrap_or("?"),
                prediction
            ));
        }
        lines.push(format_probe(&report.embedding));
        lines.push(format_probe(&report.rerank));
        lines.push(format_probe(&report.query_expansion));
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(dir: &std::path::Path) -> Config {
        Config {
            search_root: dir.to_path_buf(),
            db_path: dir.join("index.sqlite"),
            cache_dir: dir.to_path_buf(),
            vfs_root: dir.join("vfs"),
            embedding_model: "embeddinggemma-300m-bf16".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "hs-rerank-1".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "qmd-query-expansion-1.7B".to_string(),
            query_expansion_enabled: false,
            use_reranker: true,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        }
    }

    #[tokio::test]
    async fn report_degrades_when_services_unreachable() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let report = build_report(&config).await;
        assert!(!report.embedding.reachable);
        assert!(!report.rerank.reachable);
        assert!(!report.query_expansion.reachable);
        assert_eq!(report.documents_indexed, 0);
        assert_eq!(report.memory_total, 0);
        assert_eq!(report.cache_dir, dir.path().to_string_lossy());
    }

    #[tokio::test]
    async fn report_counts_memory_blocks() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let store = MemoryBlockStore::new(&config.cache_dir.join("memory.sqlite")).unwrap();
        store
            .set_block(&crate::memory_blocks::MemoryBlock {
                label: "doctor_test".to_string(),
                content: "x".to_string(),
                ..Default::default()
            })
            .unwrap();
        let report = build_report(&config).await;
        assert_eq!(report.memory_active, 1);
        assert_eq!(report.memory_total, 1);
        assert!(report.verifications_due.is_empty());
    }

    #[tokio::test]
    async fn report_lists_due_verifications_only_while_pending() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let store = MemoryBlockStore::new(&config.cache_dir.join("memory.sqlite")).unwrap();
        let due = crate::memory_blocks::MemoryBlock {
            label: "prediction_due".to_string(),
            content: "x".to_string(),
            prediction: Some("latency will drop".to_string()),
            verify_by: Some("2020-01-01".to_string()),
            ..Default::default()
        };
        let future = crate::memory_blocks::MemoryBlock {
            label: "prediction_future".to_string(),
            content: "y".to_string(),
            prediction: Some("later".to_string()),
            verify_by: Some("2999-01-01".to_string()),
            ..Default::default()
        };
        let mut resolved = due.clone();
        resolved.label = "prediction_resolved".to_string();
        resolved.outcome = Some("confirmed".to_string());
        store.set_block(&due).unwrap();
        store.set_block(&future).unwrap();
        store.set_block(&resolved).unwrap();

        let report = build_report(&config).await;
        assert_eq!(report.verifications_due.len(), 1);
        assert_eq!(report.verifications_due[0].label, "prediction_due");
        assert_eq!(
            report.verifications_due[0].prediction.as_deref(),
            Some("latency will drop")
        );
    }

    #[test]
    fn parse_doctor_command() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "doctor"]).unwrap();
        assert!(matches!(cli.command, crate::cli::Commands::Doctor));
    }
}
