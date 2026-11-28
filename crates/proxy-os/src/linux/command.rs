use crate::error::OsProxyError;

pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealCommandRunner;

impl CommandRunner for RealCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        let resolved = crate::exec::resolve_allowed_binary(program)?;
        crate::exec::run_os_process(&resolved, args)
    }
}
