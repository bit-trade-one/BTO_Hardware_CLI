//! ADUBRU 汎用USB接続リレー制御基板（ADUBRU5 / ADUBRU9）。

pub mod cli;
pub mod device;
pub mod mcp;
pub mod mock;
pub mod ops;
pub mod protocol;

use std::sync::Arc;
use std::time::Duration;

use clap::{ArgMatches, Args, Command, CommandFactory, FromArgMatches};

use crate::error::{Error, Result};
use crate::products::{Global, Listed, McpGlobal, Product, ProductServer};

pub const ID: &str = "adubru";
pub const TITLE: &str = "ADUBRU（USB 接続リレー制御基板）";

pub struct Adubru;

/// `list` の 1 台分を、製品をまたいだ一覧の形にする。
pub fn listed(d: &ops::DeviceSummary) -> Listed {
    Listed::new(
        ID,
        serde_json::to_value(d).unwrap(),
        d.info.label(),
        format!(
            "bto_hardware adubru -d {}:{}  pid=0x{:04X}  {}",
            d.info.model.channels(),
            d.info.id,
            d.info.pid,
            d.error.as_deref().unwrap_or(&d.info.path)
        ),
    )
}

fn bad_matches(e: clap::Error) -> Error {
    Error::InvalidArgument(e.to_string())
}

impl Product for Adubru {
    fn id(&self) -> &'static str {
        ID
    }

    fn alias(&self) -> &'static str {
        "relay"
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
            selector: a
                .adubru_device
                .as_deref()
                .map(device::Selector::parse)
                .transpose()?,
            timeout: g.timeout,
            read_only: g.read_only,
            allow_channels: a.adubru_allow_channels,
        };
        Ok(Arc::new(mcp::RelayServer::new(cfg)))
    }

    fn list_devices(&self, timeout: Duration) -> Result<Vec<Listed>> {
        let backend = ops::backend_from_env()?;
        Ok(ops::list(backend.as_ref(), timeout)?
            .iter()
            .map(listed)
            .collect())
    }
}
