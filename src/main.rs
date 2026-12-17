use clap::Parser;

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
                openkb::server::boot_index(index_state.clone()).await;
                openkb::server::index_embeddings(index_state).await;
            });

            let server = openkb::server::McpServer::new(state);
            server.run_stdio().await?;
        }
    }

    Ok(())
}
