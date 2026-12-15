import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { h } from './dom';
import { errorMessage, type Config } from './backend';
import { button, keyChips } from './controls';

/** Link 1.4's answer for a recorded chord (SPEC 8.5): who has it, and whether Look can still get it. */
interface ShortcutConflict {
  message: string;
  canOverwrite: boolean;
  overwriteLabel: string;
  appId: string | null;
  shortcutId: string | null;
}

/** What Windows' low-level hook heard while recording (link_shortcut_recording). */
interface RecordEvent {
  kind: 'held' | 'chord' | 'invalid' | 'cancel' | 'clear';
  value: string;
}

/** The Super (Windows, Command) key itself, as each engine names it: WebKitGTK says "Super" with code "OSLeft". */
function isSuperKey(event: KeyboardEvent): boolean {
  return (
    ['Meta', 'OS', 'Super', 'Hyper'].includes(event.key) ||
    /^(Meta|OS)(Left|Right)$/.test(event.code)
  );
}

// WebKitGTK (Look on Linux) sends Super's own keydown but never sets metaKey on the keys pressed with it, so
// Super+Alt+K would record as Alt+K. Track the key ourselves; a lost keyup (the desktop took Super+L) clears on blur.
let superHeld = false;
const trackSuper = (event: KeyboardEvent): void => {
  if (isSuperKey(event)) superHeld = event.type === 'keydown';
};
window.addEventListener('keydown', trackSuper, true);
window.addEventListener('keyup', trackSuper, true);
window.addEventListener('blur', () => {
  superHeld = false;
});

// A valid capture applies immediately; conflicts wait for an explicit choice.
export class ShortcutRecorder {
  readonly element = h('div');
  private record = h('button.shortcut-recorder', { type: 'button' });
  private warning = h('div', { role: 'status', 'aria-live': 'polite' });
  private generation = 0;
  private recording = false;
  // Windows: the hook records (Win combinations, chords other programs hold); the webview's keys are ignored.
  private hooked = false;
  private value = '';
  private unlisten: Promise<UnlistenFn>;

