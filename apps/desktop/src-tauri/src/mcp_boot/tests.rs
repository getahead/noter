use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use noter_core::{CoreDeps, EventEmitter, SystemClock};

use super::{open_core, with_bundled_mcp};

struct NoEvents;

impl EventEmitter for NoEvents {
    fn emit(&self, _: &'static str, _: serde_json::Value) {}
}

fn deps() -> CoreDeps {
    CoreDeps::new(Arc::new(SystemClock), Arc::new(NoEvents))
}

#[test]
fn desktop_deps_use_the_bundled_mcp_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let macos = dir.path().join("Noter.app/Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    let exe = macos.join("Noter");
    let mcp = macos.join("noter-mcp");

    assert_eq!(with_bundled_mcp(deps(), None).mcp_binary, None);
    assert_eq!(with_bundled_mcp(deps(), Some(&exe)).mcp_binary, None);
    std::fs::create_dir(&mcp).unwrap();
    assert_eq!(with_bundled_mcp(deps(), Some(&exe)).mcp_binary, None);
    std::fs::remove_dir(&mcp).unwrap();
    std::fs::write(&mcp, []).unwrap();
    assert_eq!(with_bundled_mcp(deps(), Some(&exe)).mcp_binary, Some(mcp));
}

#[tokio::test]
async fn desktop_boot_starts_a_private_mcp_socket() {
    // Keep the address within sockaddr_un's path limit, including on macOS.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let socket = dir.path().join("run/core.sock");
    let runtime = tokio::runtime::Handle::current();
    let core = open_core(dir.path(), deps(), None, &runtime, |_| {}).unwrap();

    // Boot schedules the bind in the background. The task completes the bind and chmod
    // in the same poll on this test's current-thread runtime.
    tokio::time::timeout(Duration::from_secs(3), async {
        while !socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("desktop boot did not create the MCP socket");
    let metadata = std::fs::metadata(&socket).unwrap();
    assert!(metadata.file_type().is_socket());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    drop(UnixStream::connect(&socket).expect("desktop MCP socket refused a connection"));

    core.shutdown().await;
    assert!(!socket.exists());
}
