// Kitty Tools GNOME Shell 扩展。
//
// 职责：
// 1. 从 GSettings（org.kittytools.extension）读快捷键并在 enable() 注册；
// 2. 快捷键触发时经 D-Bus 调常驻进程的 org.kittytools.Daemon.TriggerAction；
// 3. enable() 时向 daemon 登记热键（RegisterHotkey）；
// 4. 监听剪贴板所有者变化（Meta.Selection owner-changed + St.Clipboard），
//    文本/图片经 D-Bus RecordClipboard 上报给 daemon（P2）；
// 5. 翻译快捷键触发时读取主选区（为空回退剪贴板文本），经 D-Bus TranslateText 交给 daemon；
// 6. 截图（P4）：用 Shell.Screenshot.screenshot_stage_to_content 抓整屏冻结帧，
//    写 PNG 到 $XDG_RUNTIME_DIR/kittytools/frozen/ 后经 D-Bus FrozenCapture 交给 daemon，
//    由 daemon 的全屏选区界面完成框选（不再走系统截图 UI / XDG portal）；
// 7. 长截图（P4）：选区确认后 daemon 回调私有 D-Bus 对象 org.kittytools.Extension
//    的 StartLongShot(session, x, y, w, h, imgW, imgH)，扩展按固定间隔抓整屏并裁剪
//    选区部分到 $XDG_RUNTIME_DIR/kittytools/longshot/<session>/frame-N.png，
//    经 D-Bus 上报，再按一次快捷键（或超过 120 秒）结束，由 daemon 负责拼接；
// 8. listWindowTitles() 列出普通窗口标题（调试用）。
//
// D-Bus 契约见仓库 docs/dbus-api.md（唯一契约来源）。

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';


const DAEMON_BUS_NAME = 'org.kittytools.Daemon';
const DAEMON_OBJECT_PATH = '/org/kittytools/Daemon';
const DAEMON_INTERFACE = 'org.kittytools.Daemon';

// daemon 回调扩展用的私有 D-Bus 对象（只本机会话总线可见）。
const EXTENSION_BUS_NAME = 'org.kittytools.Extension';
const EXTENSION_OBJECT_PATH = '/org/kittytools/Extension';
const EXTENSION_INTERFACE = 'org.kittytools.Extension';
const EXTENSION_IFACE_XML = `
<node>
  <interface name="${EXTENSION_INTERFACE}">
    <method name="StartCapture">
      <arg name="kind" type="s" direction="in"/>
    </method>
    <method name="StartLongShot">
      <arg name="session" type="s" direction="in"/>
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
      <arg name="width" type="i" direction="in"/>
      <arg name="height" type="i" direction="in"/>
      <arg name="image_width" type="i" direction="in"/>
      <arg name="image_height" type="i" direction="in"/>
    </method>
    <method name="CancelLongShot">
      <arg name="session" type="s" direction="in"/>
    </method>
  </interface>
</node>`;

// 图片 payload 上限（原始字节；D-Bus 消息会再放大 ~4/3）。
const MAX_IMAGE_BYTES = 16 * 1024 * 1024;

// 快捷键键名 → 动作名。键名是 GSettings 的 key，同时作为 RegisterHotkey 的 id。
export const HOTKEYS = [
  {settingsKey: 'hotkey-launcher', action: 'launcher'},
  {settingsKey: 'hotkey-clipboard', action: 'clipboard'},
  {settingsKey: 'hotkey-translate', action: 'translate'},
  {settingsKey: 'hotkey-translate-panel', action: 'translate-panel'},
  {settingsKey: 'hotkey-screenshot', action: 'screenshot'},
  {settingsKey: 'hotkey-long-screenshot', action: 'long-screenshot'},
  {settingsKey: 'hotkey-ocr', action: 'ocr'},
];

// 长截图抓帧间隔与最长时长（毫秒）。
const LONGSHOT_INTERVAL_MS = 900;
const LONGSHOT_MAX_MS = 120000;

