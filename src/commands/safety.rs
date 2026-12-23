//! Explicit recovery for persisted site restrictions.
use crate::cli::args::SafetyCommands;

pub fn run(command: SafetyCommands) -> anyhow::Result<()> {
    use crate::application::scraper::guard;
    match command {
        SafetyCommands::List => {
            let pauses = guard::list()?;
            if pauses.is_empty() {
                println!("No paused sessions.");
            }
            for pause in pauses {
                println!(
                    "{}  {}  {}  since {}{}",
                    pause.id,
                    pause.site,
                    pause.reason,
                    pause.since,
                    pause
                        .retry_at
                        .map(|at| format!("  Retry-After until {at}"))
                        .unwrap_or_default()
                );
            }
        }
        SafetyCommands::Resume { id } => {
            if guard::resume(&id)? {
                println!(
                    "Session resumed. This does not verify that the site restriction has ended."
                );
            } else {
                anyhow::bail!("no paused session with that ID");
            }
        }
    }
    Ok(())
}
