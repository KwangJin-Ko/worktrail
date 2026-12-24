<script lang="ts">
  // Compact month strip for the journal: one cell per day, a bar for recorded activity.
  import type { JournalDaySummary } from '../lib/types';
  import { addMonths, fmtMinutes, fmtYearMonth, monthRange, parseDateStr, weekdayLabel, weekdayOf } from '../lib/time';
  import { isKorean, tr } from '../lib/i18n';
  import Icon from './Icon.svelte';

  let {
    date,
    today,
    days,
    loading = false,
    onmonth,
  }: {
    /** The selected journal day. */
    date: string;
    today: string;
    /** Days of the shown month that have entries. */
    days: JournalDaySummary[];
    loading?: boolean;
    /** Ask the parent to show another month (it navigates to a day in it). */
    onmonth: (dateInMonth: string) => void;
  } = $props();

  const month = $derived(monthRange(date));
  const byDate = $derived(new Map(days.map((d) => [d.date, d])));
  /**
   * Bar height in percent on a fixed scale: 4 hours of activity fill the bar, on a square-root curve
   * (15 minutes = 25%, 1 hour = 50%). A scale relative to the month's longest day would flatten
   * every other day as soon as one long day exists, and the same day would change height by month.
   */
  const FULL_MINUTES = 240;
  function barPercent(minutes: number): number {
    return Math.max(18, Math.round(Math.sqrt(Math.min(1, Math.max(0, minutes) / FULL_MINUTES)) * 100));
  }
  const label = $derived.by(() => {
    const p = parseDateStr(date)!;
    return fmtYearMonth(p.y, p.m);
  });
  // On a narrow screen the row scrolls: bring the chosen day to the middle.
  let row: HTMLElement | undefined = $state();
  $effect(() => {
    void date;
    const day = row?.querySelector<HTMLElement>('a.selected');
    if (!row || !day) return;
    const r = row.getBoundingClientRect();
    const d = day.getBoundingClientRect();
    row.scrollLeft += d.left + d.width / 2 - (r.left + r.width / 2);
  });
  const totalMinutes = $derived(days.reduce((s, d) => s + d.active_minutes, 0));
</script>

<nav class="strip" aria-label={tr('월 이동')}>
  <div class="head">
    <button class="btn ghost icon small" onclick={() => onmonth(addMonths(date, -1))} aria-label={tr('이전 달')}>
      <Icon name="left" size={12} />
    </button>
    <span class="label">{label}</span>
    <button class="btn ghost icon small" onclick={() => onmonth(addMonths(date, 1))} aria-label={tr('다음 달')}>
      <Icon name="right" size={12} />
    </button>
    <span class="faint sum">{loading ? '…' : tr('기록 {n}일 · {time}', { n: days.length, time: fmtMinutes(totalMinutes) })}</span>
  </div>
  <ol bind:this={row}>
    {#each month.days as d (d)}
      {@const info = byDate.get(d)}
      {@const wd = weekdayOf(d)}
      <li>
        <a
          href={`/journal/${d}`}
          class:selected={d === date}
          class:today={d === today}
          class:has={!!info}
          class:sun={wd === 0}
          class:sat={wd === 6}
          aria-current={d === date ? 'date' : undefined}
          title={info ? tr('{date} · 일지 {n}칸 · {time}', { date: d, n: info.entry_count, time: fmtMinutes(info.active_minutes) }) : d}
        >
          <span class="wd">{isKorean ? weekdayLabel(d) : weekdayLabel(d).slice(0, 2)}</span>
          <span class="num">{Number(d.slice(8))}</span>
          <span class="bar" aria-hidden="true">
            {#if info}
              <i style:height={`${barPercent(info.active_minutes)}%`}></i>
            {/if}
          </span>
        </a>
      </li>
    {/each}
  </ol>
</nav>

<style>
  .strip {
    padding: 8px 20px 10px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-bottom: 6px;
  }
  .label {
    min-width: 84px;
    font-size: 12.5px;
    font-weight: 700;
    text-align: center;
    /* No tabular-nums here: fixed-width digits set '11월' as '1 1월'. min-width keeps the arrows still. */
  }
  .sum {
    margin-left: 8px;
    font-size: 12px;
  }
  ol {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(22px, 1fr);
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
    overflow-x: auto;
  }
  a {
    display: grid;
    justify-items: center;
    gap: 1px;
    padding: 3px 0 4px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    color: var(--text-3);
    font-size: 11px;
    line-height: 1.2;
    text-decoration: none;
    font-variant-numeric: tabular-nums;
  }
  a:hover {
    background: var(--surface-2);
  }
  a.has {
    color: var(--text);
  }
  .wd {
    font-size: 11px;
    color: var(--text-3);
  }
  a.sun .wd {
    color: var(--fail);
  }
  a.sat .wd {
    color: var(--accent);
  }
  .num {
    font-weight: 600;
  }
  .bar {
    display: flex;
    align-items: flex-end;
    width: 10px;
    height: 14px;
  }
  .bar i {
    display: block;
    width: 100%;
    border-radius: 1px;
    background: var(--actual);
    opacity: 0.75;
  }
  a.today {
    border-color: var(--border-strong);
  }
  a.selected {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  @media (max-width: 760px) {
    .strip {
      padding: 6px 12px 8px;
    }
    ol {
      grid-auto-columns: minmax(34px, 1fr);
    }
  }
</style>
