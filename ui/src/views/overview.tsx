import { Button } from '@ui-sdk/react/button';
import { useState, type ReactNode } from 'react';
import { IncidentList, tunnelName } from '../common.tsx';
import {
  activeUplink,
  friendlyUplink,
  egressFor,
  health,
  incidents,
  internet,
  lineFor,
  memUsed,
  routerLimits,
  toneLabel,
  vpn,
  wifiLevel,
  wifiRange,
  type Health,
  type PathHealth,
} from '../derived.ts';
import {
  band as bandName,
  offChannel,
  bytes,
  dash,
  dbm,
  finite,
  kbit,
  ms,
  percent,
  place,
  span,
} from '../format.ts';
import {
  busy,
  busyAction,
  busyTunnel,
  can,
  enableSetting,
  exitTunnel,
  latencyData,
  primary,
  primarySelected,
  ready,
  selectable,
  selectedTarget,
  selectExit,
  setView,
  state,
  wanAvailable,
} from '../store.ts';
import { Badge, CALL_QUALITY, Facts, Mos, scaleNote, Strip, Tag, When, type Tone } from '../ui.tsx';

function CopyIp(props: { ip: string; unverified?: boolean }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void navigator.clipboard?.writeText(props.ip).then(
      () => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      },
      () => {},
    );
  };
  return (
    <button
      type="button"
      className="wl-ip-copy wl-num"
      title={
        props.unverified ? 'Click to copy exit IP (read over plain HTTP).' : 'Click to copy exit IP'
      }
      onClick={copy}
    >
      <span>{props.ip}</span>
      <span className="wl-ip-copy-hint">{copied ? 'Copied' : 'Copy'}</span>
    </button>
  );
}

function ExitSwitcher() {
  const s = state.value;
  if (!s.tunnels.length) return null;
  const auto = s.auto;
  const autoPool = new Set(s.config.autoTunnels || []);
  const autoLabel = !auto.enabled
    ? 'Manual switching'
    : auto.needsAttention
      ? 'Auto-switch paused'
      : auto.paused
        ? 'Auto-switch paused (manual exit)'
        : 'Auto-switch on';
  return (
    <div className="wl-exit-switcher" role="group" aria-label="Switch VPN exit">
      <div className="wl-exit-pills">
        {s.tunnels.map((t) => {
          const isSwitching =
            busy.value && busyAction.value === 'select' && busyTunnel.value === t.id;
          const isManualOnly = auto.enabled && !autoPool.has(t.monitorId);
          const canSwitch = !busy.value && !t.preferred && selectable(t) && can.value.select;
          const dotTone = !t.enabled ? 'off' : t.connected ? 'ok' : 'down';
          const rtt = finite(t.median)
            ? ms(t.median)
            : t.connected
              ? '—'
              : t.enabled
                ? 'Down'
                : 'Off';
          return (
            <Button
              key={t.id}
              className={'wl-exit-pill' + (t.preferred ? ' wl-exit-pill-active' : '')}
              disabled={!canSwitch && !t.preferred}
              aria-pressed={t.preferred}
              title={
                t.preferred
                  ? t.name + ' is the active exit'
                  : t.selectReason || 'Switch exit to ' + t.name
              }
              onClick={() => {
                if (canSwitch) void selectExit(t);
              }}
            >
              <span className={'wl-dot wl-dot-' + dotTone} aria-hidden="true" />
              <span className="wl-exit-pill-name">{t.name}</span>
              <span className="wl-exit-pill-rtt wl-num">{isSwitching ? 'Switching…' : rtt}</span>
              {isManualOnly && <span className="wl-exit-pill-tag">Manual</span>}
            </Button>
          );
        })}
      </div>
      <span className="wl-exit-auto wl-muted wl-small">{autoLabel}</span>
    </div>
  );
}

