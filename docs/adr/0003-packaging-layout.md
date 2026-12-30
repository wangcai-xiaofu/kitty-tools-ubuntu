# ADR-0003：deb 打包布局与扩展安装方式

状态：已接受（P0）

## 背景

扩展需要装到 GNOME Shell 能找到的位置。deb 的 postinst 以 root 运行，不能可靠地写用户家目录；
而 PLAN 要求扩展最终能出现在用户级扩展目录。Daemon 还要能被 D-Bus 自动激活，并默认开机自启。

## 决定

- 用 `packaging/build-deb.sh` 手工组装 + `dpkg-deb --build`，不引入 cargo-deb 等新工具依赖。
- 包名 `kittytools`，版本取自 workspace（当前 `0.1.0`）。
- 系统级安装内容：
  - `/usr/bin/kittytools`
  - `/usr/share/applications/kittytools.desktop`
  - `/etc/xdg/autostart/kittytools.desktop`（默认自启）
  - `/usr/share/dbus-1/services/org.kittytools.Daemon.service`（D-Bus 服务激活）
  - `/usr/share/gnome-shell/extensions/kittytools@kitty.tools/`（含预编译 `gschemas.compiled`）
  - `/usr/share/icons/hicolor/{48x48,64x64}/apps/kittytools.png`
- 用户级覆盖与快捷键/自启控制走 CLI：`kittytools autostart on|off`、`kittytools install-extension`。
- 卸载（postrm）保留 `~/.config/kittytools` 与用户级扩展目录，清理步骤写进 README。

## 备选与取舍

- 只用用户级扩展目录（由 CLI 或脚本安装）：系统级扩展目录可被 `gnome-extensions enable` 直接识别，开机即可用。
- postinst 里写用户家目录：root 环境下拿不到登录用户的 `$HOME`，会写错位置。
- 引入 cargo-deb：多一个工具依赖与配置，P0 用不上。

## 后果

- 系统级扩展在没有 `gnome-extensions enable` 前处于禁用状态，README 要写清启用步骤。
- 用户级安装与系统级安装可能同时存在（同名 UUID，用户级优先），README 说明二者关系。
