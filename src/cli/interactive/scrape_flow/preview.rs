//! Manual-flow confirmation. Saved tasks deliberately bypass this module.
use crate::application::planner::ScrapeJob;
use crate::cli::interactive::menu::Step;
use crate::config::Config;
use inquire::Confirm;

pub(in crate::cli::interactive) fn preview_and_execute(
    requests: Vec<ScrapeJob>,
    cfg: &Config,
) -> Step<()> {
    if requests.is_empty() {
        println!("{}", crate::i18n::t("no_content_selected"));
        return Step::Value(());
    }
    let mut summary = vec![crate::i18n::tf(
        "ready_jobs",
        &[("count", &requests.len().to_string())],
    )];
    for (index, (request, site, username, kinds)) in requests.iter().enumerate() {
        let output = request.output.as_ref().unwrap_or(&cfg.general.output_dir);
        summary.push(format!("  {}. {site}:{username} → {kinds}", index + 1));
        summary.push(format!("     → {}", output.display()));
    }
    let proceed = if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        match crate::cli::interactive::menu::confirm_box(
            &crate::i18n::t("download_content"),
            &crate::i18n::t("proceed"),
            &summary,
            true,
            false,
        ) {
            Step::Value(answer) => answer,
            step => return step.map(|_| ()),
        }
    } else {
        for line in summary {
            println!("{line}");
        }
        Confirm::new(&crate::i18n::t("proceed"))
            .with_render_config(crate::cli::interactive::theme::render_config())
            .with_default(false)
            .prompt()
            .unwrap_or(false)
    };
    if !proceed {
        println!("{}", crate::i18n::t("canceled"));
        return Step::Value(());
    }
    super::execute_batch(requests, cfg)
}