  constructor(
    private config: () => Config,
    private changed: (config: Config) => void,
    private toast: (message: string) => void,
  ) {
    this.record.addEventListener('click', () => this.begin());
    this.unlisten = listen<RecordEvent>('shortcut-record', ({ payload }) =>
      this.hookEvent(payload),
    );
    this.record.addEventListener('keydown', (event) => {
      if (!this.recording) return;
      event.stopPropagation();
      if (this.hooked) {
        event.preventDefault();
        return;
      }
      if (event.key === 'Tab') {
        this.end();
        return;
      }
      event.preventDefault();
      if (event.key === 'Escape') {
        this.end();
        return;
      }
      if (event.key === 'Backspace') {
        this.value = '';
        this.end();
        void this.apply();
        return;
      }
      if (event.repeat || ['Control', 'Alt', 'Shift'].includes(event.key) || isSuperKey(event))
        return;
      const superDown = event.metaKey || superHeld;
      if (
        !event.ctrlKey &&
        !event.altKey &&
        !superDown &&
        !/^F(?:[1-9]|1\d|2[0-4])$/.test(event.key)
      ) {
        this.warning.textContent = 'Add Ctrl, Alt or Super, or use F1–F24.';
        return;
      }
      const key = event.code.replace(/^(Key|Digit)/, '');
      this.value = [
        event.ctrlKey ? 'Ctrl' : '',
        event.altKey ? 'Alt' : '',
        event.shiftKey ? 'Shift' : '',
        superDown ? 'Super' : '',
        key,
      ]
        .filter(Boolean)
        .join('+');
      this.end();
      void this.check();
    });
    this.record.addEventListener('blur', () => this.end());
    this.element.append(
      h(
        'div.btn-group',
        this.record,
        button(
          'Reset to default',
          () => {
            this.value = defaultShortcut(document.documentElement.dataset.platform ?? '');
            void this.check();
          },
          'ghost',
        ),
      ),
      this.warning,
    );
    this.refresh();
  }
  // The name starts with the visible words (WCAG 2.5.3) and ends with what the button does.
  private purpose() {
    return h('span.visually-hidden', ' Record global shortcut');
  }
  private begin() {
    this.recording = true;
    this.warning.replaceChildren();
    this.record.classList.add('recording');
    this.record.replaceChildren('Press keys…', this.purpose());
    this.record.focus();
    this.hooked = false;
    void invoke<boolean>('link_shortcut_recording', { recording: true }).then((hooked) => {
      if (this.recording) this.hooked = hooked;
    });
  }
  private hookEvent(event: RecordEvent) {
    if (!this.recording) return;
    if (event.kind === 'held') {
      this.record.replaceChildren(
        event.value ? keyChips(event.value) : h('span', 'Press keys…'),
        this.purpose(),
      );
    } else if (event.kind === 'invalid') {
      this.warning.textContent = event.value;
    } else if (event.kind === 'chord') {
      this.value = event.value;
      this.end();
      void this.check();
    } else if (event.kind === 'clear') {
      this.value = '';
      this.end();
      void this.apply();
    } else {
      this.end();
    }
  }
  private end() {
    if (!this.recording) return;
    this.recording = false;
    this.hooked = false;
    this.record.classList.remove('recording');
    void invoke('link_shortcut_recording', { recording: false });
    this.paint();
  }
  private paint() {
    this.record.replaceChildren(
      this.value ? keyChips(this.value) : h('span', 'No shortcut'),
      this.purpose(),
    );
  }
  refresh() {
    if (!this.recording) {
      this.value = this.config().globalShortcut;
      this.paint();
    }
  }
  private async check() {
    const generation = ++this.generation;
    this.record.disabled = true;
    try {
      const conflict = this.value
        ? await invoke<ShortcutConflict | null>('link_shortcut_check', { accelerator: this.value })
        : null;
      if (generation !== this.generation) return;
      this.paint();
      if (conflict)
        this.warning.replaceChildren(
          h(
            conflict.canOverwrite ? 'div.notice.warn' : 'div.notice.danger',
            h('div.row-main', conflict.message),
            ...(conflict.canOverwrite
              ? [button(conflict.overwriteLabel, () => void this.overwrite(conflict), 'sm')]
              : []),
            button('Choose another', () => this.begin(), 'ghost sm'),
          ),
        );
      else await this.apply();
    } catch (error) {
      this.toast(`Couldn't check the shortcut. ${errorMessage(error)}`);
    } finally {
      this.record.disabled = false;
    }
  }
  // "Take it from <App>" asks the peer to let go first; "Use anyway" saves over a system shortcut.
  private async overwrite(conflict: ShortcutConflict) {
    if (!conflict.appId || !conflict.shortcutId) return this.apply();
    this.record.disabled = true;
    try {
      this.changed(
        await invoke<Config>('link_take_shortcut', {
          accelerator: this.value,
          appId: conflict.appId,
          shortcutId: conflict.shortcutId,
        }),
      );
      this.warning.replaceChildren();
      this.refresh();
    } catch (error) {
      this.toast(errorMessage(error));
      this.refresh();
    } finally {
      this.record.disabled = false;
    }
  }
  private async apply() {
    this.record.disabled = true;
    try {
      this.changed(await invoke<Config>('link_save_shortcut', { accelerator: this.value }));
      this.warning.replaceChildren();
      this.refresh();
    } catch (error) {
      this.toast(`Couldn't change the shortcut. ${errorMessage(error)}`);
      this.refresh();
    } finally {
      this.record.disabled = false;
    }
  }
  dispose() {
    this.generation++;
    this.end();
    void this.unlisten.then((unlisten) => unlisten());
  }
}

/** The shortcut new installs get (src-tauri/src/config.rs): the Arcade macOS family uses Option+Command. */
export function defaultShortcut(platform: string): string {
  return platform === 'macos' ? 'Alt+Super+Y' : 'Ctrl+Alt+Shift+Space';
}
