//! Provides `super-code watch`, one line for each run in progress, to support a
//! person or an orchestrator so that they see at a glance which agents are at work.

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::fields::optional_field;
use super::halt::halt_line;
use super::runs::identity_fields;
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::packets::{VALIDATION_FILE, read_validation};
use crate::store::{RunRecord, Store};

/// Watch the runs in progress: one line each, what the agent is for first.
#[derive(clap::Args)]
#[command(
    after_help = "Each line: purpose, label, run, status, vendor, model, effort, \
                        elapsed_s, tokens_input, tokens_output, cost_usd. Most vendors report \
                        tokens and cost only when the run ends; `-` stands for not yet known. \
                        A run that works for a packet also shows job and packet; its \
                        orchestrator also pattern, musts and negotiables passed, and round. \
                        A stopped request keeps a line with what was blocked and why.\n\
                        On a terminal the view redraws every second, keeps a run that ended \
                        while it was watched, and stays until interrupted. Elsewhere, or with \
                        --once, it prints the runs in progress once and ends."
)]
pub struct WatchOptions {
    /// Print the runs in progress once and end
    #[arg(long)]
    once: bool,

    #[command(flatten)]
    store: StoreOptions,
}

const REDRAW_INTERVAL: Duration = Duration::from_secs(1);
/// Moves the cursor home and clears the terminal.
const CLEAR_SCREEN: &str = "\x1b[H\x1b[2J";
/// More runs than this are never in progress at once in one project.
const NEWEST_RUNS: u32 = 500;

/// # Errors
/// The errors of the store, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &WatchOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let mut watched = BTreeSet::new();
    if options.once || !std::io::stdout().is_terminal() {
        return print_to_stdout(&view(&store, &mut watched)?);
    }
    loop {
        let lines = view(&store, &mut watched)?;
        let header = header(&store, &lines)?;
        print_to_stdout(&format!("{CLEAR_SCREEN}{header}{lines}"))?;
        thread::sleep(REDRAW_INTERVAL);
    }
}

/// How many ended runs the header of an idle view lists.
const RECENT_RUNS: usize = 5;

/// What a person sees above the runs, on a terminal only: which store is
/// watched, and, when nothing is in progress, why the view is empty and what
/// was last recorded. Without it an idle view is a blank screen, which reads
/// as a fault, and a view opened in the wrong folder cannot be told from one.
fn header(store: &Store, lines: &str) -> Result<String, Error> {
    let recorded = store.runs(None, None, NEWEST_RUNS)?;
    let running = recorded.iter().filter(|run| run.status == "running");
    let mut header = format!(
        "super-code watch  store={}  runs_recorded={}  in_progress={}\n",
        store.path().display(),
        recorded.len(),
        running.count()
    );
    for job in store.jobs()? {
        header.push_str(&format!("job={} status={}\n", job.id, job.status));
    }
    if !lines.is_empty() {
        return Ok(header + "\n");
    }
    header.push_str(match recorded.is_empty() {
        true => {
            "\nThis store holds no run. Runs are recorded in the folder where super-code \
             was started, so watch from the root of the project that runs the job.\n"
        }
        false => {
            "\nNo run is in progress. A line shows here while an agent that super-code \
             started is at work; the session you talk to is not such a run.\n"
        }
    });
    for run in recorded.iter().take(RECENT_RUNS) {
        header.push_str(&format!("ended {}\n", identity_fields(run)));
    }
    Ok(header)
}

