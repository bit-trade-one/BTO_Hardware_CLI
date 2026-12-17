//! ADIR01P USB赤外線リモコンアドバンス（記憶したリモコン信号の送信）。

pub mod cli;
pub mod device;
pub mod mcp;
pub mod mock;
pub mod ops;
pub mod protocol;
pub mod signals;

use std::sync::Arc;
use std::time::Duration;

use clap::{ArgMatches, Args, Command, CommandFactory, FromArgMatches};

use crate::error::{Error, Result};
use crate::products::{Global, Listed, McpGlobal, Product, ProductServer};

pub const ID: &str = "adir01p";
pub const TITLE: &str = "ADIR01P（USB赤外線リモコンアドバンス）";

pub struct Adir01p;

/// `list` の 1 台分を、製品をまたいだ一覧の形にする。
pub fn listed(d: &ops::DeviceSummary) -> Listed {
    Listed::new(
        ID,
        serde_json::to_value(d).unwrap(),
        d.info.model.to_string(),
        format!(
            "bto_hardware adir01p -d {}{}",
            d.info.path,
            d.error
                .as_deref()
                .map(|e| format!("  （{e}）"))
                .unwrap_or_default()
        ),
    )
}

fn bad_matches(e: clap::Error) -> Error {
    Error::InvalidArgument(e.to_string())
}

impl Product for Adir01p {
    fn id(&self) -> &'static str {
        ID
    }

    fn alias(&self) -> &'static str {
        "ir"
    }

    fn title(&self) -> &'static str {
        TITLE
    }

    fn cli_command(&self) -> Command {
        cli::Cli::command()
    }

    fn run_cli(&self, m: &ArgMatches, g: &Global) -> Result<i32> {
        let c = cli::Cli::from_arg_matches(m).map_err(bad_matches)?;
        cli::run(c, g)
    }

    fn augment_mcp_args(&self, cmd: Command) -> Command {
        cli::McpArgs::augment_args(cmd)
    }

    fn mcp_server(&self, m: &ArgMatches, g: &McpGlobal) -> Result<Arc<dyn ProductServer>> {
        let a = cli::McpArgs::from_arg_matches(m).map_err(bad_matches)?;
        let cfg = mcp::Config {
            backend: Arc::from(ops::backend_from_env()?),
            device: a.adir01p_device,
            signals: a.adir01p_signals,
            timeout: g.timeout,
            read_only: g.read_only,
            allow_signals: a.adir01p_allow_signals,
        };
        Ok(Arc::new(mcp::IrServer::new(cfg)))
    }

    fn list_devices(&self, timeout: Duration) -> Result<Vec<Listed>> {
        let backend = ops::backend_from_env()?;
        Ok(ops::list(backend.as_ref(), timeout)?
            .iter()
            .map(listed)
            .collect())
    }
}
