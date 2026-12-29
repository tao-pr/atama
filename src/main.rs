use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use atama::agent_loop_openai_compat::agent_options::parse_duration;
use atama::jobserver::{self, Root};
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
    /// Manage the queue of the job server
    Jobserver(JobserverArgs),
}

#[derive(Args, Debug)]
struct JobserverArgs {
    /// The root directory of the job server. The default is
    /// $ATAMA_JOBSERVER_ROOT, else ~/.atama/jobserver
    #[arg(long, global = true)]
    root: Option<PathBuf>,

    #[command(subcommand)]
    command: JobserverCommand,
}

#[derive(Subcommand, Debug)]
enum JobserverCommand {
    /// Run the job server in the foreground: start each pending job at its
    /// trigger time
    Start(StartArgs),
    /// Stop the job server of the root. It cancels its running jobs first.
    /// The pending jobs stay in the queue
    Stop,
    /// Put a job into the queue, and print its job ID
    Submit(SubmitArgs),
    /// List the jobs of the queue: running, pending, done, failed and cancelled
    List(ListArgs),
    /// Show the running jobs, with the current task and action of each
    Ps(PsArgs),
    /// Print the log of a job: its output and the lines of the server
    Logs(LogsArgs),
    /// Sum up the runs of a job: its time, tokens, models, tool calls and
    /// failures
    Summary(SummaryArgs),
    /// Cancel a job: remove a pending job from the queue, or stop a running
    /// job. The job goes to cancelled/ and does not run again
    Cancel(CancelArgs),
}

#[derive(Args, Debug)]
struct CancelArgs {
    /// The ID of the job
    id: String,

    /// Return after the request, and do not wait until the job is in
    /// cancelled/
    #[arg(long)]
    no_wait: bool,
}

#[derive(Args, Debug)]
struct PsArgs {
    /// Show only the job with this ID
    id: Option<String>,

    /// Print the state of each job as a tree, in color on a terminal
    #[arg(long, conflicts_with = "json")]
    tree: bool,

    /// Print the jobs as JSON
    #[arg(long)]
    json: bool,

    /// Print again every --interval seconds, until no job runs
    #[arg(long)]
    watch: bool,

    /// The seconds between two prints of --watch
    #[arg(long, default_value_t = 2.0, requires = "watch")]
    interval: f64,
}

#[derive(Args, Debug)]
struct LogsArgs {
    /// The ID of the job
    id: String,

    /// Print the new lines until the job ends. The exit status is 0 for a
    /// job that ends in done/, else 1
    #[arg(short, long)]
    follow: bool,

    /// Print only the last N lines
    #[arg(long, value_name = "N")]
    tail: Option<usize>,

    /// List the logs of all jobs with the ID, and print no log
    #[arg(long, conflicts_with_all = ["follow", "tail"])]
    all: bool,
}

#[derive(Args, Debug)]
struct SummaryArgs {
    /// The ID of the job
    id: String,

    /// Print the summary as JSON, with each attempt of each task and action
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct StartArgs {
    /// The time between two looks at the queue, as in 1s or 1m. Replaces
    /// `poll` of jobserver.conf
    #[arg(long)]
    poll: Option<String>,

    /// The most jobs that run at the same time. Replaces `max_jobs_running`
    /// of jobserver.conf
    #[arg(long)]
    max_jobs_running: Option<String>,

    /// Restart no lost job at the start: move each one to failed/. Sets
    /// `ignore_failed_job: true` of jobserver.conf
    #[arg(long)]
    ignore_failed_jobs: bool,

    /// What to do with a job that fails for the first time: `ignore`,
    /// `retry` or `requeue`. Replaces `on_failed_job` of jobserver.conf
    #[arg(long)]
    on_failed_job: Option<String>,

    /// Delete a job of done/ that ended longer ago than this, as in 30d,
    /// or `never`. Replaces `clean_done_job` of jobserver.conf
    #[arg(long)]
    clean_done_job: Option<String>,

    /// Delete a job of cancelled/ that ended longer ago than this, as in
    /// 7d, or `never`. Replaces `clean_cancelled_job` of jobserver.conf
    #[arg(long)]
    clean_cancelled_job: Option<String>,
}

#[derive(Args, Debug)]
struct SubmitArgs {
    /// The job file (markdown)
    job_file: PathBuf,

    /// The trigger time: `now`, a local time as "2026-12-14 02:00", or a
    /// time with an offset as 2026-12-14T02:00:00+01:00
    #[arg(long)]
    at: String,

    /// The working directory of the job. The default is the current directory
    #[arg(long)]
    workdir: Option<PathBuf>,

