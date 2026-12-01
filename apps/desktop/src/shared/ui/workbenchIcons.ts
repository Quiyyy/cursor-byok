import type { IconifyIcon } from "@iconify/react/offline";

// Lucide glyphs from the existing @iconify/json dependency, bundled offline.
const outline = (body: string): IconifyIcon => ({
  width: 24,
  height: 24,
  body: `<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75">${body}</g>`,
});

export const moreActionsIcon = outline('<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>');
export const sourceIcon = outline('<rect x="3" y="3" width="18" height="7" rx="2"/><rect x="3" y="14" width="18" height="7" rx="2"/><path d="M7 6.5h.01M7 17.5h.01"/>');
