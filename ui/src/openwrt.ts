import { decompress, describe, loadCore, loadEntry, StaleFiles } from './loader.ts';
import type { Transport } from './sources/glinet-rpc.ts';

export async function mountWayline(el: HTMLElement, transport: Transport): Promise<() => void> {
  try {
    const core = await loadCore();
    return core.mount(el, {
      source: new core.GlinetRpcSource(transport),
      preview: false,
      load: loadEntry,
      decompress,
    });
  } catch (error) {
    const message = document.createElement('p');
    message.setAttribute('role', 'alert');
    message.textContent =
      error instanceof StaleFiles
        ? describe(error)
        : 'Wayline could not load its page files (' +
          describe(error) +
          '). Reload the page. If this persists, reinstall Wayline.';
    el.replaceChildren(message);
    return () => {};
  }
}
