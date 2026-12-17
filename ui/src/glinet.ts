import { decompress, describe, loadCore, loadEntry, StaleFiles } from './loader.ts';
import type { GlinetRpcSource, Transport } from './sources/glinet-rpc.ts';
import type { DataSource } from './sources/source.ts';

interface Host {
  $el: HTMLElement;
  api?: Record<string, (params: unknown) => unknown> | null;
  source?: DataSource | null;
  preview?: boolean;
  $rpcRequest?: (method: string, params: unknown[], options: { timeout: number }) => unknown;
  waylineUnmount?: (() => void) | null;
  waylineGone?: boolean;
}

type CreateElement = (tag: string, data?: Record<string, unknown>) => unknown;

const sourceFor = (host: Host, Rpc: typeof GlinetRpcSource): DataSource => {
  if (host.source) return host.source;
  const transport: Transport = (object, method, params, timeout) => {
    if (host.api) return host.api[method](params);
    if (typeof host.$rpcRequest !== 'function')
      throw Error('The router page API is missing. Reload the page or update the firmware.');
    return host.$rpcRequest('call', ['sid', object, method, params], { timeout });
  };
  return new Rpc(transport);
};

async function draw(host: Host): Promise<void> {
  try {
    const core = await loadCore();
    if (host.waylineGone) return;
    host.waylineUnmount = core.mount(host.$el, {
      source: sourceFor(host, core.GlinetRpcSource),
      preview: !!host.preview,
      load: loadEntry,
      decompress,
    });
  } catch (error) {
    if (host.waylineGone) return;
    const message = document.createElement('p');
    message.setAttribute('role', 'alert');
    message.textContent =
      error instanceof StaleFiles
        ? describe(error)
        : 'Wayline could not load its page files (' +
          describe(error) +
          '). Reload the page. If this persists, reinstall Wayline.';
    host.$el.replaceChildren(message);
  }
}

export default {
  name: 'Wayline',
  props: { api: Object, preview: Boolean, source: Object },
  render(this: Host, create: CreateElement) {
    return create('div', { class: 'wl-host' });
  },
  mounted(this: Host) {
    this.waylineGone = false;
    void draw(this);
  },
  beforeDestroy(this: Host) {
    this.waylineGone = true;
    this.waylineUnmount?.();
    this.waylineUnmount = null;
  },
};
