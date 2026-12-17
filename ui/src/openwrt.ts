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

const urls = new Map<string, Promise<string>>();
const modules = new Map<string, Promise<Module>>();

const importUrl = (url: string): Promise<Module> => import(url) as Promise<Module>;

function cached<T>(map: Map<string, Promise<T>>, file: string, start: () => Promise<T>) {
  let entry = map.get(file);
  if (!entry) {
    entry = start();
    map.set(file, entry);
    entry.catch(() => {
      if (map.get(file) === entry) map.delete(file);
    });
  }
  return entry;
}

async function unpackGzip(file: string): Promise<string> {
  const deps = manifest.deps[file] || [];
  const [response, ...depUrls] = await Promise.all([
    fetch(manifest.base + file + '.gz'),
    ...deps.map(gzipBlobUrl),
  ]);
  if (!response.ok || !response.body) {
    throw new StaleFiles(
      'Wayline page files changed on the router (HTTP ' + response.status + '). Reload the page.',
    );
  }
  let code = await new Response(response.body.pipeThrough(new DecompressionStream('gzip'))).text();
  deps.forEach((dep, i) => {
    for (const quote of ['"', "'", '`'])
      code = code.split(quote + './' + dep + quote).join(JSON.stringify(depUrls[i]));
  });
  return URL.createObjectURL(new Blob([code], { type: 'text/javascript' }));
}

const gzipBlobUrl = (file: string): Promise<string> => cached(urls, file, () => unpackGzip(file));

const loadGzip = (file: string): Promise<Module> =>
  cached(modules, file, () => gzipBlobUrl(file).then(importUrl));

const hasNativeGzip = (): boolean => typeof DecompressionStream === 'function';

export async function mountWayline(el: HTMLElement, transport: Transport): Promise<() => void> {
  try {
    const useGzip = hasNativeGzip();
    const core = useGzip ? ((await loadGzip(manifest.core)) as unknown as Core) : await loadCore();
    const loadEntry = useGzip
      ? (name: ChunkName): Promise<Module> => loadGzip(manifest.entries[name])
      : loadZstdEntry;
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
