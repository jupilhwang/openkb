use clap::Parser;
use std::sync::atomic::Ordering;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = openkb::cli::Cli::parse();

    match cli.command {
        openkb::cli::Commands::Memory(ref args) => {
            openkb::cli::memory_cmd::execute(args, cli.json)?;
        }
        openkb::cli::Commands::Search(ref args) => {
            openkb::cli::search_cmd::execute(args, cli.json)?;
        }
        openkb::cli::Commands::System(ref args) => {
            openkb::cli::system_cmd::execute(args, cli.json)?;
        }
        openkb::cli::Commands::Workspace(ref args) => {
            openkb::cli::workspace_cmd::execute(args, cli.json)?;
        }
        openkb::cli::Commands::Serve => {
            let config = openkb::config::Config::from_env();
            let state = openkb::server::init_app_state(config)?;

            // Spawn background indexing task
            let index_state = state.clone();
            tokio::spawn(async move {
                let search_root = index_state.config.search_root.clone();
                let search_root_display = search_root.display().to_string();

                let start = std::time::Instant::now();
                let docs = match tokio::task::spawn_blocking(move || {
                    openkb::indexer::FileIndexer::new(search_root).index()
                })
                .await
                {
                    Ok(docs) => docs,
                    Err(e) => {
                        eprintln!("[openkb] Boot indexing failed: {e}");
                        index_state
                            .indexing_complete
                            .store(true, Ordering::Release);
                        // bm25_ready stays false — index is not usable
                        return;
                    }
                };

                let doc_count = docs.len();

                {
                    let mut doc_map = index_state.documents.lock().await;
                    let mut bm25 = index_state.bm25_index.lock().await;

                    for doc in &docs {
                        doc_map.insert(doc.id.clone(), doc.clone());
                        let tokens = openkb::tokenizer::tokenize(&doc.content);
                        bm25.add_document(&doc.id, &tokens);
                    }
                }

                index_state
                    .indexing_complete
                    .store(true, Ordering::Release);
                index_state.bm25_ready.store(true, Ordering::Release);

                eprintln!("[openkb] Indexed {doc_count} documents from {search_root_display} in {:?}", start.elapsed());
            });

            let server = openkb::server::McpServer::new(state);
            server.run_stdio().await?;
        }
    }

    Ok(())
}
