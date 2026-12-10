//! Presentation-only entry point: saved tasks bypass confirmation and cookies prompts.
use crate::application::tasks::prepare_task;
use crate::cli::interactive::menu::Step;
use crate::config::{Config, Task};

pub(super) fn run_task(task: &Task, config: &Config) -> Step<()> {
    let prepared = prepare_task(task, config);
    for reason in &prepared.rejected {
        eprintln!("{reason}");
    }
    if prepared.jobs.is_empty() {
        eprintln!(
            "{}",
            crate::i18n::tf(
                "nothing_to_download_for",
                &[("task", task.task.as_deref().unwrap_or("task"))]
            )
        );
        return Step::Value(());
    }
    crate::cli::interactive::scrape_flow::execute_batch(prepared.jobs, config)
}
