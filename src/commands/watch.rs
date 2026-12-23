use crate::{application::watch, cli::args::WatchCommands};

pub fn run(command: WatchCommands) -> anyhow::Result<()> {
    if let WatchCommands::Service { action } = command {
        println!("{}", watch::service::manage(action)?);
        return Ok(());
    }
    if matches!(command, WatchCommands::Unit) {
        print!("{}", watch::service::unit()?);
        return Ok(());
    }
    let db = watch::open()?;
    match command {
        WatchCommands::Add {
            name,
            source,
            every,
            kinds,
            notify,
        } => watch::add(&db, &name, &source, every, &kinds, notify)?,
        WatchCommands::Edit {
            name,
            source,
            every,
            kinds,
            notify,
        } => watch::edit(&db, &name, source, every, kinds, notify)?,
        WatchCommands::Prune { days } => println!("{}", watch::prune(&db, days)?),
        WatchCommands::List => {
            for (name, detail) in watch::list(&db)? {
                println!("{name}  {detail}");
            }
        }
        WatchCommands::Pause { name } => watch::set_enabled(&db, &name, false)?,
        WatchCommands::Resume { name } => watch::set_enabled(&db, &name, true)?,
        WatchCommands::Remove { name } => watch::remove(&db, &name)?,
        WatchCommands::History { name, archived } => {
            let rows = if archived {
                watch::archived_history(&db, name.as_deref())?
            } else {
                watch::history(&db, name.as_deref())?
            };
            for line in rows {
                println!("{line}");
            }
        }
        WatchCommands::Run { once } => watch::run(&db, once)?,
        WatchCommands::Unit | WatchCommands::Service { .. } => {}
    }
    Ok(())
}