// Shell.Screenshot 的方法是异步的；GNOME 自己也可能已经 promisify 过。
try {
  Gio._promisify(Shell.Screenshot, 'composite_to_stream');
} catch (_e) {
  // 已经 promisify 过就忽略。
}
try {
  Gio._promisify(Shell.Screenshot.prototype, 'screenshot_stage_to_content');
} catch (_e) {
  // 已经 promisify 过就忽略。
}

// 列出所有普通窗口的标题（调试用）。
export function listWindowTitles() {
  const titles = [];
  for (const win of global.display.list_all_windows()) {
    if (win.get_window_type() === Meta.WindowType.NORMAL) {
      titles.push(win.get_title() ?? '');
    }
  }
  return titles;
}

// 调 daemon 的异步辅助：daemon 未运行时会由 D-Bus 激活（deb 装 /usr/share/dbus-1/services，
// 用户级由 `kittytools install-extension` 写 ~/.local/share/dbus-1/services）。
function callDaemon(method, params, callback) {
  Gio.DBus.session.call(
    DAEMON_BUS_NAME,
    DAEMON_OBJECT_PATH,
    DAEMON_INTERFACE,
    method,
    params,
    null,
    Gio.DBusCallFlags.NONE,
    -1,
    null,
    (_connection, res) => {
      try {
        const reply = Gio.DBus.session.call_finish(res);
        if (callback)
          callback(reply);
      } catch (e) {
        console.debug(`KittyTools extension: ${method} 调用失败: ${e.message}`);
      }
    }
  );
}

export default class KittyToolsExtension extends Extension {
  enable() {
    this._settings = this.getSettings();
    this._paperClipboard = null;
    this._clipTimer = 0;
    this._longShot = null;
    this._frozenBusy = false;
    this._dbusExported = null;
    this._dbusNameId = 0;
    this._windowCreatedId = 0;
    this._skipActorSources = new Set();
    this._skipMapIds = new Set();
    this._expectSelectWindow = false;
    this._expectSelectTimer = 0;

    // 选区窗口是整屏冻结画面：跳过 GNOME Shell 的新窗口缩放动画，
    // 否则按下快捷键时会看到整个屏幕像多了一层画面缩放进来。
    this._windowCreatedId = global.display.connect(
      'window-created',
      (_display, window) => this._skipSelectWindowAnimation(window)
    );

    // 导出私有对象，供 daemon 请求抓屏 / 长截图选区帧。
    try {
      this._dbusExported = Gio.DBusExportedObject.wrapJSObject(
        EXTENSION_IFACE_XML,
        this
      );
      this._dbusExported.export(Gio.DBus.session, EXTENSION_OBJECT_PATH);
      this._dbusNameId = Gio.DBus.session.own_name(
        EXTENSION_BUS_NAME,
        Gio.BusNameOwnerFlags.REPLACE,
        () => {},
        () => {}
      );
    } catch (e) {
      console.debug(`KittyTools extension: 导出抓屏对象失败: ${e.message}`);
      this._dbusExported = null;
    }

    for (const hk of HOTKEYS) {
      Main.wm.addKeybinding(
        hk.settingsKey,
        this._settings,
        Meta.KeyBindingFlags.NONE,
        Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
        () => this._onHotkey(hk)
      );
      callDaemon(
        'RegisterHotkey',
        GLib.Variant.new('(ss)', [hk.action, hk.settingsKey])
      );
    }

    // 监听剪贴板所有者变化。St.Clipboard 没有变化信号，改用 Meta.Selection。
    try {
      const display = global.display;
      if (typeof display.get_selection === 'function') {
        this._selection = display.get_selection();
        this._ownerChangedId = this._selection.connect(
          'owner-changed',
          (_selection, selectionType) => {
            if (selectionType === Meta.SelectionType.SELECTION_CLIPBOARD)
              this._scheduleCapture();
          }
        );
      }
    } catch (e) {
      console.debug(`KittyTools extension: 监听剪贴板失败: ${e.message}`);
    }

    const titles = listWindowTitles();
    console.debug(`KittyTools extension: 已启用，当前窗口数 ${titles.length}`);
  }

