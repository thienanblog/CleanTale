// CleanTale buttons: one primary action per view, quiet secondary actions, a soft danger tone.
import * as React from "react";
import { cn } from "cn";

const variants = {
  primary: "bg-accent text-on-accent hover:bg-accent-hover",
  secondary: "border border-line-strong bg-surface text-ink hover:bg-surface-2",
  ghost: "text-ink-2 hover:bg-surface-2 hover:text-ink",
  danger: "text-danger hover:bg-danger-soft",
} as const;

const sizes = {
  sm: "h-8 gap-1.5 rounded-md px-3 text-[13px] [&_svg]:size-3.5",
  md: "h-10 gap-2 rounded-md px-4 text-[13px] [&_svg]:size-4",
  lg: "h-12 gap-2 rounded-lg px-5 text-sm [&_svg]:size-4",
} as const;

export type ButtonProps = React.ComponentProps<"button"> & {
  variant?: keyof typeof variants;
  size?: keyof typeof sizes;
};

export function Button({ className, variant = "primary", size = "md", type = "button", ...props }: ButtonProps) {
  return (
    <button
      type={type}
      className={cn(
        "inline-flex shrink-0 items-center justify-center font-semibold whitespace-nowrap transition-colors select-none",
        "focus-visible:outline-2 focus-visible:outline-offset-2 disabled:pointer-events-none disabled:opacity-50",
        "[&_svg]:shrink-0",
        variants[variant],
        sizes[size],
        className,
      )}
      {...props}
    />
  );
}
