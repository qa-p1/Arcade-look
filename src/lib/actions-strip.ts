// Loaded only after the backend discovers peer entries.
import { Channel, invoke } from '@tauri-apps/api/core';
import { h } from './dom';
import { keyChips } from './controls';
import { bytes } from './format';
import { arcadeGlyph } from './arcade-glyphs';
import { errorMessage, type FileInfo } from './backend';
import type { Mounted } from '../viewers/types';

interface Offer {
  app: string;
  action: string;
  title: string;
  reason: string | null;
  outbound: boolean;
  pdfPage: boolean;
  /** False for an offer Link ranks below the menu's per-app cap, kept only for the action bar. */
  menu?: boolean;
}
interface Progress {
  fraction?: number;
  message: string;
}
interface Result {
  outputs: { type: string; path?: string; paths?: string[] }[];
  message?: string;
}

/**
 * The action bar's one-press handoffs: each is the owner app's own Link verb, shown only when Link offers it for
 * this file (the app is installed, enabled, takes this kind and the user hasn't hidden it).
 */
const QUICK: { app: string; action: string; label: string; done: string }[] = [
  { app: 'arcade.box', action: 'box.open', label: 'Send to Box', done: 'Sent to Arcade Box' },
  { app: 'arcade.shelf', action: 'shelf.add', label: 'Add to Shelf', done: 'Added to Shelf' },
];

export class ActionsStrip {
  private root = h('div.arcade-actions');
  private quick = h('div.arcade-quick');
  private button = h(
    'button.btn.ghost.icon-only',
    {
      title: 'Actions (A)',
      'aria-label': 'Actions (A)',
      'aria-haspopup': 'menu',
      'aria-expanded': 'false',
    },
    'A',
  );
  private menu = h('div.menu.arcade-menu', { role: 'menu', hidden: true });
  private chip = h('div.arcade-job', { role: 'status', 'aria-live': 'polite', hidden: true });
  private info: FileInfo | null = null;
  private viewer: Mounted | null = null;
  private offers: Offer[] = [];
  private generation = 0;
  private request: string | null = null;
  private pending = false;
  private cancelJob: (() => void) | null = null;
  private closed = true;
  private outside = (event: PointerEvent) => {
    if (!this.root.contains(event.target as Node)) this.close();
  };

