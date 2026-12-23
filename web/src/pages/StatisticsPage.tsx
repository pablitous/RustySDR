// Estadísticas: qué se recibió, desde dónde y a qué hora, y qué escucharon los visitantes.
import { useCallback, useEffect, useMemo, useState } from 'react';
import { ListenLock, SignInLink } from '../components/ListenLock';
import { bandLabel } from '../format';
import { locale, useT } from '../i18n';
import type { ModeName } from '../protocol';
import { ApiError } from '../settings/api';
import { audience, getStatistics, reception, weekly, type Statistics } from '../statistics';
import { MODE_LABELS } from '../tuning';
import { Bars, ChartCard, Columns, DataTable, HourGrid, Tiles } from './charts';
import { PageHead } from './PageHead';

const RANGES = [7, 30, 90, 365];
const TOP = 10;

const count = (v: number) => v.toLocaleString(locale(), { maximumFractionDigits: v < 10 ? 1 : 0 });
const modeName = (m: string) => MODE_LABELS[m as ModeName] ?? m;
const date = (day: number, long = false) =>
  new Date(day * 86_400_000).toLocaleDateString(locale(), {
    timeZone: 'UTC',
    day: 'numeric',
    month: long ? 'long' : 'numeric',
    weekday: long ? 'long' : undefined,
  });
/** 90 → «1 h 30 min». */
const time = (minutes: number) => {
  const m = Math.round(minutes);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return h < 10 && m % 60 ? `${h} h ${m % 60} min` : `${count(Math.round(m / 60))} h`;
};
const hour = (h: number) => `${String(h).padStart(2, '0')}:00`;