  disable() {
    if (this._windowCreatedId) {
      global.display.disconnect(this._windowCreatedId);
      this._windowCreatedId = 0;
    }
    for (const source of this._skipActorSources)
      GLib.source_remove(source);
    this._skipActorSources.clear();
    for (const id of this._skipMapIds)
      global.window_manager.disconnect(id);
    this._skipMapIds.clear();
    if (this._expectSelectTimer) {
      GLib.source_remove(this._expectSelectTimer);
      this._expectSelectTimer = 0;
    }
    this._expectSelectWindow = false;
    if (this._longShot) {
      const session = this._longShot.session;
      this._longShot = null;
      callDaemon(
        'LongScreenshotCancel',
        GLib.Variant.new('(s)', [session])
      );
    }
    if (this._dbusExported) {
      try {
        this._dbusExported.unexport();
      } catch (_e) {
        // 忽略
      }
      this._dbusExported = null;
    }
    if (this._dbusNameId) {
      Gio.DBus.session.unown_name(this._dbusNameId);
      this._dbusNameId = 0;
    }
    this._frozenBusy = false;
    for (const hk of HOTKEYS)
      Main.wm.removeKeybinding(hk.settingsKey);
    if (this._clipTimer) {
      GLib.source_remove(this._clipTimer);
      this._clipTimer = 0;
    }
    if (this._selection && this._ownerChangedId) {
      this._selection.disconnect(this._ownerChangedId);
    }
    this._selection = null;
    this._ownerChangedId = 0;
    this._paperClipboard = null;
    this._settings = null;
  }

