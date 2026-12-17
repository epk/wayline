import { Button } from '@ui-sdk/react/button';
import { Modal } from '../modal.tsx';
import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from '@ui-sdk/react/segmented-control';
import { Switch, SwitchThumb } from '@ui-sdk/react/switch';
import { Toggle } from '@ui-sdk/react/toggle';
import { useMemo, useState, type ReactNode } from 'react';
import { Chart, type Band, type Line, type Marker } from '../chart.tsx';
import { changeFor, IncidentList, rangeIncidents, subjectName, tunnelName } from '../common.tsx';
import {
  egressFor,
  endpointPrefix,
  latencyLines,
  latencyX,
  liveLoss,
  tunnelLoss,
  friendlyUplink,
  uplinkLoss,
  uplinkPrefix,
  type Loss,
} from '../derived.ts';
import { dash, finite, fixed, ms, percent, place } from '../format.ts';
import { score } from '../mos.ts';
import { some, summarize, type LatencyLine, type Stats } from '../series.ts';
import {
  askToggle,
  busy,
  busyAction,
  busyTunnel,
  can,
  chooseTarget,
  controlReason,
  cursor,
  destinations,
  exitTunnel,
  highlight,
  isolate,
  isolated,
  latencyData,
  pendingStop,
  primarySelected,
  readError,
  ready,
  selectable,
  selectedTarget,
  selectedTunnel,
  selectExit,
  selectReason,
  setTunnelEnabled,
  state,
  wanAvailable,
} from '../store.ts';
import type { Column, Tunnel, Uplink } from '../types.ts';
import {
  Badge,
  CALL_QUALITY,
  Tip,
  Mos,
  MosExplain,
  Panel,
  scaleNote,
  Strip,
  StripLegend,
  Tag,
  UptimeExplain,
  When,
} from '../ui.tsx';

const palette = Array.from({ length: 8 }, (_, i) => 'series-' + (i + 1));
const isServer = (id: string) => id.startsWith(endpointPrefix);
const isUplink = (id: string) => id.startsWith(uplinkPrefix);
const ownerOf = (id: string) => (isServer(id) ? id.slice(endpointPrefix.length) : id);

export const seriesColor = (id: string): string => {
  const owner = ownerOf(id);
  if (owner === 'wan' || isUplink(id)) return 'muted';
  const tunnels = state.value.tunnels;
  const index = tunnels.findIndex((t) => t.id === owner);
  if (index >= 0 && tunnels[index].preferred) return 'brand';
  return palette[(index < 0 ? 0 : index) % palette.length];
};

export const seriesName = (line: { id: string; name: string }): string => {
  if (line.id === 'wan') return 'Direct internet (no VPN)';
  if (isUplink(line.id)) {
    const raw = line.id.slice(uplinkPrefix.length);
    const label = friendlyUplink(line.id, raw, '');
    return label.sub ? label.title + ' (' + label.sub + ')' : label.title;
  }
  return line.name;
};

interface Row {
  key: string;
  owner: string;
  name: string;
  color: string;
  dashed: boolean;
  tunnel: boolean;
  line: LatencyLine;
  stats: Stats;
  index: number;
}

function StopDialog() {
  const t = state.value.tunnels.find((row) => row.id === pendingStop.value) || null;
  const name = t ? t.name : 'the tunnel';
  return (
    <Modal
      open={!!t}
      onClose={() => (pendingStop.value = '')}
      title={'Stop ' + name + '?'}
      className="wl-alert"
      alert
    >
      <h2>Stop {name}?</h2>
      <p>Traffic may bypass the VPN while the tunnel is stopped.</p>
      <div className="wl-actions">
        <Button className="wl-button" onClick={() => (pendingStop.value = '')}>
          Keep running
        </Button>
        <Button
          className="wl-button wl-danger"
          data-agent-confirm={'Stops the VPN tunnel ' + name + '; traffic may leave over WAN'}
          onClick={() => {
            pendingStop.value = '';
            if (t) void setTunnelEnabled(t);
          }}
        >
          Stop {name}
        </Button>
      </div>
    </Modal>
  );
}

const tone = (t: Tunnel) => (!t.enabled ? 'off' : t.connected ? 'ok' : 'down');

const PERCENTILE_NOTE =
  'Estimated from 16 latency bins, so it can be off by up to one bin: under 1 ms below 3 ms, under 5 ms below 20 ms, 50 ms between 100 and 150 ms.';

