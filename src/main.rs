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
        openkb::cli::Commands::Add(ref args) => {
            openkb::cli::ingest_cmd::execute(args, cli.json).await?;
        }
        openkb::cli::Commands::Doctor => {
            openkb::cli::doctor_cmd::execute(cli.json).await?;
        }
        openkb::cli::Commands::Serve(ref args) => {
            openkb::cli::serve_cmd::execute(args).await?;
        }
    }

    Ok(())
}
