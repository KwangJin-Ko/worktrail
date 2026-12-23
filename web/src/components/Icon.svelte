<script lang="ts" module>
  // 16px stroke icons, drawn inline so nothing is fetched from outside.
  const PATHS = {
    today: 'M2.5 8.5l2 2 3-4M9.5 5h4.5M9.5 9h4.5M2.5 13h11.5M2.5 2.5h3',
    journal: 'M3.5 2.5h8a1 1 0 0 1 1 1v10h-8a1 1 0 0 1-1-1zM3.5 12.5a1 1 0 0 1 1-1h8M6 5.5h4M6 8h3',
    pages: 'M4 1.5h5l3 3v10H4zM9 1.5v3h3M6 8h4M6 10.5h4',
    timetable: 'M2 3.5h12v10H2zM2 6.5h12M6 6.5v7M4.5 1.5v2M11.5 1.5v2M8 9h4v2.5H8z',
    gantt: 'M2 4h6M5 8h7M8 12h6M2 1.5v13',
    folder: 'M2 4h4.2l1.5 1.6H14v7.4H2z',
    board: 'M2 2.5h3.5v11H2zM6.25 2.5h3.5v6.5h-3.5zM10.5 2.5H14v9h-3.5z',
    more: 'M3.5 8h.01M8 8h.01M12.5 8h.01',
    up: 'm3 10 5-5 5 5',
    search: 'M7 12A5 5 0 1 0 7 2a5 5 0 0 0 0 10zM10.6 10.6l3.4 3.4',
    sun: 'M8 10.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5zM8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1',
    moon: 'M13 9.5A5.5 5.5 0 0 1 6.5 3a5.5 5.5 0 1 0 6.5 6.5z',
    system: 'M2 3h12v8H2zM6 13.5h4M8 11v2.5',
    logout: 'M6 2.5H3v11h3M10.5 5l3 3-3 3M13.5 8H6.5',
    plus: 'M8 3v10M3 8h10',
    left: 'M10 3 5 8l5 5',
    right: 'm6 3 5 5-5 5',
    down: 'm3 6 5 5 5-5',
    edit: 'M11 2.5 13.5 5 5.5 13H3v-2.5zM9.5 4l2.5 2.5',
    props: 'M2 4.5h7M12 4.5h2M2 11.5h2M7 11.5h7M10.5 3v3M5.5 10v3',
    history: 'M2.5 8a5.5 5.5 0 1 0 1.8-4.1M2.5 2.5v3h3M8 5v3.2l2 1.3',
    trash: 'M3 4.5h10M6.5 4.5v-2h3v2M4.5 4.5l.5 9h6l.5-9M6.8 7v4M9.2 7v4',
    close: 'm4 4 8 8M12 4l-8 8',
    check: 'm3 8.5 3.2 3L13 5',
    link: 'M6.5 9.5a2.5 2.5 0 0 0 3.5 0l2.5-2.5A2.5 2.5 0 0 0 9 3.5L8 4.5M9.5 6.5a2.5 2.5 0 0 0-3.5 0L3.5 9A2.5 2.5 0 0 0 7 12.5l1-1',
    open: 'M9 2.5h4.5V7M13.5 2.5 8 8M11.5 9.5v4h-9v-9h4',
    merge: 'M4 2.5v11M4 6.5c0 3 8 1 8 4.5v2.5M10 11.5l2 2 2-2',
    file: 'M4 1.5h5l3 3v10H4zM9 1.5v3h3',
    show: 'M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8s-2.4 4.5-6.5 4.5S1.5 8 1.5 8zM8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4z',
    hide: 'M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8s-2.4 4.5-6.5 4.5S1.5 8 1.5 8zM8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM2.5 2.5l11 11',
  } as const;
  export type IconName = keyof typeof PATHS;
</script>

<script lang="ts">
  let { name, size = 16 }: { name: IconName; size?: number } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 16 16"
  fill="none"
  stroke="currentColor"
  stroke-width="1.4"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  focusable="false"
>
  <path d={PATHS[name]} />
</svg>

<style>
  svg {
    flex: none;
    display: block;
  }
</style>
