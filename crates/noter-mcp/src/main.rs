//! The `noter-mcp` binary: argv[1] (or `NOTER_MCP_CONFIG`) is the Noter-written run config,
//! `NOTER_MCP_TOKEN` the run's token. Exits 2 on a start failure; diagnostics are fixed words.

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // External mode, started by an MCP client: `noter-mcp --external [SOCKET]` with the grant
    // token in `NOTER_MCP_TOKEN`; the socket is the argument, else `NOTER_MCP_SOCKET`, else the
    // default `~/Library/Application Support/Noter/run/core.sock`.
    if std::env::args().nth(1).as_deref() == Some("--external") {
        let socket = std::env::args()
            .nth(2)
            .or_else(|| std::env::var("NOTER_MCP_SOCKET").ok())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| {
                    std::path::PathBuf::from(home)
                        .join("Library/Application Support/Noter/run/core.sock")
                })
            });
        let (Some(socket), Ok(token)) = (socket, std::env::var("NOTER_MCP_TOKEN")) else {
            eprintln!("noter-mcp: missing socket or token");
            std::process::exit(2);
        };
        if let Err(what) =
            noter_mcp::run_external(socket, token, tokio::io::stdin(), tokio::io::stdout()).await
        {
            eprintln!("noter-mcp: {what}");
            std::process::exit(2);
        }
        return;
    }
    let path = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("NOTER_MCP_CONFIG").ok());
    let token = std::env::var("NOTER_MCP_TOKEN").ok();
    let (Some(path), Some(token)) = (path, token) else {
        eprintln!("noter-mcp: missing config path or token");
        std::process::exit(2);
    };
    if let Err(what) = noter_mcp::run(&path, token, tokio::io::stdin(), tokio::io::stdout()).await {
        eprintln!("noter-mcp: {what}");
        std::process::exit(2);
    }
}
