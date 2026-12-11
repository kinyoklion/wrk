//! `wrk inbox …`: what an agent runs to post its questions to the user's
//! inbox and mark them answered. Taught by the `wrk-inbox` skill.
//!
//! Every subcommand exits 0 outside wrk (no `WRK_SOCK`/`WRK_TAB`), printing
//! that nothing happened, so an agent following the skill outside wrk never
//! has a failure to handle.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;

use crate::ipc::{self, Request};

#[derive(Subcommand)]
pub enum InboxAction {
    /// Post one question or request to the user's inbox; prints its id. Post
    /// one item per question, after writing them in your reply as usual.
    Add {
        /// One line that reads well on its own, e.g. "Pick a migration
        /// strategy for users".
        title: String,
        /// The detail: options, context (markdown).
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the detail from a file (`-` for stdin).
        #[arg(long)]
        body_file: Option<PathBuf>,
    },
    /// This session's open items: `id<TAB>title`, one per line.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Mark these of this session's items answered.
    Resolve {
        #[arg(required = true)]
        ids: Vec<String>,
    },
}

/// Where to reach wrk, and as which tab; `None` outside wrk.
fn caller() -> Option<(PathBuf, String)> {
    let sock = std::env::var_os("WRK_SOCK").filter(|s| !s.is_empty())?;
    let tab = std::env::var("WRK_TAB").ok().filter(|s| !s.is_empty())?;
    Some((PathBuf::from(sock), tab))
}

pub fn cmd_inbox(action: InboxAction) -> Result<()> {
    let Some((sock, tab)) = caller() else {
        println!("not running under wrk; nothing done");
        return Ok(());
    };
    let call = |req: Request| ipc::call(Path::new(&sock), &req);
    match action {
        InboxAction::Add {
            title,
            body,
            body_file,
        } => {
            let body = match (body, body_file) {
                (Some(body), _) => body,
                (None, Some(path)) if path.as_os_str() == "-" => {
                    let mut s = String::new();
                    std::io::stdin().read_to_string(&mut s)?;
                    s
                }
                (None, Some(path)) => std::fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?,
                (None, None) => String::new(),
            };
            let reply = call(Request::InboxAdd(ipc::InboxAdd {
                tab,
                session_id: None,
                title,
                body,
            }))?;
            println!("{}", reply["id"].as_str().unwrap_or_default());
        }
        InboxAction::List { json } => {
            let reply = call(Request::InboxList(ipc::InboxList { tab }))?;
            let items = reply["items"].as_array().cloned().unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if items.is_empty() {
                println!("no open items");
            } else {
                for item in items {
                    println!(
                        "{}\t{}",
                        item["id"].as_str().unwrap_or_default(),
                        item["title"].as_str().unwrap_or_default()
                    );
                }
            }
        }
        InboxAction::Resolve { ids } => {
            let reply = call(Request::InboxResolve(ipc::InboxResolve { tab, ids }))?;
            println!(
                "resolved {}",
                reply["resolved"].as_u64().unwrap_or_default()
            );
        }
    }
    Ok(())
}
