#!/usr/bin/env bash
# 构建 kittytools 的 .deb 包。
#
# 用法：
#   packaging/build-deb.sh            只构建，产物在 dist/
#   packaging/build-deb.sh --install  构建后用 sudo dpkg -i 安装
#
# 可选环境变量：CARGO（默认 cargo），可传 "--offline" 等参数见 CARGO_ARGS。

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PKG=kittytools
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
ARCH="$(dpkg --print-architecture)"
DIST="$ROOT/dist"
STAGE="$DIST/stage"
EXT_UUID="kittytools@kitty.tools"
CARGO="${CARGO:-cargo}"

cd "$ROOT"
echo "==> cargo build --release ${CARGO_ARGS:-}"
# shellcheck disable=SC2086
$CARGO build --release ${CARGO_ARGS:-}

rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN" \
  "$STAGE/usr/bin" \
  "$STAGE/usr/share/applications" \
  "$STAGE/etc/xdg/autostart" \
  "$STAGE/usr/share/dbus-1/services" \
  "$STAGE/usr/share/gnome-shell/extensions/$EXT_UUID/schemas" \
  "$STAGE/usr/share/icons/hicolor/48x48/apps" \
  "$STAGE/usr/share/icons/hicolor/64x64/apps"

install -m 0755 target/release/kittytools "$STAGE/usr/bin/kittytools"
install -m 0644 packaging/kittytools.desktop "$STAGE/usr/share/applications/kittytools.desktop"
install -m 0644 packaging/kittytools-autostart.desktop "$STAGE/etc/xdg/autostart/kittytools.desktop"
install -m 0644 packaging/org.kittytools.Daemon.service "$STAGE/usr/share/dbus-1/services/org.kittytools.Daemon.service"
install -m 0644 packaging/icons/hicolor/48x48/apps/kittytools.png "$STAGE/usr/share/icons/hicolor/48x48/apps/kittytools.png"
install -m 0644 packaging/icons/hicolor/64x64/apps/kittytools.png "$STAGE/usr/share/icons/hicolor/64x64/apps/kittytools.png"

EXT_DST="$STAGE/usr/share/gnome-shell/extensions/$EXT_UUID"
install -m 0644 "extension/$EXT_UUID/metadata.json" "$EXT_DST/metadata.json"
install -m 0644 "extension/$EXT_UUID/extension.js" "$EXT_DST/extension.js"
install -m 0644 "extension/$EXT_UUID/schemas/org.kittytools.extension.gschema.xml" "$EXT_DST/schemas/org.kittytools.extension.gschema.xml"
glib-compile-schemas "$EXT_DST/schemas"

# 依赖：运行时动态库（按实际链接结果调整；Ubuntu 26.04 包名）
DEPENDS="libc6, libgcc-s1, libdbus-1-3, libwayland-client0, libxkbcommon0, libfontconfig1, libfreetype6, libvulkan1, libsqlite3-0"
INSTALLED_SIZE="$(du -sk "$STAGE" | cut -f1)"

cat > "$STAGE/DEBIAN/control" <<EOF
Package: $PKG
Version: $VERSION
Section: utils
Priority: optional
Architecture: $ARCH
Depends: $DEPENDS
Recommends: gnome-shell, gnome-shell-extension-appindicator, xdg-desktop-portal-gnome, wl-clipboard, libnotify-bin, tesseract-ocr, tesseract-ocr-chi-sim
Installed-Size: $INSTALLED_SIZE
Maintainer: Kitty Tools Ubuntu Contributors <wangcai-xiaofu@users.noreply.github.com>
Description: Kitty Tools for Ubuntu (GNOME Wayland)
 Linux 效率工具箱：常驻进程、托盘、GNOME Shell 扩展集成。
EOF

cat > "$STAGE/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ -d /usr/share/gnome-shell/extensions/kittytools@kitty.tools/schemas ]; then
  glib-compile-schemas /usr/share/gnome-shell/extensions/kittytools@kitty.tools/schemas || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
exit 0
EOF
chmod 0755 "$STAGE/DEBIAN/postinst"

# 卸载保留用户数据（~/.config/kittytools 与用户级扩展目录），见 README 卸载说明。
cat > "$STAGE/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ -d /usr/share/gnome-shell/extensions/kittytools@kitty.tools/schemas ]; then
  glib-compile-schemas /usr/share/gnome-shell/extensions/kittytools@kitty.tools/schemas || true
fi
exit 0
EOF
chmod 0755 "$STAGE/DEBIAN/postrm"

DEB="$DIST/${PKG}_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "$STAGE" "$DEB" >/dev/null
echo "==> 已生成 $DEB"
desktop-file-validate packaging/kittytools.desktop && echo "==> desktop 文件校验通过"

if [ "${1:-}" = "--install" ]; then
  sudo dpkg -i "$DEB"
  echo "==> 安装完成。重新登录 GNOME 会话后执行：gnome-extensions enable $EXT_UUID"
fi