function LineKey(props: {
  highlighted: string;
  items: { label: string; style: 'solid' | 'band' | 'dashed' | 'dotted'; title?: string }[];
}) {
  return (
    <div className="wl-line-key">
      <ul aria-label="How to read the latency chart">
        {props.items.map((item) => (
          <li key={item.label}>
            <svg viewBox="0 0 28 12" width="28" height="12" aria-hidden="true">
              {item.style === 'band' ? (
                <rect x="0" y="2" width="28" height="8" rx="2" className="wl-key-band" />
              ) : (
                <line
                  x1="1"
                  y1="6"
                  x2="27"
                  y2="6"
                  className="wl-key-line"
                  strokeWidth={item.style === 'solid' ? 2 : 1.5}
                  strokeDasharray={
                    item.style === 'dashed' ? '5 3' : item.style === 'dotted' ? '1.5 3' : undefined
                  }
                />
              )}
            </svg>
            {item.title ? <Tip text={item.title}>{item.label}</Tip> : item.label}
          </li>
        ))}
      </ul>
      <p className="wl-muted wl-key-for">
        {props.highlighted ? (
          <>
            Range lines: <strong>{props.highlighted}</strong>
          </>
        ) : (
          'Press a path name to draw its range'
        )}
      </p>
    </div>
  );
}

