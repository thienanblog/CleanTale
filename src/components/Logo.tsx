import { cn } from "cn";

/** The CleanTale app icon, served from public/. Decorative: the app name is always shown next to it. */
export function Logo({ className }: { className?: string }) {
  return <img src="/logo.png" alt="" aria-hidden draggable={false} className={cn("select-none", className)} />;
}
