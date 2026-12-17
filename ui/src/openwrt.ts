import { manifest } from '\0wayline-manifest';
import {
  decompress,
  describe,
  loadCore,
  loadEntry as loadZstdEntry,
  StaleFiles,
} from './loader.ts';
import type { Core } from './loader.ts';
import type { ChunkName } from './runtime.ts';
import type { Transport } from './sources/glinet-rpc.ts';

type Module = Record<string, unknown>;

const modules = new Map<string, Promise<Module>>();

const importUrl = (url: string): Promise<Module> => import(url) as Promise<Module>;

function loadNative(file: string): Promise<Module> {
  let entry = modules.get(file);
  if (!entry) {
    entry = importUrl(manifest.base + file);
    modules.set(file, entry);
    entry.catch(() => {
      if (modules.get(file) === entry) modules.delete(file);
    });
  }
  return entry;
}

const loadNativeEntry = (name: ChunkName): Promise<Module> => loadNative(manifest.entries[name]);

export async function mountWayline(el: HTMLElement, transport: Transport): Promise<() => void> {
  try {
    let core: Core;
    let loadEntry: (name: ChunkName) => Promise<Module>;
    try {
      core = (await loadNative(manifest.core)) as unknown as Core;
      loadEntry = loadNativeEntry;
    } catch {
      core = await loadCore();
      loadEntry = loadZstdEntry;
    }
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