function TunnelTable() {
  const s = state.value;
  const endpoints = s.config.endpointDiagnostics ? s.endpoints : [];
  const showServer = !!s.config.endpointDiagnostics;
  const diag = (id: string) => {
    const d = s.diagnostics[selectedTarget.value] || {};
    return finite(d[id]) ? d[id] : null;
  };
  const primary = primarySelected.value;
  const liveAt = (id: string) => ((s.live || {})[selectedTarget.value] || {})[id] || null;
  const medianOf = (t: Tunnel) => {
    if (primary) return finite(t.median) ? t.median : null;
    const stat = liveAt(t.id);
    return stat && finite(stat.median) ? stat.median : diag(t.id);
  };
  const active = s.tunnels.find((t) => t.preferred);
  const activeMedian = active ? medianOf(active) : null;
  const comparable = s.tunnels.filter((t) => t.connected && finite(medianOf(t))).length >= 2;
  const note = (t: Tunnel) => {
    const median = medianOf(t);
    if (comparable && !t.preferred && activeMedian !== null && finite(median)) {
      const diff = activeMedian - median;
      if (Math.abs(diff) <= 3)
        return { text: 'About the same as the active exit', cls: '', title: '' };
      if (diff > 0)
        return {
          text: diff.toFixed(2) + ' ms faster than the active exit',
          cls: 'wl-note-faster',
          title: '',
        };
      return { text: (-diff).toFixed(2) + ' ms slower than the active exit', cls: '', title: '' };
    }
    return null;
  };
  const rowNote = (t: Tunnel) => {
    if (t.preferred || !t.enabled || !can.value.select) return '';
    if (!selectable(t)) return 'Cannot be the exit: ' + (t.selectReason || t.reason);
    if (s.auto.enabled && s.config.autoTunnels.includes(t.monitorId) && !t.eligible)
      return 'Automatic switching skips it: ' + t.reason;
    return '';
  };
  const uplinks = s.config.directWan
    ? s.uplinks.slice().sort((a, b) => Number(b.active) - Number(a.active))
    : [];
  const uplinkName = (u: Uplink) => {
    const label = friendlyUplink(u.id, u.interface, u.device);
    const full = label.sub ? label.title + ' (' + label.sub + ')' : label.title;
    return !u.active ? full : 'Direct internet · ' + full;
  };
  const unmeasurable = (u: Uplink) =>
    u.state === 'route_mismatch' || u.state === 'route_unavailable';
  const metric = (label: string, value: ReactNode, sub?: ReactNode, title?: string) => (
    <div>
      <dt>{title ? <Tip text={title}>{label}</Tip> : label}</dt>
      <dd>
        <span className="wl-metric-value">{value}</span>
        {sub !== undefined && sub !== '' && sub !== null && <small>{sub}</small>}
      </dd>
    </div>
  );
  const lossValue = (loss: Loss) =>
    loss.sent ? <span className="wl-num">{percent(loss.pct)}</span> : dash;
  const lossSub = (loss: Loss, unit: string) =>
    loss.sent ? loss.lost + ' of ' + loss.sent + ' ' + unit : undefined;
  return (
    <div
      className="wl-exits"
      role="region"
      aria-label="Exit tunnels table"
      aria-busy={!ready.value && !readError.value ? 'true' : 'false'}
    >
      <ul className="wl-pathlist">
        {s.tunnels.map((t) => {
          const n = note(t);
          const id = egressFor(t.id);
          const exitIp = id && id.ip && !id.error ? id : null;
          const isExit = exitTunnel.value?.id === t.id;
          const change = changeFor(t.id);
          const stat = primary ? null : liveAt(t.id);
          const median = medianOf(t);
          const loss = primary ? tunnelLoss(t) : liveLoss(stat);
          const rawJitter = primary ? t.jitter : stat ? stat.jitter : null;
          const jitter = finite(rawJitter) ? rawJitter : null;
          const server = endpoints.find((e) => e.tunnel === t.id) || null;
          const serverDiag =
            server && server.address ? (s.diagnostics[server.address] || {}).wan : null;
          const extra = rowNote(t);
          return (
            <li
              key={t.id}
              className={
                'wl-pathcard ' +
                (selectedTunnel.value === t.id ? 'wl-selected ' : '') +
                (t.preferred ? 'wl-active' : '')
              }
            >
              <div className="wl-pathcard-head">
                <div className="wl-pathcard-title">
                  <div className="wl-name-line">
                    <Badge tone={tone(t)}>
                      <span className="wl-sr">{t.stateLabel}</span>
                    </Badge>
                    <Toggle
                      className="wl-name"
                      title={'Show the min–max band of ' + t.name + ' in the latency chart'}
                      pressed={selectedTunnel.value === t.id}
                      onPressedChange={() => highlight(t.id)}
                    >
                      <span className="wl-sr">Band of </span>
                      {t.name}
                    </Toggle>
                    {t.preferred && <Tag>Active exit</Tag>}
                    {change && <Tag title={change.text}>Changed</Tag>}
                  </div>
                  <div className="wl-muted wl-status">
                    {exitIp && !isExit
                      ? 'Exit IP ' +
                        exitIp.ip +
                        (place(exitIp.location) ? ', ' + place(exitIp.location) : '')
                      : t.stateLabel}
                    {extra && ' · ' + extra}
                  </div>
                </div>
                <div className="wl-actions">
                  {!t.preferred && t.enabled && (
                    <Button
                      className="wl-button"
                      focusableWhenDisabled
                      aria-label={'Use ' + t.name + ' as exit'}
                      title={
                        !can.value.select
                          ? selectReason.value
                          : !selectable(t)
                            ? t.selectReason || t.reason
                            : undefined
                      }
                      disabled={busy.value || !selectable(t) || !can.value.select}
                      data-agent-confirm={
                        'Makes ' +
                        t.name +
                        ' the VPN exit for new connections, replacing ' +
                        (exitTunnel.value ? exitTunnel.value.name : 'the direct WAN exit')
                      }
                      onClick={() => void selectExit(t)}
                    >
                      {busyTunnel.value === t.id && busyAction.value === 'select'
                        ? 'Applying…'
                        : 'Use as exit'}
                    </Button>
                  )}
                  {busyTunnel.value === t.id && busyAction.value === 'toggle' ? (
                    <span className="wl-muted" role="status">
                      {t.enabled ? 'Stopping…' : 'Starting…'}
                    </span>
                  ) : (
                    <label
                      className="wl-switch"
                      title={
                        !t.controllable
                          ? 'Native tunnel control is unavailable.'
                          : !can.value.control
                            ? controlReason.value
                            : undefined
                      }
                    >
                      <Switch
                        aria-label={'Run ' + t.name}
                        checked={t.enabled}
                        disabled={busy.value || !t.controllable || !can.value.control}
                        data-agent-confirm={
                          t.enabled
                            ? undefined
                            : 'Starts the VPN tunnel ' + t.name + ' on the router'
                        }
                        onCheckedChange={(on, details) => {
                          details.cancel();
                          if (on !== t.enabled) askToggle(t);
                        }}
                      >
                        <SwitchThumb />
                      </Switch>
                      <span aria-hidden="true">{t.enabled ? 'Running' : 'Stopped'}</span>
                    </label>
                  )}
                </div>
              </div>
              <dl className="wl-metrics">
                {metric(
                  'Latency',
                  median !== null ? (
                    <>
                      <span className="wl-num wl-big">{fixed(median)}</span>
                      <small className="wl-unit"> ms</small>
                    </>
                  ) : primary ? (
                    <span className="wl-num wl-big">{fixed(t.median)}</span>
                  ) : (
                    <span className="wl-muted">No data yet</span>
                  ),
                  n ? <span className={n.cls}>{n.text}</span> : undefined,
                )}
                {metric('Jitter', <span className="wl-num">{ms(jitter)}</span>)}
                {metric(
                  'Loss',
                  lossValue(loss),
                  lossSub(loss, 'probes lost'),
                  loss.lost + ' of ' + loss.sent + ' probes lost',
                )}
                {metric(
                  'Call quality',
                  <Mos compact score={score(median, jitter, loss.pct)} />,
                  undefined,
                  CALL_QUALITY,
                )}
                {showServer &&
                  metric(
                    'To server',
                    server && server.address ? (
                      <span className="wl-num">{finite(serverDiag) ? ms(serverDiag) : dash}</span>
                    ) : (
                      <span className="wl-muted">No endpoint</span>
                    ),
                    server && server.address ? server.address : undefined,
                    server && !server.address && server.reason
                      ? server.reason
                      : 'Latency to the VPN server over the WAN, outside the tunnel.',
                  )}
              </dl>
            </li>
          );
        })}
        {uplinks.map((u) => {
          const change = changeFor(u.id);
          const key = u.active ? 'wan' : u.id;
          const stat = primary ? null : liveAt(key);
          const value = stat && finite(stat.median) ? stat.median : diag(key);
          const loss = primary ? uplinkLoss(u) : liveLoss(stat);
          const rawJitter = primary ? u.jitter : stat ? stat.jitter : null;
          const jitter = finite(rawJitter) ? rawJitter : null;
          return (
            <li key={u.id} className="wl-pathcard wl-uplink-row">
              <div className="wl-pathcard-head">
                <div className="wl-pathcard-title">
                  <div className="wl-name-line">
                    <span className="wl-name wl-wan-name">{uplinkName(u)}</span>
                    {u.active && <Tag>Active uplink</Tag>}
                    {change && <Tag title={change.text}>Changed</Tag>}
                  </div>
                  <div className="wl-muted wl-status">
                    {!u.active && u.address ? 'Address ' + u.address : 'Without VPN'}
                  </div>
                </div>
              </div>
              <dl className="wl-metrics">
                {metric(
                  'Latency',
                  !u.active && unmeasurable(u) ? (
                    <span title="The router sends this traffic through the active uplink.">
                      Not measurable
                    </span>
                  ) : value !== null ? (
                    <>
                      <span className="wl-sr">Without VPN: </span>
                      <span className="wl-num wl-big">{fixed(value)}</span>
                      <small className="wl-unit"> ms</small>
                    </>
                  ) : (
                    <span className="wl-muted">No data yet</span>
                  ),
                )}
                {metric('Jitter', <span className="wl-num">{ms(jitter)}</span>)}
                {metric(
                  'Loss',
                  lossValue(loss),
                  lossSub(loss, loss.source === 'range' ? 'lost in range' : 'probes lost'),
                  loss.source === 'range' ? 'Loss over the selected range from history' : undefined,
                )}
                {metric(
                  'Call quality',
                  <Mos compact score={score(value, jitter, loss.pct)} />,
                  undefined,
                  CALL_QUALITY,
                )}
                {showServer && <div aria-hidden="true" />}
              </dl>
            </li>
          );
        })}
      </ul>
      {!s.tunnels.length && (
        <div className="wl-empty" role="status">
          {!ready.value
            ? readError.value
              ? 'Tunnel state is unavailable.'
              : 'Loading tunnels…'
            : readError.value
              ? 'Tunnel state could not be read.'
              : 'No configured VPN tunnels available.'}
        </div>
      )}
    </div>
  );
}