    /// What the server does when this job fails for the first time:
    /// `ignore`, `retry` or `requeue`. It overrides `on_failed_job` of the
    /// server for this job
    #[arg(long, value_parser = jobserver::OnFailedJob::parse)]
    on_failed_job: Option<jobserver::OnFailedJob>,

    /// The time limit of the job, as 90s, 20m or 2h. It counts from the first
    /// start, with each restart and the second attempt. Then the server stops
    /// the job, and the job goes to failed/. The default is no limit
    #[arg(long, value_parser = parse_max_time)]
    max_time: Option<Duration>,

    /// The most restarts of the job after its process is lost. The default
    /// is 3
    #[arg(long)]
    max_restarts: Option<u32>,
}

/// Reads the value of `--max-time`.
fn parse_max_time(value: &str) -> Result<Duration, String> {
    parse_duration(value)
        .map_err(|_| "expected a positive number and a unit, as in 90s, 20m or 2h".to_string())
}

#[derive(Args, Debug)]
struct ListArgs {
    /// Print the jobs as JSON
    #[arg(long)]
    json: bool,

    /// Print only the pending jobs, in the order of their trigger times
    #[arg(long)]
    schedule: bool,

    /// The most jobs of each of done, failed and cancelled, the newest first
    #[arg(long, default_value_t = jobserver::view::DEFAULT_LIMIT)]
    limit: usize,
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
        Some(Command::Jobserver(args)) => jobserver(args),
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

/// Runs a subcommand of `atama jobserver`.
fn jobserver(args: JobserverArgs) -> ExitCode {
    let root = match jobserver::root_path(args.root, |name| std::env::var(name).ok()) {
        Ok(path) => Root::new(path),
        Err(err) => {
            print_error(&err);
            return ExitCode::FAILURE;
        }
    };
    let now = chrono::Local::now().fixed_offset();
    match args.command {
        JobserverCommand::Start(args) => match jobserver_start(root, &args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                print_error(&err);
                ExitCode::FAILURE
            }
        },
        JobserverCommand::Stop => match jobserver_stop(&root) {
            Ok(pid) => {
                println!("the job server with PID {pid} stopped");
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_error(&err);
                ExitCode::FAILURE
            }
        },
        JobserverCommand::Submit(args) => {
            let workdir = args.workdir.unwrap_or_else(|| PathBuf::from("."));
            match jobserver::submit::submit(
                &root,
                &args.job_file,
                &args.at,
                &workdir,
                &jobserver::submit::SubmitOptions {
                    on_failed_job: args.on_failed_job,
                    max_time: args.max_time,
                    max_restarts: args.max_restarts,
                },
                now,
            ) {
                Ok(submitted) => {
                    for warning in &submitted.warnings {
                        print_warning(&format!("{}: {warning}", args.job_file.display()));
                    }
                    println!("{}", submitted.id);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_error(&err);
                    ExitCode::FAILURE
                }
            }
        }
        JobserverCommand::List(args) => {
            let listing = match jobserver::view::collect(&root, progress::process_alive) {
                Ok(listing) => listing,
                Err(err) => {
                    print_error(&format!("cannot read {}: {err}", root.path().display()));
                    return ExitCode::FAILURE;
                }
            };
            match args.json {
                true => {
                    let json = listing.to_json(now, args.limit, args.schedule);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json).expect("a JSON value serializes")
                    );
                }
                false => print!(
                    "{}",
                    jobserver::view::render(&listing, now, args.limit, args.schedule)
                ),
            }
            ExitCode::SUCCESS
        }
        JobserverCommand::Ps(args) => jobserver_ps(&root, &args),
        JobserverCommand::Logs(args) => jobserver_logs(&root, &args),
        JobserverCommand::Summary(args) => jobserver_summary(&root, &args),
        JobserverCommand::Cancel(args) => jobserver_cancel(&root, &args),
    }
}

