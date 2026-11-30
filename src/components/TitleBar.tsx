import { isMac, TITLE_BAR } from "@/lib/platform";

/** On macOS the title bar is hidden, so this transparent strip lets the user drag the window. */
export function TitleBarDragRegion() {
  if (!isMac) return null;
  return <div data-tauri-drag-region className={`fixed inset-x-0 top-0 z-50 ${TITLE_BAR}`} />;
}
