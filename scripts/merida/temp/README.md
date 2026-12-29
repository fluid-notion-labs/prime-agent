# Temporary scripts for the current build hardware

These scripts exist only while builds depend on mbpro and its flaky Wi-Fi and Bluetooth link. Delete this folder when a wired link or a different builder replaces it. The tracking memory is `infra/build-server/temp-scripts`.

- `mbpro-bt-or-wifi`: prints the first ssh host that reaches mbpro (Wi-Fi, then Bluetooth PAN). Install with `install -m755 scripts/merida/temp/mbpro-bt-or-wifi ~/.local/bin/`.
