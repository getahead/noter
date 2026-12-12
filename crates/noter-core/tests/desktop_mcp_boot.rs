// The desktop crate is macOS-only. Exercise the exact window-free host wiring and its
// tests in the Linux workspace too, without linking Tauri or macOS frameworks.
#[path = "../../../apps/desktop/src-tauri/src/mcp_boot/mod.rs"]
mod mcp_boot;
