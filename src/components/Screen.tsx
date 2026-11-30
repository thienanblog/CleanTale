// Common frame for every main view: a header (title, subtitle, actions), a scrolling body and an
// optional footer that stays at the bottom.
import type { ReactNode } from "react";
import { cn } from "cn";
import { isMac } from "@/lib/platform";

export function Screen(props: {
  title: string;
  subtitle?: ReactNode;
  actions?: ReactNode;
  footer?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header
        className={cn(
          "flex shrink-0 items-center justify-between gap-4 border-b px-7",
          // On macOS the top strip is the window drag area under the overlay title bar.
          isMac ? "h-[92px] pt-7" : "h-[72px]",
        )}
      >
        <div className="min-w-0">
          <h1 className="truncate text-xl font-bold">{props.title}</h1>
          {props.subtitle && <p className="truncate text-[12.5px] text-ink-3">{props.subtitle}</p>}
        </div>
        {props.actions && <div className="flex shrink-0 items-center gap-2">{props.actions}</div>}
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-7 py-6">{props.children}</div>
      {props.footer}
    </div>
  );
}
