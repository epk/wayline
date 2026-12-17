'use strict';
'require view';
'require rpc';

let requestId = 1;

const noArgMethods = new Set([
	'get_state',
	'get_diagnostics',
	'check_update',
	'install_update',
	'clear_update',
]);

async function callWayline(_object, method, params, timeout) {
	const controller = typeof AbortController === 'function' ? new AbortController() : null;
	const timer = controller ? window.setTimeout(() => controller.abort(), timeout || 12000) : null;
	const ubusParams = noArgMethods.has(method)
		? {}
		: { payload: JSON.stringify(params || {}) };
	try {
		const res = await fetch(rpc.getBaseURL() + '/wayline.' + method, {
			method: 'POST',
			credentials: 'same-origin',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify({
				jsonrpc: '2.0',
				id: requestId++,
				method: 'call',
				params: [rpc.getSessionID(), 'wayline', method, ubusParams],
			}),
			signal: controller ? controller.signal : undefined,
		});
		if (!res.ok) {
			throw new Error('HTTP ' + res.status + ' calling wayline.' + method);
		}
		const msg = await res.json();
		if (msg && msg.error) {
			throw new Error(msg.error.message || 'RPC error ' + msg.error.code);
		}
		if (!msg || !Array.isArray(msg.result)) {
			throw new Error('Unexpected ubus response from wayline.' + method);
		}
		const code = msg.result[0];
		if (code !== 0) {
			throw new Error(rpc.getStatusText(code) || 'ubus error ' + code);
		}
		const envelope = msg.result[1];
		if (!envelope || envelope.ok !== true) {
			throw new Error((envelope && envelope.error) || 'The operation failed.');
		}
		return envelope.result;
	} finally {
		if (timer !== null) {
			window.clearTimeout(timer);
		}
	}
}

return view.extend({
	handleSaveApply: null,
	handleSave: null,
	handleReset: null,

	render() {
		const host = E('div', { class: 'wl-host' }, [
			E('p', { class: 'spinning' }, _('Loading Wayline...')),
		]);

		import('/views/wayline/openwrt.js')
			.then((mod) => mod.mountWayline(host, callWayline))
			.catch((err) => {
				host.replaceChildren(
					E('div', { class: 'alert-message error' }, [
						E('p', {}, _('Failed to load Wayline UI: %s').format(err && err.message ? err.message : String(err))),
					]),
				);
			});

		return host;
	},
});
