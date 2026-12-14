<p align="center">
  <img src="docs/banner.svg" alt="Pi Monitor: your Raspberry Pi, live, from anywhere" width="100%">
</p>

<p align="center">
  <a href="https://github.com/n1motv/pi-monitor/actions/workflows/ci.yml"><img src="https://github.com/n1motv/pi-monitor/actions/workflows/ci.yml/badge.svg?branch=main" alt="Build status"></a>
  <a href="https://github.com/n1motv/pi-monitor/releases/latest"><img src="https://img.shields.io/github/v/release/n1motv/pi-monitor?color=e3b34c&label=download" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Rust-server%20%2B%20desktop-1b1f1c?logo=rust" alt="Written in Rust">
  <img src="https://img.shields.io/badge/Windows%20%C2%B7%20PWA-1b1f1c" alt="Windows app and installable web app">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-1b1f1c" alt="MIT license"></a>
</p>

<p align="center">
  <b>Watch your Raspberry Pi from Windows, your phone or any browser.</b><br>
  CPU, temperature, memory, network, disks, services and power, live and over 7 days,<br>
  with alerts and desktop widgets. It runs on almost nothing, on both ends.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#whats-new-in-20">What's new in 2.0</a> ·
  <a href="#using-the-windows-app">Windows app</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#security">Security</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/home-dark.png" alt="Pi Monitor dashboard: the Raspberry Pi board is the interface" width="100%">
</p>

## What it does

The drawing of the Pi is the interface: each part (processor, memory, network ports, SD card, SSD,
power, pins) is tied to a real measurement and opens its details when you click it.

|  |  |
|---|---|
| **Live** | CPU per core, RAM, temperature, network, disks, services, throttling and under-voltage |
| **History** | 1 h, 6 h, 24 h and 7 days, stored in SQLite on the Pi |
| **Interactive** | zoom on the chart with the mouse, drag the alert thresholds, command palette, gestures on mobile |
| **Alerts** | temperature, load, stopped service, under-voltage, with a log and a mute switch |
| **Everywhere** | one interface for the browser, the phone (installable PWA) and Windows |
| **Widgets** | three always-on-top desktop widgets: gauges, bar and temperature |

## What's new in 2.0

Version 2.0 rewrites both ends in Rust. The interface stays the same, so nothing changes in how
you use it, only in what it costs to run.

| Measured | 1.0 (Python + Electron) | 2.0 (Rust) |
|---|---|---|
| Server on the Pi | 28 MB of RAM | **3.2 MB** of RAM, 1.6 MB binary |
| Windows installer | 116 MB | **1.4 MB** |
| Windows app in the tray | 4 processes, 379 MB, 3.1 % CPU | **1 process, 4.5 MB, 0.05 % CPU** |
| Windows app with 2 widgets | 354 MB, 12.1 % CPU | **125 MB, 6.9 % CPU** |

<sub>Private memory and CPU time over 60 seconds, on a Windows 11 laptop and a Raspberry Pi 4 with
Debian 13, same settings for both versions. CPU is in percent of one core.</sub>

**Why it is so much lighter**

- **The core moved out of the browser.** Polling the Pi, computing alerts, the alert log, the tray
  icon and the notifications now run in a small Rust process instead of a Node.js main process.
- **Closing the window really closes it.** Electron kept the hidden window alive; 2.0 destroys it,
  so nothing but the Rust core stays in memory while the app sits in the tray.
- **One shared, lean web engine.** The window and the widgets use the WebView2 engine already in
  Windows, with one renderer process and no GPU process.
- **The server is a single static Rust binary**, with no interpreter to load.

**What was fixed along the way**

- **Numbers redrew for nothing.** Every number replayed its 500 ms count-up animation every
  2 seconds, even when the value had not changed: 30 frames per number for nothing. This alone
  took the widgets from 19.5 % to 6.9 % of a core, and it also helps the phone and web versions.
- **Endless animations in widgets.** A pulsing dot in a transparent window made Windows recompose
  the whole widget on every frame. Widgets now animate only when a value changes.
- **Widgets lost off screen.** A widget saved on another screen or at another scale now comes back
  inside the visible area.
- **Network interfaces in a fixed order.** The server always lists Ethernet, Wi-Fi then Tailscale.