export function StatisticsPage() {
  const t = useT();
  const s_ = t.statistics;
  const [range, setRange] = useState(30);
  const [mode, setMode] = useState<ModeName | null>(null);
  const [data, setData] = useState<{ range: number; s: Statistics } | null>(null);
  const [problem, setProblem] = useState<{ status: number; text: string } | null>(null);

  const load = useCallback(() => {
    let current = true;
    getStatistics(range)
      .then((s) => {
        if (!current) return;
        setData({ range, s });
        setProblem(null);
      })
      .catch((e: Error) => current && setProblem({ status: e instanceof ApiError ? e.status : 0, text: e.message }));
    return () => void (current = false);
  }, [range]);
  useEffect(() => {
    const stop = load();
    const id = setInterval(() => document.hidden || load(), 60_000);
    return () => {
      stop();
      clearInterval(id);
    };
  }, [load, t]);
  useEffect(() => {
    document.title = `${s_.title} · RustySDR`;
  }, [s_]);

  const modes = useMemo(
    () => [...new Set(data?.s.days.flatMap((d) => d.heard.map((h) => h.mode)))].sort((a, b) => modeName(a).localeCompare(modeName(b))),
    [data],
  );
  const heard = useMemo(() => data && reception(data.s, data.range, mode), [data, mode]);
  const visits = useMemo(() => (data?.s.visitors ? audience(data.s, data.range) : null), [data]);

  // Sin mensaje propio, el que contesta es el receptor privado, que pide su contraseña.
  if (problem?.status === 401 && problem.text === 'Error 401') return <ListenLock onDone={load} />;
  const columns = <T extends { day: number }>(days: T[], value: (d: T) => number) =>
    weekly(days, value).map((d) => ({
      value: d.value,
      label: d.from === d.to ? date(d.from, true) : s_.week(date(d.from), date(d.to)),
      tick: date(d.from),
    }));
  const band = (b: string | null) => (b === null ? s_.otherBands : bandLabel(b, t));
  const far = heard?.far[0];
  const long = !!heard && heard.days.length > 100;
  const dayRows = (list: { value: number; label: string }[]) => list.map((d) => [d.label, d.value]).reverse();

  return (
    <div className="page">
      <PageHead title={s_.title} />
      <main className="page-body">
        <div className={`page-inner ${data && data.range !== range ? 'stale' : ''}`}>
          {problem && !data && (
            <p className="page-empty">
              {problem.text} {problem.status === 401 && <SignInLink />}
            </p>
          )}
          {data && !data.s.enabled && (
            <div className="banner info">
              {s_.off} <a href="/settings#general">{t.common.settings}</a>
            </div>
          )}
          {data && heard && (
            <>
              <div className="ranges" role="group" aria-label={s_.period}>
                {RANGES.map((r) => (
                  <button key={r} className={`chip ${range === r ? 'active' : ''}`} aria-pressed={range === r} onClick={() => setRange(r)}>
                    {s_.lastDays(r)}
                  </button>
                ))}
              </div>
              <div className="section-head">
                <h2>{s_.reception}</h2>
                {modes.length > 1 && (
                  <label className="field">
                    <select value={mode ?? ''} aria-label={s_.mode} onChange={(e) => setMode((e.target.value || null) as ModeName | null)}>
                      <option value="">{s_.allModes}</option>
                      {modes.map((m) => (
                        <option key={m} value={m}>
                          {modeName(m)}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
              </div>
              {!heard.messages ? (
                <p className="page-empty">{s_.empty}</p>
              ) : (
                <>
                  <Tiles
                    items={[
                      { label: s_.today, value: count(heard.days.at(-1)!.stations) },
                      ...(heard.best ? [{ label: s_.best, value: count(heard.best.stations), note: date(heard.best.day, true) }] : []),
                      ...(far ? [{ label: s_.farthest, value: `${count(far.km)} km`, note: `${far.callsign} · ${band(far.band)}` }] : []),
                      { label: s_.messages, value: count(heard.messages) },
                    ]}
                  />
                  <ChartCard
                    title={s_.perDay}
                    hint={`${long ? `${s_.weekly} ` : ''}${s_.utcDays}`}
                    head={[s_.day, s_.stations]}
                    rows={dayRows(columns(heard.days, (d) => d.stations))}
                  >
                    <Columns title={s_.perDay} data={columns(heard.days, (d) => d.stations)} />
                  </ChartCard>
                  {heard.bands.length > 0 && (
                    <>
                      <ChartCard
                        title={s_.byHour}
                        hint={s_.byHourHint}
                        head={[s_.band, ...Array.from({ length: 24 }, (_, h) => String(h))]}
                        rows={heard.bands.map((b) => [band(b.band), ...b.hours])}
                      >
                        <HourGrid
                          title={s_.byHour}
                          rows={heard.bands.map((b) => ({ name: band(b.band), hours: b.hours }))}
                          describe={(row, h, v) => ({ value: s_.stationCount(count(v), v === 1), label: `${row}, ${hour(h)} – ${hour((h + 1) % 24)}` })}
                        />
                      </ChartCard>
                      <ChartCard
                        title={s_.byBand}
                        hint={s_.byBandHint}
                        head={[s_.band, s_.stations]}
                        rows={heard.bands.map((b) => [band(b.band), b.perDay])}
                      >
                        <Bars rows={heard.bands.map((b) => ({ name: band(b.band), value: b.perDay }))} />
                      </ChartCard>
                    </>
                  )}
                  {heard.far.length > 0 ? (
                    <section className="card chart">
                      <h2>{s_.records}</h2>
                      <p className="hint">{s_.recordsHint}</p>
                      <DataTable
                        head={[s_.band, s_.mode, s_.station, s_.distance, s_.when]}
                        rows={heard.far.map((f) => [
                          band(f.band),
                          modeName(f.mode),
                          <strong>{f.callsign}</strong>,
                          `${count(f.km)} km`,
                          new Date(f.time).toLocaleString(locale(), { day: 'numeric', month: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }),
                        ])}
                      />
                    </section>
                  ) : (
                    !data.s.located && <p className="hint">{s_.noLocation}</p>
                  )}
                </>
              )}
              {visits && (
                <>
                  <div className="section-head">
                    <h2>{s_.visitors}</h2>
                  </div>
                  <p className="hint">{s_.visitorsHint}</p>
                  {!visits.minutes ? (
                    <p className="page-empty">{s_.noVisits}</p>
                  ) : (
                    <>
                      <Tiles
                        items={[
                          { label: s_.visits, value: count(visits.visits) },
                          { label: s_.listened, value: time(visits.minutes) },
                          { label: s_.each, value: time(visits.minutes / Math.max(1, visits.visits)) },
                          { label: s_.peak, value: count(visits.peak) },
                        ]}
                      />
                      <div className="chart-pair">
                        <ChartCard
                          title={s_.visitsPerDay}
                          hint={long ? s_.weekly : undefined}
                          head={[s_.day, s_.visits]}
                          rows={dayRows(columns(visits.days, (d) => d.visits))}
                        >
                          <Columns title={s_.visitsPerDay} data={columns(visits.days, (d) => d.visits)} />
                        </ChartCard>
                        <ChartCard
                          title={s_.visitHours}
                          head={[s_.hour, s_.listened]}
                          rows={visits.hours.map((m, h) => [hour(h), time(m)])}
                        >
                          <Columns
                            title={s_.visitHours}
                            data={visits.hours.map((m, h) => ({ value: m / 60, label: `${hour(h)} – ${hour((h + 1) % 24)}`, tick: h % 6 ? '' : `${String(h).padStart(2, '0')} h` }))}
                            format={(v) => (Number.isInteger(v) ? `${count(v)} h` : time(v * 60))}
                          />
                        </ChartCard>
                        <ChartCard title={s_.profiles} head={[s_.profile, s_.listened]} rows={visits.profiles.map(([n, m]) => [n, time(m)])}>
                          <Bars rows={visits.profiles.slice(0, TOP).map(([name, value]) => ({ name, value }))} format={time} />
                        </ChartCard>
                        <ChartCard title={s_.listenedModes} head={[s_.mode, s_.listened]} rows={visits.modes.map(([n, m]) => [modeName(n), time(m)])}>
                          <Bars rows={visits.modes.slice(0, TOP).map(([name, value]) => ({ name: modeName(name), value }))} format={time} />
                        </ChartCard>
                      </div>
                    </>
                  )}
                </>
              )}
            </>
          )}
        </div>
      </main>
    </div>
  );
}