const columns = [
  { key: 'last', label: 'Last' },
  { key: 'mean', label: 'Mean' },
  { key: 'min', label: 'Min' },
  { key: 'max', label: 'Max' },
  { key: 'jitter', label: 'Jitter' },
  { key: 'loss', label: 'Loss' },
  { key: 'mos', label: 'Call quality' },
  { key: 'cursor', label: 'At cursor' },
] as const;
type SortKey = 'name' | (typeof columns)[number]['key'];

const read = (row: Row, key: SortKey, at: number): number | null => {
  if (key === 'cursor') return at >= 0 && finite(row.line.median[at]) ? row.line.median[at] : null;
  if (key === 'mos') return row.stats.score ? row.stats.score.mos : null;
  if (key === 'name') return null;
  return row.stats[key];
};

function History() {
  const [sort, setSort] = useState<{ key: SortKey; dir: number }>({ key: 'last', dir: -1 });
  const [focus, setFocus] = useState(-1);
  const lines = latencyLines.value;
  const x = latencyX.value;
  const doc = latencyData.value.doc;
  const tunnels = state.value.tunnels;
  const built = useMemo(() => {
    const order = (id: string) => (isServer(id) ? 0 : id === 'wan' || isUplink(id) ? 1 : 2);
    const kept = lines.filter(
      (l) =>
        !isServer(l.id) ||
        (state.value.config.endpointDiagnostics &&
          lines.some((o) => !isServer(o.id) && o.id === ownerOf(l.id)) &&
          some(l.median, finite)),
    );
    const sorted = kept.slice().sort((a, b) => order(a.id) - order(b.id));
    const latency: Line[] = [];
    const ys: Column[] = [];
    const bands: Band[] = [];
    const owners: string[] = [];
    const bandOwner: (string | null)[] = [];
    const rows: Row[] = [];
    const lineAt: LatencyLine[] = [];
    sorted.forEach((l) => {
      const server = isServer(l.id);
      const muted = l.id === 'wan' || isUplink(l.id);
      const owner = ownerOf(l.id);
      const preferred = !muted && !server && !!tunnels.find((t) => t.id === owner)?.preferred;
      const color = seriesColor(l.id);
      const name = seriesName(l);
      const index = latency.length;
      latency.push({
        label: name,
        color,
        width: server ? 1 : muted ? 1.2 : preferred ? 2 : 1.5,
        ...(server ? { dash: [6, 4] } : {}),
      });
      ys.push(l.median);
      owners.push(owner);
      bandOwner.push(null);
      if (!muted && !server) {
        latency.push({ label: name + ' min', color, helper: true, show: false });
        ys.push(l.min);
        owners.push(owner);
        bandOwner.push(owner);
        latency.push({ label: name + ' max', color, helper: true, show: false });
        ys.push(l.max);
        owners.push(owner);
        bandOwner.push(owner);
        bands.push({ upper: index + 2, lower: index + 1, color, alpha: 0.15 });
        latency.push({
          label: name + ' 95th percentile',
          color,
          width: 1,
          dash: [5, 3],
          quiet: true,
        });
        ys.push(l.p95);
        owners.push(owner);
        bandOwner.push(owner);
        latency.push({
          label: name + ' 99th percentile',
          color,
          width: 1,
          dash: [1, 3],
          quiet: true,
        });
        ys.push(l.p99);
        owners.push(owner);
        bandOwner.push(owner);
      }
      lineAt[index] = l;
      rows.push({
        key: l.id,
        owner,
        name,
        color,
        dashed: server,
        tunnel: !muted && !server,
        line: l,
        stats: summarize(l),
        index,
      });
    });
    const simple = (pick: (l: LatencyLine) => Column) => ({
      lines: rows.map((r) => ({
        label: r.name,
        color: r.color,
        width: r.dashed ? 1 : 1.5,
        ...(r.dashed ? { dash: [6, 4] } : {}),
      })),
      ys: rows.map((r) => pick(r.line)),
    });
    return {
      latency,
      ys,
      bands,
      owners,
      bandOwner,
      rows,
      lineAt,
      jitter: simple((l) => l.jitter),
      loss: simple((l) => l.loss),
    };
  }, [lines, tunnels]);

  const band = isolated.value.length === 1 ? isolated.value[0] : selectedTunnel.value;
  const shown = (owner: string) => !isolated.value.length || isolated.value.includes(owner);
  const visible = built.owners.map(
    (o, i) => shown(o) && (built.bandOwner[i] === null || o === band),
  );
  const rowVisible = built.rows.map((r) => shown(r.owner));
  const markers: Marker[] = useMemo(
    () => [
      ...(doc?.events || []).map((e) => ({ at: e.at, tone: 'event' as const, text: e.text })),
      ...(doc?.incidents || []).map((i) => ({
        at: i.start,
        tone: 'danger' as const,
        text: (i.name || subjectName(i.subject)) + ': ' + (i.detail || 'all probes lost'),
      })),
    ],
    [doc],
  );
  const at = cursor.value;
  const sorted = useMemo(() => {
    const { key, dir } = sort;
    const groups = new Map<string, Row[]>();
    built.rows.forEach((row) => {
      if (!groups.has(row.owner)) groups.set(row.owner, []);
      groups.get(row.owner)?.push(row);
    });
    const ordered = Array.from(groups.values()).map((rows) =>
      rows.sort((a, b) => Number(a.dashed) - Number(b.dashed)),
    );
    const lead = (rows: Row[]) => rows.find((r) => !r.dashed) || rows[0];
    ordered.sort((a, b) => {
      const p = lead(a);
      const q = lead(b);
      if (key === 'name') return dir * p.name.localeCompare(q.name);
      const u = read(p, key, at);
      const v = read(q, key, at);
      if (u === null || v === null) return Number(u === null) - Number(v === null);
      return dir * (u - v);
    });
    return ordered.flat();
  }, [built, sort, at]);
  const sortBy = (key: SortKey) =>
    setSort(sort.key === key ? { key, dir: -sort.dir } : { key, dir: key === 'name' ? 1 : -1 });
  const ariaSort = (key: SortKey) =>
    sort.key !== key ? 'none' : sort.dir > 0 ? 'ascending' : 'descending';
  const data = latencyData.value;
  let note = '';
  if (!ready.value)
    note = readError.value ? 'Tunnel state could not be read.' : 'Reading tunnel state…';
  else if (data.error) note = data.error;
  else if (!tunnels.length && !state.value.config.directWan) note = 'No tunnels to show.';
  else if (!lines.length || lines.every((l) => !some(l.median, finite)))
    note = data.loaded && !data.loading ? 'No measurements in this range.' : 'Loading history…';
  const target = selectedTarget.value;
  const fmt = (v: number) => v.toFixed(2) + ' ms';
  const active = (row: Row) => row.tunnel && !!tunnels.find((t) => t.id === row.owner)?.preferred;
  const pick = (row: Row, e: Event | undefined) => {
    const k = e as KeyboardEvent | PointerEvent | undefined;
    // A finger has no Ctrl key, so each tap adds or removes one series.
    const touch = !!k && 'pointerType' in k && k.pointerType !== '' && k.pointerType !== 'mouse';
    isolate(row.owner, row.tunnel, !!k && (touch || k.ctrlKey || k.metaKey || k.shiftKey));
  };
  return (
    <Panel
      id="wl-latency-title"
      title={'Latency to ' + target}
      sub={scaleNote('medians') + '. Gaps mean no measurement.'}
      foot={
        <>
          <ul className="wl-tips wl-for-mouse" aria-label="Chart controls">
            <li>Click a series to show only it</li>
            <li>
              <kbd>Ctrl</kbd> or <kbd>⌘</kbd>-click to add more
            </li>
            <li>Drag to zoom</li>
            <li>Double-click to reset</li>
          </ul>
          <ul className="wl-tips wl-for-touch" aria-label="Chart controls">
            <li>Tap series to show only those</li>
            <li>Tap one again to hide it</li>
            <li>Pick a range above to zoom</li>
          </ul>
        </>
      }
    >
      {built.rows.length > 0 && (
        <div
          className="wl-scroll wl-stack"
          tabIndex={0}
          role="region"
          aria-label="Per-series statistics"
        >
          <div className="wl-sort-by">
            <label>
              Sort by{' '}
              <select
                value={sort.key}
                onChange={(e) => {
                  const key = e.target.value as SortKey;
                  setSort({ key, dir: key === 'name' ? 1 : -1 });
                }}
              >
                <option value="name">Series</option>
                {columns.map((c) => (
                  <option key={c.key} value={c.key}>
                    {c.label}
                  </option>
                ))}
              </select>
            </label>
            <select
              aria-label="Order"
              value={sort.dir}
              onChange={(e) => setSort({ key: sort.key, dir: Number(e.target.value) })}
            >
              <option value={-1}>{sort.key === 'name' ? 'Z to A' : 'Highest first'}</option>
              <option value={1}>{sort.key === 'name' ? 'A to Z' : 'Lowest first'}</option>
            </select>
          </div>
          <table className="wl-table wl-series">
            <caption className="wl-sr">
              Per-series statistics for the selected range, in milliseconds
            </caption>
            <thead>
              <tr>
                <th scope="col" aria-sort={ariaSort('name')}>
                  <Button className="wl-sort" onClick={() => sortBy('name')}>
                    <span className="wl-sr">Sort by </span>
                    Series <span className="wl-muted">(ms)</span>
                  </Button>
                </th>
                {columns.map((c) => (
                  <th key={c.key} scope="col" className="wl-n" aria-sort={ariaSort(c.key)}>
                    <Button className="wl-sort" onClick={() => sortBy(c.key)}>
                      <span className="wl-sr">Sort by </span>
                      {c.label}
                    </Button>
                    {c.key === 'mos' && (
                      <Tip text="Call quality for the range, from its average latency and jitter and its loss.">
                        <span aria-hidden="true">?</span>
                        <span className="wl-sr">About call quality</span>
                      </Tip>
                    )}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {sorted.map((row) => (
                <tr
                  key={row.key}
                  className={
                    (isolated.value.includes(row.owner) ? 'wl-on ' : '') +
                    (isolated.value.length && !isolated.value.includes(row.owner) ? 'wl-dim' : '')
                  }
                  onMouseEnter={() => setFocus(row.index)}
                  onMouseLeave={() => setFocus(-1)}
                  onFocus={() => setFocus(row.index)}
                  onBlur={() => setFocus(-1)}
                >
                  <th scope="row">
                    <svg
                      className="wl-swatch"
                      width="20"
                      height="4"
                      viewBox="0 0 20 4"
                      aria-hidden="true"
                    >
                      <line
                        x1="0"
                        y1="2"
                        x2="20"
                        y2="2"
                        style={{ stroke: 'var(--wl-' + row.color + ')' }}
                        strokeDasharray={row.dashed ? '4 3' : undefined}
                      />
                    </svg>
                    <Toggle
                      className="wl-sort"
                      pressed={isolated.value.includes(row.owner)}
                      onPressedChange={(_on, details) => {
                        details.cancel();
                        pick(row, details.event);
                      }}
                    >
                      <span className="wl-sr">Show only </span>
                      {row.name}
                      {row.dashed ? '' : <span className="wl-sr"> path</span>}
                    </Toggle>
                    {active(row) && <Tag>Active exit</Tag>}
                  </th>
                  <td className="wl-n wl-num" data-label="Last">
                    {fixed(row.stats.last)}
                  </td>
                  <td className="wl-n wl-num" data-label="Mean">
                    {fixed(row.stats.mean)}
                  </td>
                  <td className="wl-n wl-num" data-label="Min">
                    {fixed(row.stats.min)}
                  </td>
                  <td className="wl-n wl-num" data-label="Max">
                    {fixed(row.stats.max)}
                  </td>
                  <td className="wl-n wl-num" data-label="Jitter">
                    {fixed(row.stats.jitter)}
                  </td>
                  <td
                    className="wl-n wl-num"
                    data-label="Loss"
                    title={row.stats.lost + ' of ' + row.stats.sent + ' probes lost to ' + target}
                  >
                    {percent(row.stats.loss)}
                  </td>
                  <td className="wl-n wl-num" data-label="Call quality">
                    {row.stats.score ? row.stats.score.mos.toFixed(2) : dash}
                  </td>
                  <td className="wl-n wl-num" data-label="At cursor">
                    {at >= 0 && finite(row.line.median[at])
                      ? (row.line.median[at] as number).toFixed(2)
                      : dash}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className="wl-chart-area">
        {note && (
          <div className="wl-chart-note" role="status">
            {note}
          </div>
        )}
        <Chart
          title="Latency (ms)"
          detail={scaleNote('medians')}
          label={'Latency to ' + target + ' through each path'}
          extra={(i, at) => {
            const l = built.lineAt[i];
            if (!l) return '';
            const p = (name: string, col: Column) =>
              finite(col[at]) ? ' · ' + name + ' ' + (col[at] as number).toFixed(1) : '';
            return p('typical', l.p50) + p('slow', l.p95) + p('slowest', l.p99);
          }}
          x={x}
          ys={built.ys}
          lines={built.latency}
          bands={built.bands}
          visible={visible}
          focus={focus}
          format={fmt}
          axis={(v) => String(Math.round(v))}
          markers={markers}
          legend={false}
          height={230}
          y={(_l, high) => [0, high > 0 ? high * 1.15 : 25]}
          onCursor={(i) => {
            if (cursor.value !== i) cursor.value = i;
          }}
        >
          <LineKey
            highlighted={band ? subjectName(band) : ''}
            items={[
              { label: 'Median', style: 'solid' },
              { label: 'Fastest to slowest reply', style: 'band' },
              { label: 'Slowest 5 % of replies', style: 'dashed', title: PERCENTILE_NOTE },
              { label: 'Slowest 1 % of replies', style: 'dotted', title: PERCENTILE_NOTE },
            ]}
          />
        </Chart>
        <Chart
          title="Jitter (ms)"
          detail={scaleNote('buckets')}
          label={'Jitter to ' + target + ' through each path'}
          x={x}
          ys={built.jitter.ys}
          lines={built.jitter.lines}
          visible={rowVisible}
          format={fmt}
          axis={(v) => (v < 10 ? v.toFixed(1) : String(Math.round(v)))}
          markers={markers}
          legend={false}
          height={130}
          y={(_l, high) => [0, high > 0 ? high * 1.2 : 2]}
        />
        <Chart
          title="Packet loss (%)"
          detail={scaleNote('buckets')}
          label={'Packet loss to ' + target + ' through each path'}
          x={x}
          ys={built.loss.ys}
          lines={built.loss.lines}
          visible={rowVisible}
          format={(v) => v.toFixed(1) + ' %'}
          axis={(v) => (Number.isInteger(v) ? String(v) : v.toFixed(1))}
          markers={markers}
          legend={false}
          height={110}
          y={(_l, high) => [0, Math.min(100, Math.max(2, high * 1.3))]}
        />
      </div>
      {doc && built.rows.length > 0 && (
        <section className="wl-sub" aria-labelledby="wl-strips-title">
          <h3 id="wl-strips-title">Uptime by bucket</h3>
          <p className="wl-muted">
            {scaleNote('buckets')}. Hover or focus a strip and use the arrow keys to inspect a
            bucket.
          </p>
          {built.rows
            .filter((r) => !r.dashed)
            .map((r) => (
              <Strip
                key={r.key}
                name={r.name}
                sent={r.line.sent}
                lost={r.line.lost}
                start={doc.start}
                step={doc.step}
              />
            ))}
          <StripLegend />
          <UptimeExplain />
        </section>
      )}
      <section className="wl-sub" aria-labelledby="wl-range-incidents">
        <h3 id="wl-range-incidents">Incidents in range</h3>
        <IncidentList items={rangeIncidents()} />
      </section>
      <MosExplain inputs="Per path and range it uses the mean of the bucket medians, the mean bucket jitter, and lost / sent probes." />
    </Panel>
  );
}

export function PathsView() {
  const s = state.value;
  const auto = s.auto;
  const probe = s.probe || {};
  return (
    <>
      <Panel
        id="wl-exits-title"
        title="Exits and uplinks"
        sub={
          <span title={s.scope || undefined}>
            Ping to {selectedTarget.value} every {probe.interval || s.config.interval} s
            {finite(probe.timeout) ? ', timeout ' + probe.timeout / 1000 + ' s' : ''}. Loss and
            jitter cover the recent window.
          </span>
        }
        actions={
          destinations.value.length > 1 ? (
            <SegmentedControl
              className="wl-seg"
              aria-label="Destination"
              value={selectedTarget.value}
              onValueChange={(next) => {
                if (next) chooseTarget(next);
              }}
            >
              <SegmentedControlIndicator className="wl-seg-indicator" />
              {destinations.value.map((d) => (
                <SegmentedControlItem key={d} value={d}>
                  {d}
                </SegmentedControlItem>
              ))}
            </SegmentedControl>
          ) : undefined
        }
        foot={
          <>
            {!can.value.select && selectReason.value && <p>{selectReason.value}</p>}
            {s.config.directWan && s.uplinks.length > 0 && !wanAvailable.value && (
              <p role="note">
                The direct internet connection is unavailable.{' '}
                {s.wan.reason || 'The router did not give a reason.'}
              </p>
            )}
            <p>
              Changing the exit affects new connections. Stopping a tunnel may send traffic outside
              the VPN.
            </p>
          </>
        }
      >
        {auto.enabled && (
          <div className="wl-auto-line" role="status">
            <Badge tone={auto.needsAttention ? 'poor' : auto.paused ? 'fair' : 'good'}>
              {auto.needsAttention
                ? 'Automatic switching stopped'
                : auto.paused
                  ? 'Automatic switching paused'
                  : 'Automatic switching on'}
            </Badge>
            <span className="wl-muted">
              {auto.needsAttention
                ? 'It stopped after an uncertain request. Check the native VPN state, then turn automatic switching off and on again in Settings.'
                : auto.paused
                  ? 'The current exit is outside the allowed pool.'
                  : null}
              {auto.last ? (
                <>
                  {' '}
                  Last switch <When at={auto.last.at} />: {tunnelName(auto.last.from)} to{' '}
                  {tunnelName(auto.last.to)}. {auto.last.reason}
                </>
              ) : (
                ' No switch yet.'
              )}
            </span>
          </div>
        )}
        <TunnelTable />
      </Panel>
      <StopDialog />
      <History />
    </>
  );
}