function Hero() {
  const s = state.value;
  const exit = exitTunnel.value;
  const diag = (id: string) => {
    const d = s.diagnostics[selectedTarget.value] || {};
    return finite(d[id]) ? d[id] : null;
  };
  const direct = diag('wan');
  const exitLatency = !exit
    ? direct
    : primarySelected.value
      ? finite(exit.median)
        ? exit.median
        : null
      : diag(exit.id);
  const wanEgress = egressFor('wan');
  const heroEgress = exit ? egressFor(exit.id) : wanEgress;
  const uplink = activeUplink.value;
  const uplinkFriendly = uplink ? friendlyUplink(uplink.id, uplink.interface, uplink.device) : null;
  const wanLabel = uplinkFriendly
    ? uplinkFriendly.sub
      ? uplinkFriendly.title + ' · ' + uplinkFriendly.sub
      : uplinkFriendly.title
    : (wanEgress && wanEgress.interface) || 'WAN';
  const heroIp = heroEgress && !heroEgress.error ? heroEgress.ip : '';
  const heroUnverified = Boolean(heroIp && !heroEgress?.verified);
  const heroPlace = place(heroEgress?.location);
  const wanIp = wanEgress && !wanEgress.error ? wanEgress.ip : '';
  const wanPlace = place(wanEgress?.location);
  let comparison: {
    sentence: string;
    bars: { name: string; cls: string; width: string; text: string }[];
    label: string;
  } | null = null;
  if (exit && finite(exitLatency) && finite(direct)) {
    const diff = exitLatency - direct;
    const scale = Math.max(exitLatency, direct) || 1;
    let sentence = 'About the same latency as direct.';
    if (diff >= 1) sentence = 'VPN adds ' + ms(diff) + ' over direct.';
    else if (diff <= -1) sentence = 'VPN is ' + ms(-diff) + ' faster than direct.';
    comparison = {
      sentence,
      bars: [
        {
          name: 'VPN',
          cls: 'wl-bar-vpn',
          width: (exitLatency / scale) * 100 + '%',
          text: ms(exitLatency),
        },
        { name: 'Direct', cls: '', width: (direct / scale) * 100 + '%', text: ms(direct) },
      ],
      label: 'VPN ' + ms(exitLatency) + ', direct ' + ms(direct),
    };
  }
  const checked = s.egress?.checkedAt || 0;
  return (
    <section className="wl-panel wl-hero" aria-label="Exit addresses">
      <div className="wl-hero-grid">
        <div className="wl-hero-primary">
          <p className="wl-label">Current exit</p>
          <div className="wl-hero-headline">
            <span className="wl-hero-name">{exit ? exit.name : wanLabel + ' (no VPN)'}</span>
            {exitLatency !== null && (
              <span className="wl-hero-rtt wl-num" title={'Median to ' + selectedTarget.value}>
                {ms(exitLatency)}
              </span>
            )}
          </div>
          <div className="wl-hero-meta">
            {heroPlace && <span className="wl-muted">{heroPlace}</span>}
            {heroIp ? (
              <CopyIp ip={heroIp} unverified={heroUnverified} />
            ) : (
              <span className="wl-muted" title={heroEgress?.error || undefined}>
                {heroEgress?.error ? 'Exit IP unavailable' : 'Checking exit IP…'}
              </span>
            )}
          </div>
        </div>
        {s.config.directWan && exit && wanEgress && (wanEgress.ip || wanEgress.error) && (
          <div className="wl-hero-secondary">
            <p className="wl-label">Without VPN</p>
            <div className="wl-hero-headline">
              <span className="wl-hero-name-sub">{wanLabel}</span>
              {direct !== null && <span className="wl-hero-rtt-sub wl-num">{ms(direct)}</span>}
            </div>
            <div className="wl-hero-meta">
              {wanPlace && <span className="wl-muted">{wanPlace}</span>}
              {wanIp ? (
                <CopyIp ip={wanIp} unverified={!wanEgress.verified} />
              ) : (
                <span className="wl-muted" title={wanEgress.error || undefined}>
                  {wanEgress.error ? 'Direct IP unavailable' : 'Checking…'}
                </span>
              )}
            </div>
          </div>
        )}
      </div>
      <ExitSwitcher />
      {comparison && (
        <div className="wl-hero-compare">
          <div className="wl-hero-compare-head">
            <span>{comparison.sentence}</span>
            {checked > 0 && (
              <span className="wl-muted wl-small">
                Checked <When at={checked * 1000} />
              </span>
            )}
          </div>
          <div className="wl-bars" role="img" aria-label={comparison.label}>
            {comparison.bars.map((b) => (
              <div key={b.name} className="wl-bar-row">
                <span className="wl-muted">{b.name}</span>
                <span className="wl-bar-track">
                  <span className={'wl-bar-fill ' + b.cls} style={{ width: b.width }} />
                </span>
                <span className="wl-num">{b.text}</span>
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}

function Card(props: { item: Health; title: string; children: ReactNode; foot?: ReactNode }) {
  return (
    <section
      className={'wl-card wl-card-' + props.item.tone}
      aria-labelledby={'wl-card-' + props.item.id}
    >
      <header className="wl-card-head">
        <h2 id={'wl-card-' + props.item.id}>{props.title}</h2>
        <Badge tone={props.item.tone as Tone} title={props.item.reason}>
          {toneLabel[props.item.tone]}
        </Badge>
      </header>
      {props.children}
      {props.foot && <div className="wl-card-foot">{props.foot}</div>}
    </section>
  );
}

const lossSub = (p: PathHealth, target: string) =>
  p.loss.sent
    ? p.loss.lost +
      ' of ' +
      p.loss.sent +
      ' probes to ' +
      target +
      (p.loss.source === 'range' ? ' in range' : '')
    : 'no probes yet';

function PathFacts(props: { p: PathHealth; target: string }) {
  const p = props.p;
  return (
    <Facts
      items={[
        { label: 'Latency', value: ms(p.median), sub: 'median to ' + props.target },
        {
          label: 'Jitter',
          value: ms(p.jitter),
          sub: 'variation between replies',
          title: 'Average change in round-trip time from one reply to the next.',
        },
        { label: 'Loss', value: percent(p.loss.pct), sub: lossSub(p, props.target) },
        {
          label: 'Call quality',
          title: CALL_QUALITY,
          value: <Mos score={p.score} />,
          sub: p.score ? 'score out of 5' : 'needs latency, jitter, loss',
        },
      ]}
    />
  );
}

function Enable(props: { text: string; label: string; onClick: () => void }) {
  return (
    <div className="wl-cta">
      <p className="wl-muted">{props.text}</p>
      <Button
        className="wl-button wl-primary"
        disabled={!can.value.configure || busy.value}
        data-agent-confirm={'Changes router settings: ' + props.label.toLowerCase()}
        onClick={props.onClick}
      >
        {props.label}
      </Button>
    </div>
  );
}

function StripFor(props: { id: string; name: string }) {
  const doc = latencyData.value.doc;
  const line = lineFor(props.id);
  if (!doc || !line) return null;
  return (
    <div className="wl-card-strip">
      <p className="wl-label">Uptime, {scaleNote()}</p>
      <Strip
        name={props.name}
        sent={line.sent}
        lost={line.lost}
        start={doc.start}
        step={doc.step}
      />
    </div>
  );
}

function InternetCard(props: { item: Health }) {
  const s = state.value;
  const p = internet.value;
  const u = activeUplink.value;
  return (
    <Card item={props.item} title="Direct internet">
      {!p ? (
        <Enable
          text="Measure the active uplink without the VPN: latency, jitter, loss and call quality to each destination."
          label="Measure direct internet"
          onClick={() =>
            void enableSetting(
              'directWan',
              'Direct internet measurement is on. The first samples arrive within seconds.',
            )
          }
        />
      ) : (
        <>
          <p
            className="wl-card-sub wl-muted"
            title={u ? (u.interface || u.id) + (u.device ? ' · ' + u.device : '') : undefined}
          >
            {u
              ? (() => {
                  const label = friendlyUplink(u.id, u.interface, u.device);
                  return label.sub ? label.title + ' · ' + label.sub : label.title;
                })()
              : 'Internet uplink'}
            {p.down ? ' · down since ' : ''}
            {p.down && <When at={p.down.start} />}
          </p>
          {!wanAvailable.value && (
            <p className="wl-note">
              The direct internet connection is unavailable.{' '}
              {s.wan.reason || 'The router did not give a reason.'}
            </p>
          )}
          <PathFacts p={p} target={primary.value} />
          <StripFor id="wan" name={u?.interface || 'Direct internet'} />
        </>
      )}
    </Card>
  );
}

function VpnCard(props: { item: Health }) {
  const s = state.value;
  const t = exitTunnel.value;
  const p = vpn.value;
  const auto = s.auto;
  const autoText = !auto.enabled
    ? 'Off'
    : auto.needsAttention
      ? 'Stopped, needs attention'
      : auto.paused
        ? 'Paused, exit outside pool'
        : 'On';
  return (
    <Card
      item={props.item}
      title="VPN exit"
      foot={
        <Button className="wl-link" onClick={() => setView('paths')}>
          Compare paths
        </Button>
      }
    >
      {!t || !p ? (
        <p className="wl-muted">
          {s.tunnels.length
            ? 'No connected VPN tunnel is the exit. Traffic leaves without a VPN.'
            : 'No VPN tunnels are configured.'}
        </p>
      ) : (
        <>
          <p className="wl-card-sub">
            <strong>{t.name}</strong> <Tag>Active exit</Tag>
          </p>
          <PathFacts p={p} target={primary.value} />
          <StripFor id={t.id} name={t.name} />
        </>
      )}
      <p className="wl-small">
        <span className="wl-muted">Auto-switch:</span> {autoText}
        {auto.last && (
          <span className="wl-muted">
            {' '}
            · last <When at={auto.last.at} /> {tunnelName(auto.last.from)} →{' '}
            {tunnelName(auto.last.to)}
          </span>
        )}
      </p>
    </Card>
  );
}

const levelBadge = (level: string) => <Badge tone={level as Tone}>{toneLabel[level]}</Badge>;

function WifiCard(props: { item: Health }) {
  const w = state.value.wifi;
  const l = w.link;
  const sum = wifiRange.value;
  const snr = l && finite(l.signal) && finite(l.noise) ? l.signal - l.noise : null;
  const busyPct = l && finite(l.busy_permille) ? l.busy_permille / 10 : null;
  return (
    <Card
      item={props.item}
      title="Upstream Wi-Fi"
      foot={
        w.enabled && (
          <Button className="wl-link" onClick={() => setView('wifi')}>
            Wi-Fi details
          </Button>
        )
      }
    >
      {!w.enabled ? (
        <Enable
          text="Record signal, noise, link rate, retries and channel load of the network this router joins as a repeater."
          label="Monitor upstream Wi-Fi"
          onClick={() =>
            void enableSetting(
              'upstreamWifi',
              'Upstream Wi-Fi monitoring is on. The first samples arrive within seconds.',
            )
          }
        />
      ) : !l ? (
        <p className="wl-muted">{w.reason || 'No Wi-Fi link data yet.'}</p>
      ) : (
        <>
          {offChannel(l) && <p className="wl-note">{offChannel(l)}</p>}
          <p className="wl-card-sub">
            <strong>{l.ssid || 'Hidden network'}</strong>
            <span className="wl-muted wl-block">
              {[
                l.channel ? 'ch ' + l.channel : '',
                finite(l.frequency) ? bandName(l.frequency) : '',
                l.width ? l.width + ' MHz' : '',
                w.interface || '',
              ]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </p>
          <Facts
            items={[
              {
                label: 'Signal',
                value: dbm(l.signal),
                sub: finite(l.signal) ? levelBadge(wifiLevel.signal(l.signal)) : '',
              },
              {
                label: 'Signal to noise',
                title: 'How far the signal stands above background noise, in dB. Higher is better.',
                value: finite(snr) ? snr + ' dB' : dash,
                sub: finite(snr) ? levelBadge(wifiLevel.snr(snr)) : '',
              },
              {
                label: 'Link rate',
                title: 'Negotiated radio rate to the access point, not actual throughput.',
                value: kbit(l.tx.kbps) + ' up',
                sub: kbit(l.rx.kbps) + ' down',
              },
              {
                label: 'Channel busy',
                value: percent(busyPct),
                sub: finite(busyPct) ? levelBadge(wifiLevel.busy(busyPct)) : '',
              },
              {
                label: 'Drops / roams',
                value: sum ? (sum.disconnects ?? 0) + ' / ' + (sum.roams ?? 0) : dash,
                sub: 'in range',
              },
              {
                label: 'Connected',
                value: finite(l.connected_seconds) ? span(l.connected_seconds) : dash,
                sub: l.bssid,
              },
            ]}
          />
        </>
      )}
    </Card>
  );
}

function RouterCard(props: { item: Health }) {
  const s = state.value;
  const sys = s.telemetry.system;
  const mem = memUsed(sys);
  const over = (value: number | null, limit: number) =>
    finite(value) && value >= limit ? <Badge tone="degraded">High</Badge> : '';
  const ct =
    sys && finite(sys.conntrack) && finite(sys.conntrackMax) && sys.conntrackMax > 0
      ? (sys.conntrack / sys.conntrackMax) * 100
      : null;
  return (
    <Card
      item={props.item}
      title="Router"
      foot={
        s.config.telemetry && (
          <Button className="wl-link" onClick={() => setView('router')}>
            Router history
          </Button>
        )
      }
    >
      {!s.config.telemetry ? (
        <Enable
          text="Router and interface telemetry: processor, memory, temperature, tracked connections, per-interface throughput, WireGuard handshakes."
          label="Record router telemetry"
          onClick={() =>
            void enableSetting(
              'telemetry',
              'Router telemetry is on. The first sample arrives within seconds.',
            )
          }
        />
      ) : !sys ? (
        <p className="wl-muted">Waiting for the first telemetry sample.</p>
      ) : (
        <Facts
          items={[
            { label: 'Processor', value: percent(sys.cpu), sub: over(sys.cpu, routerLimits.cpu) },
            {
              label: 'Load 1 / 5 / 15',
              value: sys.load ? sys.load.map((v) => v.toFixed(2)).join(' ') : dash,
            },
            {
              label: 'Memory used',
              value: percent(mem),
              sub:
                over(mem, routerLimits.mem) ||
                (finite(sys.memTotal) ? 'of ' + bytes(sys.memTotal) : ''),
            },
            {
              label: 'Temperature',
              value: finite(sys.temperature) ? sys.temperature.toFixed(1) + ' °C' : dash,
              sub: over(sys.temperature, routerLimits.temperature),
            },
            {
              label: 'Tracked connections',
              title:
                'Connections the router firewall is tracking (its connection table), against its limit.',
              value: finite(sys.conntrack) ? String(sys.conntrack) : dash,
              sub:
                over(ct, routerLimits.conntrack) ||
                (finite(sys.conntrackMax)
                  ? 'of ' + sys.conntrackMax + (finite(ct) ? ' (' + ct.toFixed(1) + ' %)' : '')
                  : ''),
            },
            { label: 'Uptime', value: finite(sys.uptime) ? span(sys.uptime) : dash },
          ]}
        />
      )}
    </Card>
  );
}

export function OverviewView() {
  if (!ready.value) return null;
  const items = health.value;
  const by = (id: Health['id']) => items.find((i) => i.id === id) as Health;
  const events = state.value.events.slice(0, 5);
  return (
    <>
      <Hero />
      <div className="wl-cards">
        <InternetCard item={by('internet')} />
        <VpnCard item={by('vpn')} />
        {state.value.wifi.radio !== false && <WifiCard item={by('wifi')} />}
        <RouterCard item={by('router')} />
      </div>
      <div className="wl-split">
        <section className="wl-panel" aria-labelledby="wl-ov-incidents">
          <header className="wl-panel-head">
            <h2 id="wl-ov-incidents">Incidents</h2>
            <Button className="wl-link" onClick={() => setView('events')}>
              All events
            </Button>
          </header>
          <IncidentList
            items={incidents.value}
            limit={5}
            empty="No incidents in the last 6 hours."
          />
        </section>
        <section className="wl-panel" aria-labelledby="wl-ov-changes">
          <header className="wl-panel-head">
            <h2 id="wl-ov-changes">Recent changes</h2>
          </header>
          {events.length ? (
            <ul className="wl-changes">
              {events.map((e) => (
                <li key={e.at + e.subject + e.text}>
                  <When at={e.at} />
                  <span>{e.text}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="wl-muted">No recent changes.</p>
          )}
        </section>
      </div>
    </>
  );
}