/// Cancels a job of `root`. The exit status is 0 when the job is in
/// `cancelled/`, or after the request with `--no-wait`. It is 2 if no job
/// has the ID, else 1.
#[cfg(unix)]
fn jobserver_cancel(root: &Root, args: &CancelArgs) -> ExitCode {
    use jobserver::cancel::{self, CANCEL_INTERVAL, CANCEL_WAIT, Cancelled, Canceller};
    use jobserver::recover::{SystemProcesses, SystemSignaler};

    let clock = || chrono::Local::now().fixed_offset();
    let mut sleep = || std::thread::sleep(CANCEL_INTERVAL);
    let parts = Canceller {
        clock: &clock,
        sleep: &mut sleep,
        processes: &SystemProcesses,
        signaler: &SystemSignaler,
        wait: CANCEL_WAIT,
    };
    match cancel::cancel(root, &args.id, args.no_wait, parts) {
        Ok(Cancelled::Moved(base)) => {
            println!("{}: cancelled, moved to cancelled/{base}.md", args.id);
            ExitCode::SUCCESS
        }
        Ok(Cancelled::Requested(folder)) => {
            println!("{}: cancel requested in {}/", args.id, folder.name());
            ExitCode::SUCCESS
        }
        Err(err) => {
            print_error(&err.to_string());
            ExitCode::from(err.exit_code())
        }
    }
}

#[cfg(not(unix))]
fn jobserver_cancel(_root: &Root, _args: &CancelArgs) -> ExitCode {
    print_error("the job server runs only on Unix");
    ExitCode::FAILURE
}

/// Prints the running jobs of `root`. The exit status is 0, or for
/// `ps <id>`, 1 if the job does not run and 2 if no job has the ID.
fn jobserver_ps(root: &Root, args: &PsArgs) -> ExitCode {
    let stdout = io::stdout();
    let color = use_color(&stdout);
    let terminal = stdout.is_terminal();
    let unicode = atama::status_tree::unicode_allowed(|name| std::env::var(name).ok());
    let interval = Duration::from_secs_f64(args.interval.max(0.1));
    let mut first = true;
    loop {
        let now = chrono::Local::now().fixed_offset();
        let jobs =
            match jobserver::ps::collect(root, args.id.as_deref(), now, progress::process_alive) {
                Ok(jobs) => jobs,
                Err(err) => {
                    print_error(&format!("cannot read {}: {err}", root.path().display()));
                    return ExitCode::FAILURE;
                }
            };
        if let (Some(id), true) = (&args.id, jobs.is_empty()) {
            // On the first look, say where the job is. During --watch, the
            // job ended, so the watch ends.
            if !first {
                return ExitCode::SUCCESS;
            }
            return match jobserver::logs::find(root, id) {
                Ok(found) => match found.first() {
                    Some(job) => {
                        print_error(&format!(
                            "{id} does not run, it is in {}/",
                            job.folder.name()
                        ));
                        ExitCode::FAILURE
                    }
                    None => {
                        print_error(&format!("no job has the ID {id}"));
                        ExitCode::from(2)
                    }
                },
                Err(err) => {
                    print_error(&format!("cannot read {}: {err}", root.path().display()));
                    ExitCode::FAILURE
                }
            };
        }
        let text = match (args.json, args.tree) {
            (true, _) => {
                let json = jobserver::ps::to_json(root, &jobs, now);
                serde_json::to_string_pretty(&json).expect("a JSON value serializes") + "\n"
            }
            (false, true) => jobserver::ps::render_tree(&jobs, now, color, unicode),
            (false, false) => jobserver::ps::render(&jobs, now),
        };
        if args.watch && terminal {
            // Clears the screen, and moves the cursor to the top left.
            print!("\x1b[2J\x1b[H");
        }
        print!("{text}");
        let _ = io::stdout().flush();
        if !args.watch || jobs.is_empty() {
            return ExitCode::SUCCESS;
        }
        first = false;
        std::thread::sleep(interval);
    }
}

/// Prints the summary of a job of `root`. The exit status is 0, or 2 if no
/// job has the ID. It does not say whether the job succeeded.
fn jobserver_summary(root: &Root, args: &SummaryArgs) -> ExitCode {
    let now = chrono::Local::now().fixed_offset();
    match jobserver::summary::collect(root, &args.id, now, progress::process_alive) {
        Ok(Some(json)) => {
            match args.json {
                true => println!(
                    "{}",
                    serde_json::to_string_pretty(&json).expect("a JSON value serializes")
                ),
                false => print!("{}", jobserver::summary::render(&json)),
            }
            ExitCode::SUCCESS
        }
        Ok(None) => {
            print_error(&format!("no job has the ID {}", args.id));
            ExitCode::from(2)
        }
        Err(err) => {
            print_error(&format!("cannot read the job {}: {err}", args.id));
            ExitCode::FAILURE
        }
    }
}

