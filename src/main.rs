use clap::Parser;
use std::sync::atomic::Ordering;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = remem::cli::Cli::parse();

    match cli.command {
        remem::cli::Commands::Memory(ref args) => {
            remem::cli::memory_cmd::execute(args, cli.json)?;
        }
        remem::cli::Commands::Search(ref args) => {
            remem::cli::search_cmd::execute(args, cli.json)?;
        }
        remem::cli::Commands::System(ref args) => {
            remem::cli::system_cmd::execute(args, cli.json)?;
        }
        remem::cli::Commands::Serve => {
            let config = remem::config::Config::from_env();
            let state = remem::server::init_app_state(config)?;

            // Spawn background indexing task
            let index_state = state.clone();
            tokio::spawn(async move {
                let search_root = index_state.config.search_root.clone();
                let search_root_display = search_root.display().to_string();

                let start = std::time::Instant::now();
                let docs = match tokio::task::spawn_blocking(move || {
                    remem::indexer::FileIndexer::new(search_root).index()
                })
                .await
                {
                    Ok(docs) => docs,
                    Err(e) => {
                        eprintln!("[remem] Boot indexing failed: {e}");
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
                        let tokens = remem::tokenizer::tokenize(&doc.content);
                        bm25.add_document(&doc.id, &tokens);
                    }
                }

                index_state
                    .indexing_complete
                    .store(true, Ordering::Release);
                index_state.bm25_ready.store(true, Ordering::Release);

                eprintln!("[remem] Indexed {doc_count} documents from {search_root_display} in {:?}", start.elapsed());
            });

            let server = remem::server::McpServer::new(state);
            server.run_stdio().await?;
        }
    }

    Ok(())
}