  constructor(
    private host: HTMLElement,
    private open: (path: string) => Promise<void>,
    private toast: (message: string) => void,
  ) {
    this.root.append(this.quick, this.button, this.menu, this.chip);
    this.button.addEventListener('click', () => this.toggle());
    this.root.addEventListener('keydown', (e) => {
      if (!this.closed && /^[1-9]$/.test(e.key)) {
        this.menu.querySelectorAll<HTMLButtonElement>('button')[Number(e.key) - 1]?.click();
        e.preventDefault();
        e.stopPropagation();
      } else if (e.key === 'Escape' && !this.closed) {
        this.close();
        this.button.focus();
        e.preventDefault();
        e.stopPropagation();
      } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        const buttons = [...this.menu.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
        if (!buttons.length) return;
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[
          (index + (e.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length
        ].focus();
        e.preventDefault();
        e.stopPropagation();
      }
    });
    document.addEventListener('pointerdown', this.outside);
  }

  /** `keep`: the next file is loading, so leave the bar's buttons in place (inert) instead of removing them. */
  async update(info: FileInfo | null, viewer: Mounted | null, keep = false) {
    const generation = ++this.generation;
    const changedFile = this.info?.path !== info?.path;
    this.info = info;
    this.viewer = viewer;
    if (changedFile || !info) {
      this.close();
      this.offers = [];
      // Arrowing to the next file keeps the bar's buttons until its offers arrive, so the title bar doesn't
      // flicker; a press in between still acts on the file now shown, and Link checks it again.
      this.render(!!info || keep);
    }
    if (!info) return;
    try {
      const offers = await invoke<Offer[]>('link_actions', {
        path: info.path,
        pdfPage: !!viewer?.capturePage,
      });
      if (generation !== this.generation) return;
      this.offers = offers;
      this.render();
    } catch (e) {
      if (generation === this.generation) {
        this.render();
        this.toast("Couldn't load connected actions. Try again.");
      }
      void invoke('log', { level: 'error', message: errorMessage(e) });
    }
  }

  private render(keepQuick = false) {
    this.menu.replaceChildren();
    if (!keepQuick) this.renderQuick();
    const info = this.info;
    const listed = this.offers.filter((offer) => offer.menu !== false);
    for (const [index, offer] of listed.entries()) {
      const reason = offer.reason;
      const title = offer.title + (offer.outbound ? ' ↗' : '');
      const payload = `${info?.name} · ${bytes(info?.size)}`;
      const hint = reason ?? (offer.outbound ? payload : offer.pdfPage ? 'Current page' : null);
      const button = h(
        'button.menu-item.arcade-offer',
        {
          type: 'button',
          role: 'menuitem',
          disabled: !!reason || this.pending,
          title: reason ?? (offer.pdfPage ? `Current page of ${info?.name}` : info?.path),
          'aria-label': title,
        },
        h('span.badge.accent', { 'data-app': offer.app, title: offer.app }, arcadeGlyph(offer.app)),
        h('span', h('span.arcade-offer-title', title), hint ? h('small', hint) : null),
        index < 9 ? keyChips(String(index + 1)) : null,
      );
      button.addEventListener('click', () => void this.run(offer));
      this.menu.append(button);
    }
    if (!listed.length)
      this.menu.append(h('div.empty-state', h('p', 'No connected apps can take this file')));
    this.button.hidden = !this.info && !keepQuick;
    if (this.info || this.pending || (keepQuick && this.root.isConnected)) {
      if (!this.root.parentElement) this.host.prepend(this.root);
    } else this.root.remove();
  }

  private renderQuick() {
    this.quick.replaceChildren();
    if (!this.info) return;
    for (const quick of QUICK) {
      const offer = this.offers.find(
        (o) => o.app === quick.app && o.action === quick.action && !o.reason && !o.pdfPage,
      );
      if (!offer) continue;
      const button = h(
        'button.btn.ghost.icon-only.arcade-quick-btn',
        {
          type: 'button',
          title: quick.label,
          'aria-label': quick.label,
          disabled: this.pending,
        },
        arcadeGlyph(quick.app),
      );
      button.addEventListener('click', (e) => {
        e.stopPropagation();
        void this.run(offer, quick.done);
      });
      this.quick.append(button);
    }
  }

  toggle(): boolean {
    if (!this.info) return false;
    this.closed = !this.closed;
    this.menu.hidden = this.closed;
    this.button.setAttribute('aria-expanded', String(!this.closed));
    if (!this.closed) this.menu.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
    return true;
  }

  close(): boolean {
    const open = !this.closed;
    this.closed = true;
    this.menu.hidden = true;
    this.button.setAttribute('aria-expanded', 'false');
    return open;
  }

  private async run(offer: Offer, done: string | null = null) {
    if (this.pending || offer.reason || !this.info) return;
    const info = this.info;
    const viewer = this.viewer;
    const generation = this.generation;
    this.pending = true;
    this.close();
    this.render();
    const label = h('span', offer.title);
    const progressBar = h('progress', { max: 1, 'aria-label': offer.title });
    const cancel = h(
      'button.btn.ghost.sm',
      { type: 'button', 'aria-label': 'Cancel action' },
      'Cancel',
    );
    this.chip.replaceChildren(label, progressBar, cancel);
    this.chip.hidden = false;
    let cancelled = false;
    let backendReady = false;
    const requestId = crypto.randomUUID();
    this.request = requestId;
    this.cancelJob = () => {
      cancelled = true;
      cancel.disabled = true;
      label.textContent = 'Cancelling…';
      if (backendReady) void invoke('link_cancel', { requestId });
    };
    cancel.addEventListener('click', this.cancelJob);
    const progress = new Channel<Progress>();
    progress.onmessage = (p) => {
      backendReady = true;
      if (cancelled) {
        void invoke('link_cancel', { requestId });
        return;
      }
      label.textContent = p.message || offer.title;
      if (p.fraction !== undefined) progressBar.value = Math.max(0, Math.min(1, p.fraction));
    };
    try {
      let pdfPng: number[] | null = null;
      if (offer.pdfPage) {
        if (!viewer?.capturePage) throw new Error('This PDF page could not be rendered.');
        pdfPng = Array.from(await viewer.capturePage());
        if (generation !== this.generation) return;
      }
      if (cancelled) return;
      const result = await invoke<Result>('link_invoke', {
        appId: offer.app,
        actionId: offer.action,
        path: info.path,
        requestId,
        pdfPng,
        progress,
      });
      const output = result.outputs.find(
        (o) => o.type.startsWith('file/') || o.type === 'folder/reference',
      );
      const path = output?.path ?? output?.paths?.[0];
      if (offer.app === 'arcade.box' && path) await this.open(path);
      else if (result.message) this.toast(result.message);
      else if (done) this.toast(done);
    } catch (e) {
      this.toast("Couldn't finish the connected action. Try again.");
      void invoke('log', { level: 'error', message: errorMessage(e) });
    } finally {
      this.request = null;
      this.cancelJob = null;
      this.pending = false;
      this.chip.hidden = true;
      this.render();
    }
  }

  dispose() {
    this.generation++;
    if (this.request) void invoke('link_cancel', { requestId: this.request });
    document.removeEventListener('pointerdown', this.outside);
    this.root.remove();
  }

  cancel() {
    this.cancelJob?.();
  }
}