  _skipSelectWindowAnimation(window) {
    try {
      const ids = [
        window.get_gtk_application_id?.(),
        window.get_sandboxed_app_id?.(),
        window.get_wm_class?.(),
      ].filter(Boolean);
      const isSelect = ids.some(id => String(id).includes('kittytools-select'));
      // Wayland 下 app_id 可能读不到，靠刚发过 FrozenCapture 的标记兜底。
      if (!isSelect && !this._expectSelectWindow)
        return;
      if (this._expectSelectWindow) {
        this._expectSelectWindow = false;
        if (this._expectSelectTimer) {
          GLib.source_remove(this._expectSelectTimer);
          this._expectSelectTimer = 0;
        }
      }

      const actor = window.get_compositor_private?.();
      if (actor) {
        Main.wm.skipNextEffect(actor);
        return;
      }

      // 极少数情况下窗口 actor 还没创建：轮询等它出现，
      // 同时监听 ShellWM 的 map 兜底，万一动画已经起头就立刻收尾。
      let tries = 0;
      const source = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 2, () => {
        tries += 1;
        const lateActor = window.get_compositor_private?.();
        if (lateActor) {
          Main.wm.skipNextEffect(lateActor);
          this._skipActorSources.delete(source);
          return GLib.SOURCE_REMOVE;
        }
        if (tries >= 100) {
          this._skipActorSources.delete(source);
          return GLib.SOURCE_REMOVE;
        }
        return GLib.SOURCE_CONTINUE;
      });
      this._skipActorSources.add(source);

      const mapId = global.window_manager.connect(
        'map',
        (wm, mappedActor) => {
          const mappedWindow =
            mappedActor.meta_window ?? mappedActor.get_meta_window?.();
          if (mappedWindow !== window)
            return;
          global.window_manager.disconnect(mapId);
          this._skipMapIds.delete(mapId);
          if (typeof Main.wm._mapWindowDone === 'function')
            Main.wm._mapWindowDone(wm, mappedActor);
        }
      );
      this._skipMapIds.add(mapId);
    } catch (e) {
      console.debug(`KittyTools extension: 跳过选区窗口动画失败: ${e.message}`);
    }
  }

  _scheduleCapture() {
    // 等剪贴板所有者稳定后再读取；连续变化只保留最后一次。
    if (this._clipTimer)
      GLib.source_remove(this._clipTimer);
    this._clipTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 40, () => {
      this._clipTimer = 0;
      this._captureClipboard();
      return GLib.SOURCE_REMOVE;
    });
  }

  _sourceInfo() {
    let win = null;
    try {
      win = global.display.focus_window ?? null;
    } catch (_e) {
      win = null;
    }
    if (!win)
      return {appId: '', title: ''};
    let appId = '';
    try {
      appId =
        win.get_wm_class() ||
        win.get_gtk_application_id() ||
        win.get_sandboxed_app_id() ||
        '';
    } catch (_e) {
      appId = '';
    }
    let title = '';
    try {
      title = win.get_title() || '';
    } catch (_e) {
      title = '';
    }
    return {appId, title};
  }

  _sendClipboard(kind, payload) {
    if (!payload)
      return;
    const info = this._sourceInfo();
    callDaemon(
      'RecordClipboard',
      GLib.Variant.new('(ssss)', [kind, payload, info.appId, info.title])
    );
  }

  _captureClipboard() {
    try {
      const clipboard =
        this._paperClipboard || (this._paperClipboard = St.Clipboard.get_default());
      const types = clipboard.get_mimetypes(St.ClipboardType.CLIPBOARD) ?? [];
      const has = (prefix) => types.some((t) => String(t).startsWith(prefix));

      if (has('image/png')) {
        clipboard.get_content(
          St.ClipboardType.CLIPBOARD,
          'image/png',
          (_clip, bytes) => {
            try {
              if (!bytes)
                return;
              const data = bytes.get_data();
              if (!data || data.length === 0 || data.length > MAX_IMAGE_BYTES)
                return;
              this._sendClipboard('image', GLib.base64_encode(data));
            } catch (e) {
              console.debug(`KittyTools extension: 读取剪贴板图片失败: ${e.message}`);
            }
          }
        );
        return;
      }
      if (has('text/plain') || has('UTF8_STRING') || has('STRING')) {
        clipboard.get_text(St.ClipboardType.CLIPBOARD, (_clip, text) => {
          try {
            if (typeof text === 'string' && text.length > 0)
              this._sendClipboard('text', text);
          } catch (e) {
            console.debug(`KittyTools extension: 读取剪贴板文本失败: ${e.message}`);
          }
        });
      }
    } catch (e) {
      console.debug(`KittyTools extension: 读取剪贴板失败: ${e.message}`);
    }
  }

  _onHotkey(hk) {
    if (hk.action === 'translate') {
      this._translateSelection();
      return;
    }
    if (hk.action === 'translate-panel') {
      // 不读选区/剪贴板，直接打开翻译浮窗做输入翻译。
      callDaemon(
        'TriggerAction',
        GLib.Variant.new('(ss)', ['translate', hk.settingsKey])
      );
      return;
    }
    if (hk.action === 'long-screenshot') {
      if (this._longShot)
        this._stopLongShot(true);
      else
        this._captureFrozen('long');
      return;
    }
    callDaemon(
      'TriggerAction',
      GLib.Variant.new('(ss)', [hk.action, hk.settingsKey])
    );
  }

  // —— 截图 / 长截图（P4，扩展侧抓屏）——

  // 抓整屏冻结帧交给 daemon 的全屏选区界面；kind = 'screen' | 'long'。
  async _captureFrozen(kind) {
    if (this._frozenBusy)
      return;
    this._frozenBusy = true;
    const session =
      kind === 'long'
        ? `s${Date.now().toString(36)}${Math.floor(Math.random() * 1e6).toString(36)}`
        : '';
    try {
      const shooter = new Shell.Screenshot();
      const [content] = await shooter.screenshot_stage_to_content();
      const texture = content?.get_texture();
      if (!texture)
        throw new Error('无法获取屏幕纹理');
      const dir = GLib.build_filenamev([
        GLib.get_user_runtime_dir(),
        'kittytools',
        'frozen',
      ]);
      GLib.mkdir_with_parents(dir, 0o700);
      const path = GLib.build_filenamev([dir, `frozen-${kind}-${Date.now()}.png`]);
      const stream = Gio.MemoryOutputStream.new_resizable();
      const pixbuf = await Shell.Screenshot.composite_to_stream(
        texture,
        0,
        0,
        -1,
        -1,
        1,
        null,
        0,
        0,
        1,
        stream
      );
      stream.close(null);
      const bytes = stream.steal_as_bytes();
      const data = bytes.get_data();
      if (!data || data.length === 0)
        throw new Error('冻结帧数据为空');
      if (!GLib.file_set_contents(path, data))
        throw new Error('写入冻结帧失败');
      const width = pixbuf?.width ?? texture.get_width();
      const height = pixbuf?.height ?? texture.get_height();
      this._expectSelectWindow = true;
      if (this._expectSelectTimer) {
        GLib.source_remove(this._expectSelectTimer);
        this._expectSelectTimer = 0;
      }
      this._expectSelectTimer = GLib.timeout_add(
        GLib.PRIORITY_DEFAULT,
        3000,
        () => {
          this._expectSelectWindow = false;
          this._expectSelectTimer = 0;
          return GLib.SOURCE_REMOVE;
        }
      );
      callDaemon(
        'FrozenCapture',
        GLib.Variant.new('(sssii)', [kind, session, path, width, height])
      );
    } catch (e) {
      console.debug(`KittyTools extension: 抓冻结帧失败: ${e.message}`);
      callDaemon(
        'CaptureFailed',
        GLib.Variant.new('(ss)', [kind, String(e.message || e)])
      );
    } finally {
      this._frozenBusy = false;
    }
  }

  // —— org.kittytools.Extension 方法（daemon 调用）——

  StartCaptureAsync(params, invocation) {
    const [kind] = params;
    this._captureFrozen(kind || 'screen');
    invocation.return_value(null);
  }

  StartLongShotAsync(params, invocation) {
    const [session, x, y, width, height, imageWidth, imageHeight] = params;
    if (this._longShot)
      this._stopLongShot(false);
    if (!(width >= 40 && height >= 40)) {
      invocation.return_dbus_error(
        'org.kittytools.Extension.Error.InvalidRegion',
        '选区太小'
      );
      return;
    }
    const dir = GLib.build_filenamev([
      GLib.get_user_runtime_dir(),
      'kittytools',
      'longshot',
      session,
    ]);
    try {
      GLib.mkdir_with_parents(dir, 0o700);
    } catch (e) {
      invocation.return_dbus_error(
        'org.kittytools.Extension.Error.IoFailed',
        `创建长截图目录失败: ${e.message}`
      );
      return;
    }
    this._longShot = {
      session,
      dir,
      x,
      y,
      width,
      height,
      imageWidth,
      imageHeight,
      count: 0,
      startedAt: Date.now(),
      timer: 0,
      busy: false,
    };
    this._captureLongShotFrame();
    const state = this._longShot;
    state.timer = GLib.timeout_add(
      GLib.PRIORITY_DEFAULT,
      LONGSHOT_INTERVAL_MS,
      () => {
        const cur = this._longShot;
        if (!cur || cur !== state)
          return GLib.SOURCE_REMOVE;
        if (Date.now() - cur.startedAt >= LONGSHOT_MAX_MS) {
          this._stopLongShot(true);
          return GLib.SOURCE_REMOVE;
        }
        if (!cur.busy)
          this._captureLongShotFrame();
        return GLib.SOURCE_CONTINUE;
      }
    );
    invocation.return_value(null);
  }

  CancelLongShotAsync(params, invocation) {
    const [session] = params;
    const state = this._longShot;
    if (state && state.session === session) {
      this._longShot = null;
      if (state.timer) {
        GLib.source_remove(state.timer);
        state.timer = 0;
      }
    }
    invocation.return_value(null);
  }

  // 按固定间隔抓整屏并裁剪出选区部分成 PNG，经 D-Bus 上报给 daemon 拼接。
  async _captureLongShotFrame() {
    const state = this._longShot;
    if (!state || state.busy)
      return;
    state.busy = true;
    const index = state.count;
    const path = GLib.build_filenamev([state.dir, `frame-${index}.png`]);
    try {
      const shooter = new Shell.Screenshot();
      const [content] = await shooter.screenshot_stage_to_content();
      const texture = content?.get_texture();
      if (!texture)
        throw new Error('无法获取屏幕纹理');
      const stream = Gio.MemoryOutputStream.new_resizable();
      const pixbuf = await Shell.Screenshot.composite_to_stream(
        texture,
        state.x,
        state.y,
        state.width,
        state.height,
        1,
        null,
        0,
        0,
        1,
        stream
      );
      stream.close(null);
      const bytes = stream.steal_as_bytes();
      const data = bytes.get_data();
      const ok = data && data.length > 0 && GLib.file_set_contents(path, data);
      // 抓帧期间用户可能已经按了结束键：此时 _longShot 已清空，不再上报。
      if (ok && this._longShot === state) {
        state.count += 1;
        const width = pixbuf?.width ?? state.width;
        const height = pixbuf?.height ?? state.height;
        callDaemon(
          'LongScreenshotFrame',
          GLib.Variant.new('(ssii)', [state.session, path, width, height])
        );
      }
    } catch (e) {
      console.debug(`KittyTools extension: 长截图抓帧失败: ${e.message}`);
    } finally {
      state.busy = false;
    }
  }

  // finish = true 表示保存拼接结果；false 表示取消（不发 Finish，daemon 会丢弃）。
  _stopLongShot(finish) {
    const state = this._longShot;
    if (!state)
      return;
    this._longShot = null;
    if (state.timer) {
      GLib.source_remove(state.timer);
      state.timer = 0;
    }
    if (finish) {
      callDaemon(
        'LongScreenshotFinish',
        GLib.Variant.new('(s)', [state.session])
      );
    } else {
      callDaemon(
        'LongScreenshotCancel',
        GLib.Variant.new('(s)', [state.session])
      );
    }
    // 帧文件由 daemon 读完即删，这里不动文件，避免与 daemon 抢最后几帧。
  }

  // Wayland 无法像 macOS 那样直接读任意应用的选中文字：优先读主选区（PRIMARY），
  // 为空时回退普通剪贴板；都为空就打开输入翻译。
  _translateSelection() {
    const clipboard = () => {
      try {
        return (
          this._paperClipboard || (this._paperClipboard = St.Clipboard.get_default())
        );
      } catch (_e) {
        return null;
      }
    };
    const send = (text) => {
      callDaemon('TranslateText', GLib.Variant.new('(s)', [text || '']));
    };
    const fromClipboard = () => {
      const cb = clipboard();
      if (!cb) {
        send('');
        return;
      }
      try {
        cb.get_text(St.ClipboardType.CLIPBOARD, (_clip, text) => {
          send(typeof text === 'string' ? text : '');
        });
      } catch (_e) {
        send('');
      }
    };
    const cb = clipboard();
    if (!cb) {
      send('');
      return;
    }
    try {
      cb.get_text(St.ClipboardType.PRIMARY, (_clip, text) => {
        if (typeof text === 'string' && text.trim().length > 0)
          send(text);
        else
          fromClipboard();
      });
    } catch (_e) {
      fromClipboard();
    }
  }
}
