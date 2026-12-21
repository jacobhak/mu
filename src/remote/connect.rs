//! `mu remote connect NAME ID` and `mu remote host NAME`: the raw protocol stream, over ssh to `mu attach --stdio ID`
//! and `mu host --stdio` there. This process becomes ssh, so mu's stdin and stdout are the stream.

use super::config;
use super::host;
use anyhow::Result;

pub fn connect(name: &str, id: &str) -> Result<i32> {
    let remotes = config::load();
    Err(host::exec(config::pick(&remotes, name)?.connect_command(id)))
}

pub fn host(name: &str) -> Result<i32> {
    let remotes = config::load();
    Err(host::exec(config::pick(&remotes, name)?.host_command()))
}
