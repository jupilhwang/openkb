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
        openkb::cli::Commands::Query(ref args) => {
            openkb::cli::agent_cmd::execute_query(args, cli.json).await?;
        }
        openkb::cli::Commands::Get(ref args) => {
            openkb::cli::agent_cmd::execute_get(args, cli.json).await?;
        }
        openkb::cli::Commands::List(ref args) => {
            openkb::cli::agent_cmd::execute_list(args, cli.json).await?;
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
        openkb::cli::Commands::Install(ref args) => {
            openkb::cli::install_cmd::execute(args)?;
        }
        openkb::cli::Commands::Daemon(ref args) => {
            openkb::cli::daemon_cmd::execute(args, cli.json)?;
        }
        openkb::cli::Commands::Doctor => {
            openkb::cli::doctor_cmd::execute(cli.json).await?;
        }
        openkb::cli::Commands::Hook(ref args) => {
            openkb::cli::hook_cmd::execute(args).await?;
        }
        openkb::cli::Commands::Serve(ref args) => {
            openkb::cli::serve_cmd::execute(args).await?;
        }
    }

    Ok(())
}
