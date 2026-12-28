use super::{Context, Registration};
use orion_domain::Phase;
use orion_errors::Result;
pub enum Execution<'a> {
    Component(&'a str),
    Process(&'a [&'a str]),
}
#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: i32,
}
/// Each method must validate ownership and bound work before acting.
pub trait Backend: Send {
    fn registration(&self) -> Registration;
    fn create(&mut self, ctx: Context) -> Result<()>;
    fn inspect(&self, ctx: Context) -> Result<Phase>;
    fn exec(&mut self, ctx: Context, execution: Execution<'_>, max_bytes: usize) -> Result<Output>;
    fn rewind(&mut self, ctx: Context) -> Result<()>;
    fn clone_template(&mut self, source: Context, destination: Context) -> Result<()>;
    fn hibernate(&mut self, ctx: Context) -> Result<()>;
    fn restore(&mut self, ctx: Context) -> Result<()>;
    fn terminate(&mut self, ctx: Context) -> Result<()>;
}
