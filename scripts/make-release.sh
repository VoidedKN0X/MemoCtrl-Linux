#!/bin/sh
# Builds the phone release tarball: MemoCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (memoctrl, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release
R=target/release-pkg/MemoCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/memoctrl "$R/"
cp data/com.vknxworks.MemoCtrl.desktop data/com.vknxworks.MemoCtrl.metainfo.xml data/icons/com.vknxworks.MemoCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs MemoCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good
#   sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
install -m 755 memoctrl ~/.local/bin/
sed "s#^Exec=memoctrl#Exec=$HOME/.local/bin/memoctrl#" com.vknxworks.MemoCtrl.desktop > ~/.local/share/applications/com.vknxworks.MemoCtrl.desktop
install -m 644 com.vknxworks.MemoCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
pkill -x memoctrl 2>/dev/null || true
echo "MemoCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
