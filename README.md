# DRASHYAM

A blazing-fast, zero-telemetry Terminal User Interface for searching and streaming
movies, TV shows, and anime — directly into local hardware players (**mpv**, **VLC**,
**IINA**) with zero browser ads or popups.

Built with **Rust** (`ratatui` + `tokio` + `reqwest`/`rustls`), cross-platform:
Windows, macOS, Linux, and Android/Termux.

## Features

- **Keyless metadata** via Stremio's public Cinemeta API (posters, seasons,
  episodes, IMDb IDs).
- **Parallel stream racing** — Stremio addons + declarative native scrapers race
  concurrently; results appear progressively as each provider responds.
- **Hot-swappable providers** — scraper domains, headers, and endpoints live in a
  remote `providers.json` (GitHub Raw) with a TTL-cached local fallback, so
  providers can be patched without releasing a new binary.
- **Universal player launcher** — auto-detects mpv/VLC/IINA and injects
  `Referer`/`User-Agent`/`Origin`/`Cookie` headers plus subtitle files using each
  player's exact CLI spec.
- **Auto-subtitles** — IMDb-based subtitle resolution (Wyzie Subs by default),
  downloaded to a local cache and passed to the player.
- **Terminal cover art** — Kitty/Sixel/iTerm2 graphics protocols with automatic
  Unicode half-block TrueColor fallback (works on Windows Terminal, WezTerm,
  Ghostty, and classic terminals).
- **Watch history, favorites, resume positions** — stored locally in
  `~/.config/drashyam/`.
- **Multi-segment downloader** — HTTP range-request parallel downloads with
  pause/resume via `.part` files.
- **In-app self-updater** — silent GitHub Releases check with a one-key update
  banner.
- **Zero telemetry** — no analytics, no tracking, no phone-home besides the
  providers you configure.

## Install

### One-liners

**Linux / macOS / Termux:**
```sh
curl -fsSL https://raw.githubusercontent.com/kartikkparik/drashyam/main/install.sh | bash
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/kartikkparik/drashyam/main/install.ps1 | iex
```

### From source

```sh
git clone https://github.com/kartikkparik/drashyam
cd drashyam
cargo build --release
./target/release/drashyam
```

Requires the Rust toolchain (`rustup`) and, on Windows, MSVC Build Tools or
MinGW-w64.

## Usage

```
drashyam [--addons url1,url2] [--no-update-check] [--config-dir]
```

| Key | Action |
|-----|--------|
| `j`/`k` or `↑`/`↓` | Navigate |
| `Enter` | Select / play |
| `Esc` | Back |
| `q` | Quit |
| `f` | Toggle favorite (details screen) |
| `r` | Refresh details |
| `u` | Check for updates (home screen) |
| `n` | Play without subtitles |

## Configuration

All state lives in `~/.config/drashyam/`:

- `config.json` — user settings (extra Stremio addons, player preference,
  download dir, subtitle languages).
- `providers.json` — cached copy of the remote provider rules (auto-synced).
- `history.json` / `favorites.json` — watch history and favorites.
- `subs/` — downloaded subtitle cache.

To add a Stremio addon, either pass `--addons https://.../manifest.json` or add
it to `stremio_addons` in `config.json`.

## Architecture

```
src/
├── main.rs               # CLI, terminal setup, event loop
├── app.rs                # TUI state machine
├── ui/                   # ratatui views + terminal art renderer
├── providers/
│   ├── cinemeta.rs       # keyless metadata / IMDb resolver
│   ├── stremio.rs        # Stremio addon protocol client
│   ├── native_scraper.rs # declarative rule-driven HTTP/HTML scraper
│   ├── remote_sync.rs    # hot-swappable providers.json fetcher & cache
│   └── mod.rs            # parallel racing orchestrator
├── subtitles/            # IMDb-based subtitle search & downloader
├── player/               # cross-platform player detector & spawner
├── downloader/           # multi-segment HTTP range downloader
├── storage/              # config / history / favorites / provider cache
└── updater.rs            # GitHub Releases self-updater
```

## Provider rules (`providers.json`)

The remote `providers.json` schema supports:

- `stremio_addons` — community addon manifest URLs.
- `scrapers[]` — declarative rules: `url_template` (with `{query}` `{imdb}`
  `{tmdb}` `{year}` `{type}` `{id}` `{season}` `{episode}` placeholders),
  `method`, `headers`, `stream_patterns` (regex), `json_paths`,
  `stream_headers`, `timeout_secs`, `quality_keywords`, `media_types`
  (`["movie"]`/`["series"]` restriction), and `url_must_match` (regex each
  extracted URL must match — e.g. episode filters). Relative URLs extracted
  from directory-listing pages are resolved against the request URL.

Out of the box, `providers.json` ships working keyless direct-HTTP scrapers
(**Vidzee**, **VidPrime**) that resolve `.m3u8` streams by TMDB ID, plus the
Torrentio Stremio addon for torrent/debrid users. Streams are tagged
`[HTTP]`/`[MAGNET]` in the picker; `magnet:` links are blocked with a
helpful message unless a torrent bridge (`peerflix`) is installed.

Scrapers are intentionally generic: they extract direct `.m3u8`/`.mp4` URLs
and attach configured headers. Point them at sources you have the right to use.

## License

MIT
