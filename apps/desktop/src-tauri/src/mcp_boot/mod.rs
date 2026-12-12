use std::path::Path;
use std::sync::Arc;

use noter_core::{BootError, Core, CoreDeps};
use tokio::runtime::Handle;

#[cfg(test)]
mod tests;

// @cpt-flow:cpt-noter-flow-core-mcp-start:p1
fn with_bundled_mcp(mut deps: CoreDeps, exe: Option<&Path>) -> CoreDeps {
    deps.mcp_binary = exe
        .and_then(Path::parent)
        .map(|dir| dir.join("noter-mcp"))
        .filter(|binary| binary.is_file());
    deps
}

/// Open the core, attach the host, then start the MCP listener without blocking boot on it.
pub(crate) fn open_core(
    dir: &Path,
    deps: CoreDeps,
    exe: Option<&Path>,
    runtime: &Handle,
    on_open: impl FnOnce(&Arc<Core>),
) -> Result<Arc<Core>, BootError> {
    let core = Arc::new(Core::open(dir, with_bundled_mcp(deps, exe))?);
    on_open(&core);
    let socket_core = core.clone();
    // @cpt-flow:cpt-noter-flow-core-external-mcp-authenticate:p1
    runtime.spawn(async move {
        if socket_core.serve_socket().await.is_err() {
            eprintln!("noter: could not start the MCP socket");
        }
    });
    Ok(core)
}
