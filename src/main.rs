use clap::Parser;

fn main() -> anyhow::Result<()> {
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
    }

    Ok(())
}
