// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Entry point of `upscaler-mcp`: parses the command line and serves MCP on stdin/stdout.

use upscaler_mcp::{Command, HELP, parse_args};

fn main() {
    match parse_args(std::env::args().skip(1)) {
        Ok(Command::Help) => println!("{HELP}"),
        Ok(Command::Version) => println!(
            "upscaler-mcp {}",
            upscaler_core::net::app_update::current_version()
        ),
        Ok(Command::Serve { allow_changes }) => {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("upscaler-mcp: could not start: {e}");
                    std::process::exit(1);
                }
            };
            if let Err(e) = runtime.block_on(upscaler_mcp::serve_stdio(allow_changes)) {
                eprintln!("upscaler-mcp: {e}");
                std::process::exit(1);
            }
        }
        Err(message) => {
            eprintln!("upscaler-mcp: {message}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}
