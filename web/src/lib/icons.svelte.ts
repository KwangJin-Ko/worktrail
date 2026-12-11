// The owner's own icons, asked for once and shared by every place that shows a title.
import { api, type CustomIcon } from './api';

let list = $state<CustomIcon[]>([]);
let asked = false;

/** Asks the server again (after an icon was registered, or when a list of icons opens). */
export async function refreshIcons(): Promise<CustomIcon[]> {
  asked = true;
  try {
    list = await api.listIcons();
  } catch {
    // Not signed in yet, or the server is away: titles are shown as text until the next ask.
    asked = false;
  }
  return list;
}

/** The icons known so far; the first call asks the server for them. */
export function ownIcons(): CustomIcon[] {
  if (!asked) void refreshIcons();
  return list;
}
