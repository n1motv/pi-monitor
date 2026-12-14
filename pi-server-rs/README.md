# Pi Monitor en Rust

Depuis `pi-server-rs`, sur le Raspberry Pi :

```sh
cargo build --release
sudo install -m 755 target/release/pi-monitor /mnt/ssd/pi-monitor/pi-monitor
sudo install -m 644 pi-monitor.service /etc/systemd/system/pi-monitor.service
sudo systemctl daemon-reload
sudo systemctl enable --now pi-monitor
```

Le binaire utilise `PI_MONITOR_DIR`, `PI_MONITOR_PORT` et `PI_MONITOR_BIND`. Le répertoire de données doit exister et être accessible à l’utilisateur du service (`User=` dans l’unité).
