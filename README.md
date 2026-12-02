<div align="center">

# DRASHYAM

**Terminal interface to find, download, and stream movies, TV shows, and live TV using local media players.**

[ English ](README.md) • [ বাংলা ](README_BN.md) • [ हिन्दी ](README_HI.md) • [ Español ](README_ES.md)

[![CI](https://img.shields.io/github/actions/workflow/status/kartik-pareek-ai/drashyam/ci.yml?branch=main&label=CI&logo=github&style=flat)](https://github.com/kartik-pareek-ai/drashyam/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg?style=flat)](#license)
</div>

## Features

- **Streaming:** Movies, TV series, anime, Asian dramas, and community Stremio addons across multiple native providers.
- **Live TV:** M3U playlist import with channel categories, EPG support, and search.
- **Resolution Picker:** Direct stream quality selection (`4K`, `1080p`, `720p`, `480p`, `Auto`) before playback.
- **Hardware Players:** Direct launch in `mpv`, `VLC`, or `IINA` with custom auth header and cookie forwarding.
- **Batch Downloader:** Multi-segment concurrent downloader with HTTP range pause and resume for episodes and full seasons.
- **Subtitle Picker:** Multi-language subtitle tracks extracted and selectable via an interactive picker before playback or download.
- **Terminal UI:** Vim navigation, mouse interaction, slash command palette (`/help`, `/settings`), and 9 built-in themes.
- **Cover Art:** Native Kitty, Sixel, and iTerm2 poster rendering with automatic text fallback.
- **Resume & Library:** Home deck with continue-watching timestamps, watch history, and favorites stored strictly on local disk. Zero telemetry.

## Prerequisites

- **Media Player:** `mpv`, `VLC`, or `IINA` (macOS) / any external video player (Android).
- **Posters:** Terminal with Sixel, Kitty, or iTerm2 support (Ghostty, Kitty, WezTerm, iTerm2, foot, Windows Terminal v1.22+).
- **DASH Downloads:** `yt-dlp` and `ffmpeg` (required only for DASH downloads).

## Installation

### macOS & Linux

Direct install via Terminal (no package manager needed):
```bash
curl -fsSL https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.sh | bash
```

### Windows

Direct install via PowerShell (no package manager needed):
```powershell
irm https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.ps1 | iex
```

> **SmartScreen prompt:** If Windows displays *"Windows protected your PC"*, click **More info** → **Run anyway**.

### Android (Termux)
```bash
pkg update && pkg install -y curl tar termux-tools termux-am
curl -fsSL https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.sh | bash
termux-setup-storage
```

<details>
<summary><b>Cargo & Source Build</b></summary>

```bash
cargo install drashyam --locked
```

From source:
```bash
git clone https://github.com/kartik-pareek-ai/drashyam.git
cd drashyam
cargo build --release --locked
```

</details>

<details>
<summary><b>Uninstall</b></summary>

Pass the uninstall flag directly (works even when the installer would otherwise offer an update):

macOS & Linux:
```bash
curl -fsSL https://raw.githubusercontent.com/kartik-pareek-ai/drashyam/main/install.sh | bash -s -- --uninstall
```

Windows (PowerShell, after downloading `install.ps1`):
```powershell
.\install.ps1 -Uninstall
```

Re-running the install command (`curl ... | bash` or `irm ... | iex`) also shows an uninstall menu option, but only when the installed version matches the release being installed — the flags above work in every case.

Or via package manager:
```bash
cargo uninstall drashyam    # Cargo
```

</details>

## Quick Start

```bash
drashyam
```

- Type to search, press `Enter` to play.
- Press `?` for shortcuts, or type `/settings` for preferences.

## Documentation

Full documentation in [`docs/`](docs/):

| Guide | Description |
| :--- | :--- |
| [Keyboard & Controls](docs/controls.md) | Keybindings, vim navigation, and shortcuts |
| [Configuration](docs/config.md) | Settings, themes, and environment variables |
| [Content Providers](docs/providers.md) | Native scrapers (MovieBox, 4KHDHub, Dramachi, BDIX) |
| [Stremio Addons](docs/addons-mode.md) | Community addon configuration and streaming |
| [Hardware Players](docs/players.md) | Player detection, launch options, and flags |
| [Live TV & IPTV](docs/tv-mode.md) | M3U playlist import and channel streaming |
| [Batch Downloads](docs/downloads.md) | HTTP range engine, pause, and resume |

## Contributing

Review [CONTRIBUTING.md](CONTRIBUTING.md) before submitting pull requests. Report bugs via [GitHub Issues](https://github.com/kartik-pareek-ai/drashyam/issues).

## Privacy

Zero telemetry, analytics, or user tracking. History, favorites, and config remain local.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

## Disclaimer

DRASHYAM does not host or store media. It plays publicly available streams. Users must comply with local laws.
