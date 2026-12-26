# Dependencies

Every direct dependency of the three crates, with its reason. A new one needs a row here; a
test (`crates/upscaler-core/tests/dependency_docs.rs`) fails when the table and the
`Cargo.toml` files differ. `core`, `app` and `mcp` are `upscaler-core`, `upscaler-manager`
and `upscaler-mcp`.

| Dependency | Used by | Why |
| --- | --- | --- |
| `upscaler-core` | app, mcp | The shared logic (this repository). |
| `serde` | core, app, mcp | Derives the types of the config, manifests, caches, command output and MCP parameters. |
| `serde_json` | core, app, mcp | Reads and writes those files and the `--json` and MCP answers. |
| `thiserror` | core | Error enums with their messages. |
| `sha2` | core | SHA-256 of downloads, installed files, backup folder names and the icon name. |
| `hex` | core | Writes hashes as hexadecimal text. |
| `md-5` | core | The DLSS Swapper index publishes MD5 hashes of its files. |
| `regex` | core | Version strings, ini keys, Steam library files and scan exclusion rules. |
| `rusqlite` | core | Reads the Lutris library, an SQLite database. SQLite is compiled in. |
| `ureq` | core | HTTP client, without an async runtime; proxy and gzip support. |
| `rustls` | core | TLS with the `ring` provider, so nothing needs OpenSSL. |
| `zip` | core | Release archives and imported zips. |
| `sevenz-rust2` | core, core (dev) | 7z releases and AMD's driver installer; tests also build 7z files with it. |
| `libc` | core | Linux only: controller ioctls and polling, and local time in the log. |
| `winreg` | core | Windows only: the registry lists launchers' games, Steam's folder and graphics cards. |
| `tempfile` | core (dev), mcp (dev) | Scratch folders in disk tests. |
| `slint` | app | The user interface. |
| `image` | app | Decodes JPEG and PNG cover art off the interface thread. |
| `png` | app | Writes screenshots; only with the `screenshots` feature. |
| `slint-build` | app (build) | Compiles the `.slint` files and embeds fonts and icons. |
| `winresource` | app (build) | Icon and version details of the Windows executable. |
| `i-slint-backend-testing` | app (dev) | Builds the window without a display so tests can press its buttons. |
| `rmcp` | mcp | The Model Context Protocol server. |
| `tokio` | mcp | The async runtime `rmcp` needs. |

Outside Cargo: the omniloader is built with MinGW-w64 and tested with Wine, and vendors
AMD's `ffx_api.h` (MIT). Licences of everything shipped are in
[THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