/// Prints the log of a job of `root`. The exit status is 2 if no job has
/// the ID. With --follow, it is 0 for a job that ends in done/, else 1.
fn jobserver_logs(root: &Root, args: &LogsArgs) -> ExitCode {
    use jobserver::logs::{self, Follower, Printed};

    let id = &args.id;
    let not_found = || {
        print_error(&format!("no job has the ID {id}"));
        ExitCode::from(2)
    };
    let read_error = |err: io::Error| {
        print_error(&format!("cannot read the log of {id}: {err}"));
        ExitCode::FAILURE
    };
    if args.all {
        return match logs::list(root, id) {
            Ok(lines) if lines.is_empty() => not_found(),
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                ExitCode::SUCCESS
            }
            Err(err) => read_error(err),
        };
    }
    let stdout = io::stdout();
    let mut out = stdout.lock();
    if !args.follow {
        return match logs::print(root, id, args.tail, &mut out) {
            Ok(Printed::NotFound) => not_found(),
            Ok(Printed::Log(_)) => ExitCode::SUCCESS,
            Ok(Printed::NoLog(folder)) => {
                print_warning(&format!(
                    "{id} is in {}/, and it has no log yet",
                    folder.name()
                ));
                ExitCode::SUCCESS
            }
            Err(err) => read_error(err),
        };
    }
    let server_running = || {
        matches!(
            jobserver::view::server_state(root, progress::process_alive),
            jobserver::view::Server::Running { .. }
        )
    };
    let parts = Follower {
        sleep: &mut || std::thread::sleep(logs::FOLLOW_INTERVAL),
        server_running: &server_running,
        warn: &mut |text: &str| print_warning(text),
    };
    match logs::follow(root, id, args.tail, &mut out, parts) {
        Ok(None) => not_found(),
        Ok(Some(jobserver::Folder::Done)) => ExitCode::SUCCESS,
        Ok(Some(_)) => ExitCode::FAILURE,
        Err(err) => read_error(err),
    }
}

/// Runs the job server of `root` until a signal stops it.
#[cfg(unix)]
fn jobserver_start(root: Root, args: &StartArgs) -> Result<(), String> {
    use jobserver::launch::ProcessLauncher;
    use jobserver::lock::{LOCK_WAIT, ServerLock};
    use jobserver::server::{JobServer, install_stop_handler};

    // A job runs in its `workdir`, so the paths in the root that it gets
    // must not be relative to the working directory of the server.
    // `absolute` fails only on an empty path, which clap refuses.
    let path = std::path::absolute(root.path()).unwrap_or(root.path().to_path_buf());
    let root = Root::new(path);
    let now = chrono::Local::now().fixed_offset();
    std::fs::create_dir_all(root.path())
        .map_err(|err| format!("cannot make {}: {err}", root.path().display()))?;
    let lock = ServerLock::acquire(&root, now, LOCK_WAIT)?;
    let mut config = jobserver::ServerConfig::read(&root)?;
    if let Some(poll) = &args.poll {
        config
            .set("poll", poll)
            .map_err(|err| format!("--poll: {err}"))?;
    }
    if let Some(max) = &args.max_jobs_running {
        config
            .set("max_jobs_running", max)
            .map_err(|err| format!("--max-jobs-running: {err}"))?;
    }
    for (key, flag, value) in [
        ("on_failed_job", "--on-failed-job", &args.on_failed_job),
        ("clean_done_job", "--clean-done-job", &args.clean_done_job),
        (
            "clean_cancelled_job",
            "--clean-cancelled-job",
            &args.clean_cancelled_job,
        ),
    ] {
        if let Some(value) = value {
            config
                .set(key, value)
                .map_err(|err| format!("{flag}: {err}"))?;
        }
    }
    config.ignore_failed_job |= args.ignore_failed_jobs;
    let (stop, force) = install_stop_handler();
    let launcher = ProcessLauncher::current();
    let mut server = JobServer::new(root, config, Box::new(launcher)).echo(true);
    server
        .start_up()
        .map_err(|err| format!("cannot prepare the root: {err}"))?;
    server.run(stop, force);
    drop(lock);
    Ok(())
}

#[cfg(not(unix))]
fn jobserver_start(_root: Root, _args: &StartArgs) -> Result<(), String> {
    Err("the job server runs only on Unix".to_string())
}

/// The longest time that `stop` waits for the server to stop. It is longer
/// than `SHUTDOWN_WAIT`, the time that the server gives its running jobs.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(40);

/// Stops the server of `root`, and returns its PID.
#[cfg(unix)]
fn jobserver_stop(root: &Root) -> Result<u32, String> {
    jobserver::lock::stop(root, STOP_WAIT, jobserver::lock::terminate)
}

#[cfg(not(unix))]
fn jobserver_stop(_root: &Root) -> Result<u32, String> {
    Err("the job server runs only on Unix".to_string())
}
