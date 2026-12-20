//! The app-server process (CODEX_RUNTIME_REFERENCE.md §2): its command line,
//! over the shared JSON-RPC client in `aspen_core::jsonrpc`.

use std::path::PathBuf;

pub use aspen_core::jsonrpc::{Inbound, Launch, RpcClient, RpcError};

/// How to launch the app server.
#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub codex_bin: String,
    pub cwd: PathBuf,
    /// `-c key=value` overrides (TOML values), e.g. the trust for the cwd.
    pub config_overrides: Vec<(String, String)>,
    pub extra_env: Vec<(String, String)>,
    pub extra_args: Vec<String>,
}

impl ProcessSpec {
    /// The launch: `codex app-server --listen stdio://` with the overrides.
    pub fn launch(&self) -> Launch {
        let mut args: Vec<String> = vec!["app-server".into(), "--listen".into(), "stdio://".into()];
        for (k, v) in &self.config_overrides {
            args.push("-c".into());
            args.push(format!("{k}={v}"));
        }
        args.extend(self.extra_args.iter().cloned());
        Launch {
            program: self.codex_bin.clone(),
            args,
            cwd: self.cwd.clone(),
            env: self.extra_env.clone(),
            env_remove: Vec::new(),
            harness: "codex".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_server_command_line() {
        let l = ProcessSpec {
            codex_bin: "codex".into(),
            cwd: PathBuf::from("/r"),
            config_overrides: vec![("a.b".into(), "1".into())],
            extra_env: vec![],
            extra_args: vec!["--x".into()],
        }
        .launch();
        assert_eq!(
            l.args,
            ["app-server", "--listen", "stdio://", "-c", "a.b=1", "--x"]
        );
        assert_eq!(l.harness, "codex");
    }
}
