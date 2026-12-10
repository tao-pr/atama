use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use atama::progress::{self, DEFAULT_KEEP_RUNS};
use atama::{
    ActionRunner, ActorRunner, DryRunner, Executor, Job, Progress, local_timestamp,
    parse_job_with_warnings, print_error, print_job, print_warning, use_color,
};
use clap::{Args, Parser, Subcommand};

/// Atama: automation pipeline as code, defined in markdown.
#[derive(Parser, Debug)]
#[command(
    version,
    about,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    run: RunArgs,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run a job. `atama <JOB_CONFIG_FILE>` does the same.
    Run(RunArgs),
    /// Print the state of a job run in this directory, as JSON
    Status(StatusArgs),
}

#[derive(Args, Debug)]
struct RunArgs {
    /// Path to the job configuration markdown file (e.g. job_config_file.md)
    #[arg(required = true)]
    job_config_file: Option<PathBuf>,

    /// Print the job and log each action without running it
    #[arg(long)]
    dry_run: bool,

    /// Print the requests and replies of agents, and their tool calls, to stderr
    #[arg(long)]
    debug: bool,

    /// The number of run directories to keep for `atama status`
    #[arg(long, default_value_t = DEFAULT_KEEP_RUNS)]
    keep_runs: usize,
}

#[derive(Args, Debug)]
struct StatusArgs {
    /// The ID of a run. The default is the newest run.
    #[arg(long)]
    run: Option<String>,

    /// List all runs, one line each, oldest first
    #[arg(long, conflicts_with_all = ["run", "tree", "watch"])]
    list: bool,

    /// Print the state as a tree, in color on a terminal
    #[arg(long)]
    tree: bool,

    /// Print the state again every --interval seconds, until the run ends
    #[arg(long)]
    watch: bool,

    /// The seconds between two prints of --watch
    #[arg(long, default_value_t = 2.0, requires = "watch")]
    interval: f64,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Status(args)) => status(&args),
        Some(Command::Run(args)) => run(&args),
        None => run(&cli.run),
    }
}

/// Runs the job of `args`.
fn run(args: &RunArgs) -> ExitCode {
    atama::signals::install();
    let path = args
        .job_config_file
        .as_deref()
        .expect("clap requires the job file");

    let input = match fs::read_to_string(path) {
        Ok(input) => input,
        Err(err) => {
            print_error(&format!("cannot read {}: {err}", path.display()));
            return ExitCode::FAILURE;
        }
    };

    let (job, warnings) = match parse_job_with_warnings(&input) {
        Ok(parsed) => parsed,
        Err(err) => {
            print_error(&format!("{}: {err}", path.display()));
            return ExitCode::FAILURE;
        }
    };
    for warning in warnings {
        print_warning(&format!("{}: {warning}", path.display()));
    }

    print_job(&job);
    println!();

    let code = if args.dry_run {
        execute(&job, DryRunner, Progress::disabled())
    } else {
        let progress = start_progress(&job, path, args.keep_runs);
        let on_stop = progress.clone();
        atama::signals::on_stop(move |signal| on_stop.stopped(signal));
        execute(&job, ActorRunner::default().debug(args.debug), progress)
    };
    // After a termination signal, the watcher thread stops Atama with the
    // signal (see `atama::signals`).
    atama::signals::wait_if_stopping();
    code
}

/// Starts the progress of a run of `job` in the state directory. If Atama
/// cannot write it, it prints a warning, and the job runs without it.
fn start_progress(job: &Job, path: &Path, keep: usize) -> Progress {
    let base = progress::state_dir(|name| std::env::var(name).ok());
    match Progress::start(&base, job, &path.display().to_string(), keep) {
        Ok(progress) => progress,
        Err(err) => {
            print_warning(&format!(
                "cannot write the progress of the job to {}: {err}",
                base.display()
            ));
            Progress::disabled()
        }
    }
}

/// Runs the job with `runner` and returns the exit code for its result.
fn execute(job: &Job, runner: impl ActionRunner, progress: Progress) -> ExitCode {
    let stdout = io::stdout();
    let color = use_color(&stdout);
    let mut executor = Executor::new(job, runner, stdout.lock())
        .color(color)
        .timestamps(local_timestamp)
        .progress(progress);
    match executor.run() {
        Ok(report) if report.succeeded() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            print_error(&format!("cannot write output: {err}"));
            ExitCode::FAILURE
        }
    }
}

/// Prints the state of a run, or the list of runs. The exit status is 0
/// for a running or succeeded job, 1 for another job or an error, and 2 if
/// no run exists.
fn status(args: &StatusArgs) -> ExitCode {
    let base = progress::state_dir(|name| std::env::var(name).ok());
    let runs = progress::list_runs(&base);
    if args.list {
        if runs.is_empty() {
            print_error(&format!("no runs in {}", base.display()));
            return ExitCode::from(2);
        }
        let now = chrono::Local::now().fixed_offset();
        for id in &runs {
            match progress::read_state(&base, id, now, progress::process_alive) {
                Ok(state) => println!("{}", progress::list_line(&state)),
                Err(err) => print_error(&err),
            }
        }
        return ExitCode::SUCCESS;
    }
    let id = match (&args.run, runs.last()) {
        (Some(id), _) => id.clone(),
        (None, Some(id)) => id.clone(),
        (None, None) => {
            print_error(&format!("no runs in {}", base.display()));
            return ExitCode::from(2);
        }
    };
    let stdout = io::stdout();
    let color = use_color(&stdout);
    let terminal = stdout.is_terminal();
    let unicode = atama::status_tree::unicode_allowed(|name| std::env::var(name).ok());
    let interval = Duration::from_secs_f64(args.interval.max(0.1));
    loop {
        let now = chrono::Local::now().fixed_offset();
        let state = match progress::read_state(&base, &id, now, progress::process_alive) {
            Ok(state) => state,
            Err(err) => {
                print_error(&err);
                return ExitCode::from(2);
            }
        };
        let text = match args.tree {
            true => atama::status_tree::render(&state, color, unicode),
            false => serde_json::to_string_pretty(&state).expect("a JSON value serializes") + "\n",
        };
        if args.watch && terminal {
            // Clears the screen, and moves the cursor to the top left.
            print!("\x1b[2J\x1b[H");
        }
        print!("{text}");
        let _ = io::stdout().flush();
        if !args.watch || state["status"] != "running" {
            return ExitCode::from(progress::exit_code(&state));
        }
        std::thread::sleep(interval);
    }
}
