//! Weavr command line and terminal interface: surfaces of the local service, `weavr-core`.

mod access;
pub mod agents;
pub mod attach;
mod browsers;
pub mod commands;
mod help;
mod inbox;
mod language;
mod login;
mod mcp;
pub mod messages;
pub mod output;
pub mod settings;
mod skill;
mod team;
pub mod tui;
mod update;

/// The local contract: speaking to the service, starting it, and where it keeps its state.
pub use weavr_client as ipc;
pub mod client {
    pub use weavr_client::{connect_or_start, update_alone};
}
pub mod paths {
    pub use weavr_client::StatePaths;
}

/// The account as every surface may read it; only the service writes it.
pub mod account {
    pub use weavr_client::{Account, account_file, load_account as load};
}

/// What the relay said instead of doing it.
mod remote {
    pub use weavr_client::RelayError as RemoteError;
}

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Top-level command line of `weavr`. What a person reads about it, here and in the enums below,
/// is in the message catalogs: see `help`.
#[derive(Debug, Parser)]
#[command(name = "weavr", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Sessions {
        #[arg(long)]
        json: bool,
    },
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    Agents {
        #[command(subcommand)]
        action: Option<AgentsAction>,
        #[arg(long)]
        json: bool,
    },
    Ask {
        target: String,
        question: String,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    Skill {
        #[command(subcommand)]
        action: Option<SkillAction>,
        #[arg(long)]
        json: bool,
    },
    Mcp,
    Login {
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, hide = true)]
        dev: Option<String>,
    },
    Logout,
    Whoami,
    Devices {
        #[command(subcommand)]
        action: Option<DevicesAction>,
        #[arg(long)]
        json: bool,
    },
    #[command(
        group = clap::ArgGroup::new("what").required(true).args(["session", "workspace", "everything"])
    )]
    Grant {
        grantee: String,
        session: Option<String>,
        #[arg(long, value_name = "FOLDER", num_args = 0..=1, default_missing_value = ".")]
        workspace: Option<PathBuf>,
        #[arg(long)]
        everything: bool,
        #[arg(long)]
        ask: bool,
        #[arg(long = "capability", value_name = "CAPABILITY")]
        capabilities: Vec<String>,
        #[arg(long)]
        duration: Option<String>,
        #[arg(long, value_name = "WHAT")]
        approve: Option<String>,
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    Grants {
        #[arg(long)]
        json: bool,
    },
    Revoke {
        #[arg(num_args = 0..=2, value_name = "TARGETS")]
        targets: Vec<String>,
        #[arg(long, value_name = "FOLDER", num_args = 0..=1, default_missing_value = ".")]
        workspace: Option<PathBuf>,
        #[arg(long, conflicts_with = "workspace")]
        everything: bool,
        #[arg(long)]
        capability: Option<String>,
        #[arg(long)]
        all: bool,
    },
    Inbox {
        #[command(subcommand)]
        action: Option<InboxAction>,
        #[arg(long)]
        json: bool,
    },
    Conversation {
        #[command(subcommand)]
        action: ConversationAction,
    },
    Remote {
        #[command(subcommand)]
        action: Option<RemoteAction>,
        #[arg(long)]
        json: bool,
    },
    Teams {
        #[arg(long)]
        json: bool,
    },
    Team {
        #[command(subcommand)]
        action: TeamAction,
    },
    Update {
        #[arg(long, conflicts_with_all = ["on", "off"])]
        check: bool,
        #[arg(long, conflicts_with = "off")]
        on: bool,
        #[arg(long)]
        off: bool,
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
}

#[derive(Debug, Subcommand)]
pub enum SessionAction {
    Start {
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_name = "FOLDER")]
        cwd: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        #[arg(last = true)]
        command: Vec<String>,
    },
    Terminate {
        target: String,
        #[arg(long)]
        yes: bool,
    },
    Attach {
        target: String,
    },
    Rename {
        target: String,
        alias: String,
    },
    Describe {
        target: String,
        #[arg(required_unless_present = "clear")]
        text: Option<String>,
        #[arg(long, conflicts_with = "text")]
        clear: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DevicesAction {
    Rename {
        device: String,
        name: String,
    },
    Remove {
        device: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum InboxAction {
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    Accept {
        id: String,
    },
    Decline {
        id: String,
    },
    Release {
        id: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    Discard {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConversationAction {
    List {
        #[arg(long)]
        json: bool,
    },
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    Cancel {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TeamAction {
    Create {
        name: String,
        #[arg(long)]
        json: bool,
    },
    Use {
        team: String,
    },
    Sessions {
        #[arg(long)]
        json: bool,
    },
    Members {
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Invite {
        login: Option<String>,
        #[arg(long)]
        open: bool,
        #[arg(long)]
        expires: Option<String>,
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Invites {
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Uninvite {
        invite: String,
        #[arg(long)]
        team: Option<String>,
    },
    Join {
        code: String,
    },
    Role {
        login: String,
        role: String,
        #[arg(long)]
        team: Option<String>,
    },
    Remove {
        login: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        team: Option<String>,
    },
    Leave {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        team: Option<String>,
    },
    Transfer {
        login: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        team: Option<String>,
    },
    Rename {
        name: String,
        #[arg(long)]
        team: Option<String>,
    },
    Delete {
        #[arg(long)]
        confirm: Option<String>,
        #[arg(long)]
        team: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum RemoteAction {
    On,
    Off,
    Pair,
    Forget { browser: String },
}

#[derive(Debug, Subcommand)]
pub enum SkillAction {
    Install {
        #[arg(long)]
        force: bool,
    },
    Remove {
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentsAction {
    Start {
        tool: String,
        task: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Wait {
        target: String,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    Features {
        target: String,
        #[arg(long)]
        json: bool,
    },
    Explain {
        target: String,
        #[arg(long)]
        json: bool,
    },
    Template {
        tool: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceAction {
    Open {
        path: Option<PathBuf>,
    },
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DaemonAction {
    Stop {
        #[arg(long)]
        yes: bool,
    },
    #[command(hide = true)]
    Run,
}