/// The lines of the runs in progress, and of the runs in `watched` that have
/// ended since; every run shown joins `watched`.
fn view(store: &Store, watched: &mut BTreeSet<i64>) -> Result<String, Error> {
    store.close_abandoned_runs()?;
    let mut runs = store.runs(None, None, NEWEST_RUNS)?;
    runs.retain(|run| run.status == "running" || watched.contains(&run.run));
    runs.reverse();
    watched.extend(runs.iter().map(|run| run.run));
    // An open halt is the first thing a person must see: no work goes on.
    let halts = store.halts(false)?;
    let halts = halts
        .iter()
        .map(|halt| format!("HALT {}\n", halt_line(halt)));
    let mut lines: String = halts.collect();
    for run in &runs {
        lines.push_str(&(watch_line(store, run)? + "\n"));
    }
    for job in store.jobs()? {
        let Some(stop) = &job.stop_reason else {
            continue;
        };
        if job.status != "stopped" {
            continue;
        }
        let stop: serde_json::Value = serde_json::from_str(stop).unwrap_or_default();
        let blocked = match (stop["packet"].as_str(), stop["check"].as_str()) {
            (Some(packet), Some(check)) => format!("{packet}/{check}"),
            _ => "-".to_owned(),
        };
        lines.push_str(&format!(
            "job={} status=stopped blocked={blocked} reason={}\n",
            job.id,
            serde_json::Value::from(stop["reason"].as_str().unwrap_or("-"))
        ));
    }
    Ok(lines)
}

/// The job, packet, pattern, checks passed and round of a run that works
/// for a packet; the last three only for the packet's orchestrator.
fn packet_fields(store: &Store, run: &RunRecord) -> Result<Vec<String>, Error> {
    let Some(dir) = &run.packet else {
        return Ok(Vec::new());
    };
    let Some(packet) = store.packet_by_dir(dir)? else {
        return Ok(Vec::new());
    };
    let mut fields = vec![
        format!("job={}", packet.job),
        format!("packet={}", packet.id),
    ];
    if packet.run_id != Some(run.run) {
        return Ok(fields);
    }
    let pattern = packet
        .decision
        .as_ref()
        .and_then(|decision| decision["choice"]["pattern"].as_str().map(str::to_owned));
    fields.push(format!("pattern={}", pattern.as_deref().unwrap_or("-")));
    let records = store.checks(&packet.job, &packet.id)?;
    let validation = read_validation(&std::path::Path::new(dir).join(VALIDATION_FILE)).ok();
    if let Some(validation) = validation {
        let passed = |checks: &[crate::packets::validation::Check]| {
            let ids: Vec<&String> = checks.iter().map(|check| &check.id).collect();
            let latest = ids.iter().filter(|id| {
                records
                    .iter()
                    .rev()
                    .find(|record| &&record.check_id == *id)
                    .is_some_and(|record| record.result == "pass")
            });
            format!("{}/{}", latest.count(), ids.len())
        };
        fields.push(format!("musts={}", passed(&validation.must)));
        fields.push(format!("negotiables={}", passed(&validation.negotiable)));
    }
    let round = records
        .iter()
        .map(|record| record.counted)
        .max()
        .unwrap_or(0);
    fields.push(format!("round={round}"));
    Ok(fields)
}

fn watch_line(store: &Store, run: &RunRecord) -> Result<String, Error> {
    let elapsed_s = run.elapsed_ms / 1000;
    let mut fields = vec![identity_fields(run)];
    fields.extend(packet_fields(store, run)?);
    fields.extend([
        format!("elapsed_s={elapsed_s}"),
        optional_field("tokens_input", run.tokens_input.as_ref()),
        optional_field("tokens_output", run.tokens_output.as_ref()),
        optional_field("cost_usd", run.cost_usd.as_ref()),
    ]);
    Ok(fields.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_view_says_which_store_it_watches_and_why_it_is_empty() {
        let folder = tempfile::tempdir().expect("create tempdir");
        let store = Store::open(folder.path()).expect("open store");

        let idle = header(&store, "").expect("header");
        let busy = header(&store, "purpose=code-writing run=1\n").expect("header");

        let first = idle.lines().next().expect("a first line");
        assert!(first.starts_with("super-code watch  store="));
        assert!(first.contains(&store.path().display().to_string()));
        assert!(first.ends_with("runs_recorded=0  in_progress=0"));
        assert!(idle.contains("This store holds no run."));
        assert!(!busy.contains("holds no run"));
    }
}
