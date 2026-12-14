# Changelog

All notable changes to Pi Monitor. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[semantic versioning](https://semver.org/).

## [2.0.0] - 2026-12-14

Both ends rewritten in Rust. The interface and the API are unchanged, so phones, browsers and
existing data keep working.

### Added

- **Rust server** (`pi-server-rs/`): a single 1.6 MB binary that replaces `pi_monitor.py`. Same
  API, same files (`token`, `history.db`, `web/`), same environment variables. Uses 3.2 MB of RAM
  instead of 28 MB. Unit tests for the parsing of `/proc/stat`, `vcgencmd` output, history buckets,
  the token encoding and the static path check.
- **Rust Windows app** (`desktop-rs/`, Tauri 2): polling, alerts, alert log, tray icon, menus,
  global shortcuts, start with Windows and notifications now run in Rust. 1.4 MB installer instead
  of 116 MB. Unit tests for settings merging and alert logic.
- Settings, connection and alert log of 1.x are imported on the first start.
- Hardened systemd unit: `NoNewPrivileges=yes`, `MemoryMax=64M`.
- GitHub Actions workflow that tests and builds the server (ARM64) and the Windows app.
- `CHANGELOG.md`, `LICENSE` (MIT), new README.

### Changed

- Closing the main window destroys it instead of hiding it. In the tray, the app is a single
  4.5 MB process (1.x: 4 processes, 379 MB).
- The window and the widgets share one WebView2 renderer and run without a GPU process.
- The main window has a native title bar and opens centered.

### Fixed

- Numbers replayed their count-up animation every 2 seconds even when the value had not changed.
  Widgets went from 19.5 % to 6.9 % of a CPU core. Also applies to the PWA.
- Endless animations (pulsing status dot) inside transparent widgets made Windows recompose the
  widget on every frame. Widgets now animate only when a value changes.
- A widget saved on another screen or at another display scale could open off screen. Its position
  is now kept inside the visible area.
- The server now lists network interfaces in a fixed order (Ethernet, Wi-Fi, Tailscale).

### Removed

- Clicking a notification no longer opens the alerts page (not available in Tauri on Windows).

## [1.0.0] - 2026-11-08

First release.

### Added

- Python server with no dependencies: sampling every 5 seconds, 7 days of SQLite history, JSON
  API behind a random token, rate limit on wrong tokens, serves the web interface.
- Interactive interface where the drawing of the Pi is the dashboard, with history charts, zoom,
  draggable alert thresholds, command palette and mobile gestures.
- Installable PWA for phones, Mac and Linux.
- Electron app for Windows: tray icon, three widgets, alerts in the background, `Ctrl+Alt+P` and
  `Ctrl+Alt+W`, home network first then Tailscale.
- Longer timeouts and tolerance of two missed polls in a row, for unstable Wi-Fi.

[2.0.0]: https://github.com/n1motv/pi-monitor/compare/v1.0.0...v2.0.0
[1.0.0]: https://github.com/n1motv/pi-monitor/releases/tag/v1.0.0