Your 1.x settings, connection and alert log are picked up automatically the first time 2.0 starts.
See the [changelog](CHANGELOG.md) for every change.

## How it works

<p align="center">
  <img src="docs/how-it-works.svg" alt="The Raspberry Pi runs a Rust server that samples metrics every 5 seconds and keeps 7 days of history. Windows, phones and browsers reach it over Tailscale HTTPS or the local network." width="100%">
</p>

## Quick start

You need:

- A Raspberry Pi with a 64-bit OS. The ready-made server binary is built for Debian 13 (trixie)
  on `aarch64`; on anything else, build it yourself (it takes about 30 seconds on a Pi 4).
- [Tailscale](https://tailscale.com/) on the Pi and on your devices, to use it away from home.
  On your home network alone, it is optional.

### 1. Install the server on the Pi

<details open>
<summary><b>With the ready-made binary</b></summary>

```bash
sudo mkdir -p /mnt/ssd/pi-monitor && sudo chown $USER /mnt/ssd/pi-monitor
cd /mnt/ssd/pi-monitor
curl -LO https://github.com/n1motv/pi-monitor/releases/latest/download/pi-monitor-server-aarch64
curl -LO https://github.com/n1motv/pi-monitor/releases/latest/download/pi-monitor.service
mv pi-monitor-server-aarch64 pi-monitor && chmod +x pi-monitor
```

</details>

<details>
<summary><b>From source</b></summary>

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
git clone https://github.com/n1motv/pi-monitor && cd pi-monitor/pi-server-rs
cargo build --release
cp target/release/pi-monitor pi-monitor.service /mnt/ssd/pi-monitor/
```

</details>

Then copy the web interface next to it and start the service:

```bash
git clone --depth 1 https://github.com/n1motv/pi-monitor /tmp/pi-monitor
cp -r /tmp/pi-monitor/desktop/renderer /mnt/ssd/pi-monitor/web

# set User= to your account in pi-monitor.service, then:
sudo cp /mnt/ssd/pi-monitor/pi-monitor.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now pi-monitor

cat /mnt/ssd/pi-monitor/token        # your access token, created on first start
```

The folder is set with `PI_MONITOR_DIR`, the port with `PI_MONITOR_PORT` (8095 by default) and the
listening address with `PI_MONITOR_BIND`.

### 2. Choose how to reach it

| Mode | Setting | For |
|---|---|---|
| **Home** | nothing (listens on `0.0.0.0`), open `http://<pi-address>:8095` | a home network you trust |
| **Anywhere** | `PI_MONITOR_BIND=127.0.0.1`, then `tailscale serve --bg 8095` | recommended: HTTPS, encrypted, your tailnet only |

### 3. Install it on your devices

| Device | How |
|---|---|
| **Windows** | download `Pi-Monitor-2.0.0-windows-x64-setup.exe` from the [latest release](https://github.com/n1motv/pi-monitor/releases/latest) and run it |
| **iPhone / iPad** | Safari, open the address, Share, **Add to Home Screen** |
| **Android** | Chrome, menu ⋮, **Install app** |
| **Mac / Linux** | Chrome or Edge, install icon in the address bar |

**Pairing a phone or browser:** open `https://<your-pi>.<your-tailnet>.ts.net/#t=<token>` once.
The token is then remembered on that device.

**Pairing the Windows app:** open **Settings** in the app and fill in the token and the two
addresses (home network and Tailscale). The app tries the home network first, then Tailscale.

> [!NOTE]
> The interface is in French. Names below are written as they appear on screen.

## Upgrading from 1.x

1. **Pi:** install the binary as above, next to your existing files. `history.db` and `token` are
   reused as they are, so your 7 days of history and your paired devices keep working. Then point
   the service to the new binary:

   ```bash
   sudo cp /mnt/ssd/pi-monitor/pi-monitor.service /etc/systemd/system/pi-monitor.service
   sudo systemctl daemon-reload && sudo systemctl restart pi-monitor
   ```

   Drop-in files such as `/etc/systemd/system/pi-monitor.service.d/*.conf` are kept.
2. **Windows:** uninstall **Pi Monitor 1.0.0** in **Settings > Apps**, then install 2.0.0. Your
   settings and alert log are copied over on the first start.

> [!TIP]
> To go back to Python, put `ExecStart=/usr/bin/python3 /mnt/ssd/pi-monitor/pi_monitor.py` back
> in the unit and restart. Both versions read and write the same files.

## Using the Windows app

| Action | How |
|---|---|
| Open or hide the app | click the tray icon, or <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>P</kbd> |
| Show or hide the widgets | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>W</kbd>, or the tray menu **Widgets** |
| Move a widget | drag it anywhere; its place is remembered |
| Widget options | right-click a widget: always on top, opacity, open another one, close |
| Open the app from a widget | double-click the widget |
| Command palette | <kbd>Ctrl</kbd>+<kbd>K</kbd> in the app; <kbd>1</kbd> to <kbd>6</kbd> switch pages, <kbd>T</kbd> theme, <kbd>R</kbd> refresh |

The tray icon is a colored dot: green when all is well, yellow when something needs a look, red for
a problem and grey when the Pi cannot be reached. Hover it for the temperature, CPU, RAM and power.

**Start with Windows** and **Notifications** are in the tray menu and in the app's settings.

## Troubleshooting

| Problem | What to try |
|---|---|
| "Le Pi ne répond plus" | Check that `systemctl status pi-monitor` is active, and that Tailscale is connected on both ends |
| "Jeton refusé par le Pi" | The token changed: copy it again from `/mnt/ssd/pi-monitor/token` |
| `429` errors | 10 wrong tokens in a minute from one address: wait one minute |
| Temperature shows `--` | `vcgencmd` is missing or the service user is not in the `video` group |
| The server binary does not start | Your OS is older than Debian 13: build it from source |
| No widget appears | Check **Widgets** in the tray menu; positions from another screen are moved back on screen |
| Notifications do not show | Turn them on in the tray menu, and allow them for Pi Monitor in Windows settings |

## Security

- **Random token** of 32 bytes, created on first start, stored in a file readable only by the
  service account, never in the repository.
- **Rate limit:** 10 wrong tokens per minute and per address, then error 429. Behind
  `tailscale serve`, the real address comes from `X-Forwarded-For`.
- **Constant-time** token comparison.
- **No public exposure:** with `PI_MONITOR_BIND=127.0.0.1` and Tailscale Serve, only devices of your
  tailnet reach it, over HTTPS.
- Only `/api/health` and the static files of the interface are open; static paths are checked
  against directory traversal.
- The systemd unit runs as a normal user with `NoNewPrivileges` and a 64 MB memory cap.

> [!NOTE]
> Power use is an **estimate** based on CPU load: the Pi 4 has no power sensor.

## Development

```
pi-server-rs/      Rust server: sampling, SQLite, API, static files
desktop-rs/        Rust Windows app (Tauri 2): tray, widgets, alerts, notifications
desktop/renderer/  the interface, shared by the Windows app and the PWA
pi-server/         1.x Python server (legacy)
desktop/main.js    1.x Electron app (legacy)
```

- **Server:** `cd pi-server-rs && cargo test && cargo build --release` (on Linux; it reads `/proc`).
- **Windows app:** `cd desktop-rs && npm install && npx tauri build`. You need Rust and the
  Visual Studio C++ build tools. The installer lands in `target/release/bundle/nsis/`.
- **CI:** every push and pull request runs the tests and builds both on GitHub
  ([`ci.yml`](.github/workflows/ci.yml)): the server on an ARM64 runner, the app on Windows. The
  builds are kept as workflow artifacts.

## Versions

| Version | Date | |
|---|---|---|
| [2.0.0](https://github.com/n1motv/pi-monitor/releases/tag/v2.0.0) | 2026-12-14 | Rust server and Rust Windows app. **Current.** |
| [1.0.0](https://github.com/n1motv/pi-monitor/releases/tag/v1.0.0) | 2026-11-08 | Python server and Electron app. Legacy, no longer updated. |

Versions follow [semantic versioning](https://semver.org/). Every change is in the
[changelog](CHANGELOG.md).

## Known limits

- Clicking a notification no longer opens the **Alertes** page in 2.0 (not supported by Tauri on
  Windows).
- On phones, notifications are sent only while the app is open (no push server).
- The Windows app is built for Windows only. Mac and Linux use the PWA.

## License

[MIT](LICENSE). Made for a Raspberry Pi 4, tested on Debian 13.

Not affiliated with Raspberry Pi Ltd. Raspberry Pi is a trademark of Raspberry Pi Ltd.
