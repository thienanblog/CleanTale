// The macOS window uses an overlay title bar (no title text, content under the traffic lights);
// Windows keeps its native title bar. The UI adapts to both.
export const isMac = navigator.userAgent.includes("Mac");

/** Height of the macOS overlay title bar, kept clear of content and used as the drag area. */
export const TITLE_BAR = "h-7";
