# Network connections

Upscaler Manager has no telemetry and no accounts. This is every connection it can make.
Each one can be turned off in Settings unless marked otherwise. The same list is shown
in Settings > Network (it comes from `net::connections()` in `upscaler-core`, and a test
keeps the two in step).

Every request carries the same User-Agent, `UpscalerManager/<app version>`, and nothing
else about you or your computer: no name, no machine name, no system details, no id.
Nothing is installed without you pressing a button. The automatic connections below only
fetch lists and cover art.

| Host | Why | When | Setting |
| --- | --- | --- | --- |
| api.github.com | Check this app's own repository (solxii/upscaler-manager) for a newer release | At startup and every 6 hours while the app is open. The Testing update channel also looks at testing builds | `CheckAppUpdates` |
| api.github.com | List releases of OptiScaler, fakenvapi, OptiPatcher and other components | At startup, and when a list is needed, at most every 15 minutes | `CheckComponentReleases` |
| github.com, objects.githubusercontent.com, release-assets.githubusercontent.com | Download a component or an app update you chose to install | Only when you press install or update | Only on request |
| beeradmoore.github.io, dlss-swapper-downloads.beeradmoore.com | List and download archived DLSS, XeSS and FidelityFX DLLs (DLSS Swapper archive) | The index at startup and when you open a game, files when you press download | `SwapRepositoryDownloads` |
| api.github.com, github.com, release-assets.githubusercontent.com | Community FSR 4 builds from OptiScaler-Extras (Agustinm28/OptiScaler-Extras) | The list together with the component releases above, the file when you install one | `SourceOptiScalerExtras` |
| api.github.com, github.com, release-assets.githubusercontent.com | Community FSR 4 builds from the FSR 4 shader overrides (zgauthier2000) | The list when you open a game, the file when you install one | `SourceFsr4ShaderOverrides` |
| cdn.cloudflare.steamstatic.com | Cover art for Steam games that Steam has not stored on this computer | While the game list loads, once per game, again after 30 days | `DownloadCoverArt` |

## Notes

- Proxy: `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` are honoured. There is no proxy
  control in the app; to name one in `config.json`, set `UseSystemProxy` to `false` in
  its `Network` block, with `ProxyType` (`HTTPS` or `SOCKS5`), `ProxyHost` and `ProxyPort`.
  Certificates are checked against the system certificate store.
- `SourceOptiScalerExtras` is off in a new install. Off stops the builds being offered and
  downloaded, and their list being read.
- GitHub allows a limited number of requests per hour without a token. Release lists are
  cached on disk and re-read with `ETag`, so an unchanged list is not downloaded again
  (GitHub promises that such an answer does not count against the limit only for requests
  with a token). If you set the environment variable `UPSCALER_MANAGER_GITHUB_TOKEN`,
  it is sent to api.github.com only, to raise that limit. It is never stored.
- Steam art already on disk (`appcache/librarycache`, and your own art in
  `userdata/*/config/grid`) is used first, with no connection at all.
- Known limit: a download from the DLSS Swapper archive is a volunteer-hosted file; the
  app checks it against the archive's published hash but cannot vouch for the host.
