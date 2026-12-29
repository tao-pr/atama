//! Atama: automation pipeline as code, defined in markdown.

pub mod actor;
pub mod agent_loop_claude;
pub mod agent_loop_openai_compat;
pub mod budget_block;
pub mod download;
pub mod executor;
mod http;
pub mod job;
pub mod jobserver;
pub mod long_loop;
pub mod loop_block;
pub mod parser;
pub mod passer;
pub mod printer;
pub mod profile;
pub mod progress;
pub mod protect;
pub mod run_summary;
pub mod sandbox;
pub mod schema;
pub mod signals;
pub mod status_tree;
pub mod tavily;
pub mod tools;
pub mod websearch;

pub use actor::Actor;
pub use agent_loop_openai_compat::AgentToolLoop;
pub use executor::{
    ActionRunner, ActorRunner, DryRunner, Executor, JobOutcome, JobReport, TaskReport, TaskStatus,
};
pub use job::{Event, Hook, Job, SkipIf, Task, Trigger};
pub use parser::{ParseError, ParseWarning, parse_job, parse_job_with_warnings};
pub use passer::Passer;
pub use printer::{
    TIMESTAMP_FORMAT, color_allowed, format_error, format_job, format_warning, local_timestamp,
    print_error, print_job, print_warning, use_color,
};
pub use progress::Progress;
